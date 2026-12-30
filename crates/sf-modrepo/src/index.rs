// SPDX-License-Identifier: GPL-3.0-or-later
//! `index.json` and `revoked.json` - the signed catalogue of mods and releases, and the
//! yanks, revoked keys and key transfers (MODREPO-01-20..-73). **Ours**: the original game
//! has no mod repository.
//!
//! # Bounds and bad entries
//!
//! The document is parsed only after [`INDEX_MAX_RAW`](crate::limits::INDEX_MAX_RAW) is
//! checked, under the JSON depth bound (MODREPO-01-44), and every count is checked before
//! the array is walked (MODREPO-01-45..-60, -159). A bad **entry** (one mod, one release,
//! one transfer, one revocation) is dropped with a note naming its index and the rest of
//! the document stays; a bad **document** is refused whole and the last verified copy
//! stays in use (MODREPO-01-04).
//!
//! Text from a repository is untrusted: every string here is validated as display text
//! (no control characters, MODREPO-01-05, -72) and shown as plain text by callers, never as
//! markup or a path.
//!
//! # Signatures
//!
//! A release entry carries its author's minisign box over the six-line release statement
//! ([`Release::statement`], MODREPO-01-26, -27); the whole index carries the `index` role's
//! detached signature in `index.json.minisig` (MODREPO-01-92, verified with
//! [`crate::minisig`]).

use crate::limits::{
    INDEX_MAX_DECODED, INDEX_MAX_RAW, INDEX_MAX_ZSTD, MAX_AUTHORS, MAX_AUTHOR_BYTES,
    MAX_AUTHOR_KEYS, MAX_CHANGELOG_BYTES, MAX_CONFLICTS, MAX_DEPENDS, MAX_DESCRIPTION_BYTES,
    MAX_INDEX_MODS, MAX_JSON_DEPTH, MAX_LICENCE_BYTES, MAX_LOAD_AFTER, MAX_NAME_BYTES, MAX_PARTS,
    MAX_PART_SIZE, MAX_REASON_BYTES, MAX_RELEASES_PER_MOD, MAX_RELEASE_SIGNATURE_BYTES,
    MAX_RELEASE_SIZE, MAX_REVOKED_KEYS, MAX_REVOKED_TRANSFERS, MAX_REVOKED_YANKED,
    MAX_SUMMARY_BYTES, MAX_TAGS, MAX_TAG_BYTES, MAX_URLS_PER_RELEASE, MAX_URL_BYTES,
    MAX_VERSION_BYTES, REVOKED_MAX_BYTES, ZSTD_MAX_RATIO, ZSTD_MAX_WINDOW,
};
use crate::text::{self, Date};
use sf_mod::ModKind;
use std::collections::BTreeSet;

/// The index document's format string (MODREPO-01-20).
pub const INDEX_FORMAT: &str = "openforce.modindex.v1";
/// The revoked document's format string (MODREPO-01-34).
pub const REVOKED_FORMAT: &str = "openforce.modrevoked.v1";
/// The index file's name (MODREPO-01-08).
pub const INDEX_NAME: &str = "index.json";
/// The optional compressed index (MODREPO-01-08, -40).
pub const INDEX_ZST_NAME: &str = "index.json.zst";
/// The index's detached signature (MODREPO-01-08).
pub const INDEX_SIG_NAME: &str = "index.json.minisig";
/// The revoked file's name (MODREPO-01-08).
pub const REVOKED_NAME: &str = "revoked.json";
/// The revoked file's detached signature.
pub const REVOKED_SIG_NAME: &str = "revoked.json.minisig";
/// The package schema this build reads (MODREPO-01-30).
pub const PACKAGE_SCHEMA: &str = "openforce.package.v2";
/// The closed tag list (MODREPO-01-07, -60).
pub const TAGS: [&str; 12] = [
    "campaign",
    "maps",
    "overhaul",
    "textures",
    "models",
    "audio",
    "scripts",
    "ui",
    "balance",
    "qol",
    "translation",
    "library",
];
/// The closed compatibility-verdict list of the index's `compat` hint (MODREPO-01-07, -73).
pub const COMPAT_VERDICTS: [&str; 4] = ["Compatible", "NotNeeded", "Partly", "Incompatible"];
/// The statement's first line (MODREPO-01-26).
pub const RELEASE_STATEMENT_FORMAT: &str = "openforce.release.v1";

/// A parsed document plus the notes of the entries that were dropped (MODREPO-01-04).
#[derive(Clone, Debug)]
pub struct Parsed<T> {
    pub value: T,
    pub notes: Vec<String>,
}

/// One part of a large release (MODREPO-01-28).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub size: u64,
    pub sha256: String,
}

/// The `openforce` requirement of a release (`*` or `>=X.Y.Z`, MODREPO-01-30).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupReq {
    Any,
    AtLeast(sf_mod::ModVersion),
}

impl SetupReq {
    /// Parse the comparator text (MODREPO-01-30).
    pub fn parse(text: &str) -> Option<SetupReq> {
        if text == "*" {
            return Some(SetupReq::Any);
        }
        let rest = text.strip_prefix(">=")?;
        Some(SetupReq::AtLeast(text::parse_version(rest.trim())?))
    }

    /// Whether the running setup version satisfies it.
    pub fn matches(&self, setup: &sf_mod::ModVersion) -> bool {
        match self {
            SetupReq::Any => true,
            SetupReq::AtLeast(min) => setup >= min,
        }
    }

    /// The text form.
    pub fn to_text(&self) -> String {
        match self {
            SetupReq::Any => "*".to_string(),
            SetupReq::AtLeast(min) => format!(">={min}"),
        }
    }
}

/// One position of a wildcard `max_version` (MODREPO-01-31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WildPart {
    Fixed(u32),
    Any,
}

/// A dependency range (MODREPO-01-31): inclusive `min_version`, an exclusive numeric
/// `max_version`, or a dotted wildcard one (`0.x` = every 0.* version).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepRange {
    pub id: String,
    pub min_version: Option<sf_mod::ModVersion>,
    pub max_version: Option<MaxVersion>,
}

/// The upper bound of a dependency range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaxVersion {
    /// Exclusive.
    Numeric(sf_mod::ModVersion),
    /// A dotted prefix where `x` matches anything; all later positions are `x`.
    Wildcard(Vec<WildPart>),
}

impl MaxVersion {
    /// Parse the max text: a `ModVersion`, or dotted parts ending in one or more `x`.
    pub fn parse(text: &str) -> Option<MaxVersion> {
        if let Some(version) = text::parse_version(text) {
            return Some(MaxVersion::Numeric(version));
        }
        if text.is_empty() || text.len() > MAX_VERSION_BYTES {
            return None;
        }
        let raw: Vec<&str> = text.split('.').collect();
        if raw.len() > 4 {
            return None;
        }
        let mut parts: Vec<WildPart> = Vec::with_capacity(raw.len());
        let mut saw_any = false;
        for part in raw {
            if part == "x" {
                saw_any = true;
                parts.push(WildPart::Any);
            } else if saw_any {
                // `x` is only a suffix: `1.x.2` is not a range.
                return None;
            } else if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            } else {
                parts.push(WildPart::Fixed(part.parse().ok()?));
            }
        }
        if !saw_any {
            return None;
        }
        Some(MaxVersion::Wildcard(parts))
    }
}

impl DepRange {
    /// Whether `version` satisfies the range (min inclusive, max exclusive).
    pub fn matches(&self, version: &sf_mod::ModVersion) -> bool {
        if let Some(min) = &self.min_version {
            if version < min {
                return false;
            }
        }
        match &self.max_version {
            None => true,
            Some(MaxVersion::Numeric(max)) => version < max,
            Some(MaxVersion::Wildcard(prefix)) => {
                let written = version.parts();
                for (position, part) in prefix.iter().enumerate() {
                    let value = written.get(position).copied().unwrap_or(0);
                    match part {
                        WildPart::Fixed(want) => {
                            if value != *want {
                                return false;
                            }
                        }
                        WildPart::Any => return true,
                    }
                }
                true
            }
        }
    }
}

/// One declared conflict (MODREPO-01-32).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub id: String,
    pub reason: Option<String>,
}

/// A yanked release (MODREPO-01-29).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Yank {
    pub date: Date,
    pub reason: Option<String>,
}

/// The index's compatibility hint (MODREPO-01-73): shown in details, never trusted as the
/// local check's substitute (MODREPO-01-30, -132).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatHint {
    pub verdict: String,
    pub checked_with: String,
}

/// One release entry (MODREPO-01-25).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: sf_mod::ModVersion,
    pub size: u64,
    pub sha256: String,
    pub mod_hash: String,
    pub parts: Vec<Part>,
    pub urls: Vec<String>,
    pub signature: String,
    pub requires_openforce: SetupReq,
    pub requires_package: String,
    pub depends: Vec<DepRange>,
    pub conflicts: Vec<Conflict>,
    pub load_after: Vec<String>,
    pub published: Date,
    pub yanked: Option<Yank>,
    pub changelog: Option<String>,
    pub compat: Option<CompatHint>,
    pub hot: bool,
}

impl Release {
    /// The bytes the author signs (MODREPO-01-26): six LF-terminated lines.
    pub fn statement(&self, id: &str) -> Vec<u8> {
        format!(
            "{RELEASE_STATEMENT_FORMAT}\nid {id}\nversion {}\nsize {}\nsha256 {}\nmod_hash {}\n",
            self.version, self.size, self.sha256, self.mod_hash
        )
        .into_bytes()
    }

    /// Whether this build can install it: the `openforce` range includes `setup`, the
    /// package schema is the one this build reads, and it is not yanked (MODREPO-01-29,
    /// -30).
    pub fn installable(&self, setup: &sf_mod::ModVersion) -> bool {
        self.yanked.is_none()
            && self.requires_package == PACKAGE_SCHEMA
            && self.requires_openforce.matches(setup)
    }

    /// Why it is not installable (`None` when it is).
    pub fn not_installable_reason(&self, setup: &sf_mod::ModVersion) -> Option<String> {
        if self.yanked.is_some() {
            return Some(format!("release {} is yanked", self.version));
        }
        if self.requires_package != PACKAGE_SCHEMA {
            return Some(format!(
                "release {} needs package schema {:?}; this build reads {PACKAGE_SCHEMA:?}",
                self.version, self.requires_package
            ));
        }
        if !self.requires_openforce.matches(setup) {
            return Some(format!(
                "release {} needs OpenForce {}; this build is {setup}",
                self.version,
                self.requires_openforce.to_text()
            ));
        }
        None
    }

    /// The part URL of part `i` (MODREPO-01-28): the URL plus `.partNN`.
    pub fn part_url(&self, url: &str, index: usize) -> Option<String> {
        let suffix = format!(".part{index:02}");
        let full = format!("{url}{suffix}");
        if full.len() > MAX_URL_BYTES || !text::is_repo_url(&full) {
            return None;
        }
        Some(full)
    }
}

/// One mod entry (MODREPO-01-24).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEntry {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    pub authors: Vec<String>,
    pub licence: String,
    pub redistributable: bool,
    pub kind: ModKind,
    pub tags: Vec<String>,
    pub homepage: Option<String>,
    pub author_keys: Vec<String>,
    pub releases: Vec<Release>,
}

impl ModEntry {
    /// The release of `version`, if listed.
    pub fn release(&self, version: &sf_mod::ModVersion) -> Option<&Release> {
        self.releases.iter().find(|r| &r.version == version)
    }

    /// The highest non-yanked release (the version order is `ModVersion`'s).
    pub fn latest(&self) -> Option<&Release> {
        self.releases
            .iter()
            .filter(|r| r.yanked.is_none())
            .max_by(|a, b| a.version.cmp(&b.version))
    }

    /// The highest release of any state.
    pub fn latest_any(&self) -> Option<&Release> {
        self.releases
            .iter()
            .max_by(|a, b| a.version.cmp(&b.version))
    }
}

/// One key transfer (MODREPO-01-33).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyTransfer {
    pub id: String,
    pub from: String,
    pub to: String,
    pub reason: Option<String>,
}

/// One revoked key (MODREPO-01-33).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokedKey {
    pub key: String,
    pub reason: Option<String>,
}

/// A parsed `index.json` (MODREPO-01-20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexDoc {
    pub repo: String,
    pub game: String,
    pub serial: u64,
    pub generated: Date,
    pub expires: Date,
    pub mods: Vec<ModEntry>,
    pub key_transfers: Vec<KeyTransfer>,
    pub revoked_keys: Vec<RevokedKey>,
}

impl IndexDoc {
    /// Whether the index expired against `today` (a warning only, MODREPO-01-22).
    pub fn expired(&self, today: Date) -> bool {
        self.expires.is_before(today)
    }

    /// The mod with this id.
    pub fn mod_by_id(&self, id: &str) -> Option<&ModEntry> {
        self.mods.iter().find(|m| m.id == id)
    }

    /// The release of `id` at `version`.
    pub fn release(&self, id: &str, version: &sf_mod::ModVersion) -> Option<&Release> {
        self.mod_by_id(id).and_then(|m| m.release(version))
    }

    /// The release whose package has this `sha256`, across every mod.
    pub fn release_by_sha256(&self, sha256: &str) -> Option<(&ModEntry, &Release)> {
        for entry in &self.mods {
            for release in &entry.releases {
                if release.sha256 == sha256 {
                    return Some((entry, release));
                }
            }
        }
        None
    }

    /// The release matching `(id, version, mod_hash)` (the handover's fallback match,
    /// MODREPO-01-146).
    pub fn release_by_mod_hash(
        &self,
        id: &str,
        version: &sf_mod::ModVersion,
        mod_hash: &str,
    ) -> Option<(&ModEntry, &Release)> {
        let entry = self.mod_by_id(id)?;
        let release = entry.release(version)?;
        if release.mod_hash != mod_hash {
            return None;
        }
        Some((entry, release))
    }
}

/// A parsed `revoked.json` (MODREPO-01-34).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokedDoc {
    pub repo: String,
    pub game: String,
    pub serial: u64,
    pub generated: Date,
    pub expires: Date,
    pub yanked: Vec<RevokedYank>,
    pub revoked_keys: Vec<RevokedKey>,
    pub key_transfers: Vec<KeyTransfer>,
}

/// One yanked release of `revoked.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokedYank {
    pub id: String,
    pub version: sf_mod::ModVersion,
    pub date: Date,
    pub reason: Option<String>,
}

/// The effective yanks, revoked keys and transfers (MODREPO-01-34): the union of the
/// accepted index and revoked documents. When both name one id/version or key, the newer
/// document's (higher serial) reason wins.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectiveRevocations {
    pub yanked: Vec<(String, sf_mod::ModVersion, Option<String>)>,
    pub revoked_keys: Vec<(String, Option<String>)>,
    pub key_transfers: Vec<KeyTransfer>,
}

impl EffectiveRevocations {
    /// Build the union of one index and one optional revoked document (MODREPO-01-34). The
    /// documents are merged oldest serial first, so the newer one's reason wins.
    pub fn of(index: &IndexDoc, revoked: Option<&RevokedDoc>) -> EffectiveRevocations {
        let mut out = EffectiveRevocations::default();
        let index_first = revoked.map(|r| index.serial >= r.serial).unwrap_or(true);
        // Ordered oldest first: the later add overwrites an earlier reason.
        type YankRef<'a> = (&'a str, sf_mod::ModVersion, Option<&'a str>);
        type KeyRef<'a> = (&'a str, Option<&'a str>);
        let (first_yanks, second_yanks, first_keys, second_keys): (
            Vec<YankRef<'_>>,
            Vec<YankRef<'_>>,
            Vec<KeyRef<'_>>,
            Vec<KeyRef<'_>>,
        ) = if index_first {
            (
                revoked_yanks(revoked),
                index_yanks(index),
                revoked_keys(revoked),
                index_keys(index),
            )
        } else {
            (
                index_yanks(index),
                revoked_yanks(revoked),
                index_keys(index),
                revoked_keys(revoked),
            )
        };
        for (id, version, reason) in first_yanks.into_iter().chain(second_yanks) {
            add_yank(&mut out, id, version, reason);
        }
        for (key, reason) in first_keys.into_iter().chain(second_keys) {
            add_key(&mut out, key, reason);
        }
        // Transfers are advisory: every distinct one is kept, in document order.
        let transfers: Vec<&KeyTransfer> = if index_first {
            revoked
                .map(|r| r.key_transfers.iter().collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .chain(index.key_transfers.iter())
                .collect()
        } else {
            index
                .key_transfers
                .iter()
                .chain(revoked.map(|r| r.key_transfers.iter()).unwrap_or_default())
                .collect()
        };
        for transfer in transfers {
            add_transfer(&mut out, transfer);
        }
        out
    }

    /// Whether a key is revoked.
    pub fn is_revoked(&self, keyid: &str) -> bool {
        self.revoked_keys.iter().any(|(key, _)| key == keyid)
    }

    /// The reason a release is yanked, if it is.
    pub fn yank_reason(&self, id: &str, version: &sf_mod::ModVersion) -> Option<Option<String>> {
        self.yanked
            .iter()
            .find(|(seen_id, seen, _)| seen_id == id && seen == version)
            .map(|(_, _, reason)| reason.clone())
    }
}

fn add_yank(
    out: &mut EffectiveRevocations,
    id: &str,
    version: sf_mod::ModVersion,
    reason: Option<&str>,
) {
    if let Some(slot) = out
        .yanked
        .iter_mut()
        .find(|(seen_id, seen, _)| seen_id == id && *seen == version)
    {
        if reason.is_some() {
            slot.2 = reason.map(str::to_string);
        }
        return;
    }
    out.yanked
        .push((id.to_string(), version, reason.map(str::to_string)));
}

fn add_key(out: &mut EffectiveRevocations, key: &str, reason: Option<&str>) {
    if let Some(slot) = out.revoked_keys.iter_mut().find(|(seen, _)| seen == key) {
        if reason.is_some() {
            slot.1 = reason.map(str::to_string);
        }
        return;
    }
    out.revoked_keys
        .push((key.to_string(), reason.map(str::to_string)));
}

fn add_transfer(out: &mut EffectiveRevocations, transfer: &KeyTransfer) {
    if !out
        .key_transfers
        .iter()
        .any(|seen| seen.id == transfer.id && seen.from == transfer.from && seen.to == transfer.to)
    {
        out.key_transfers.push(transfer.clone());
    }
}

fn index_yanks(index: &IndexDoc) -> Vec<(&str, sf_mod::ModVersion, Option<&str>)> {
    let mut out = Vec::new();
    for entry in &index.mods {
        for release in &entry.releases {
            if let Some(yank) = &release.yanked {
                out.push((entry.id.as_str(), release.version, yank.reason.as_deref()));
            }
        }
    }
    out
}

fn revoked_yanks(revoked: Option<&RevokedDoc>) -> Vec<(&str, sf_mod::ModVersion, Option<&str>)> {
    let mut out = Vec::new();
    if let Some(revoked) = revoked {
        for yank in &revoked.yanked {
            out.push((yank.id.as_str(), yank.version, yank.reason.as_deref()));
        }
    }
    out
}

fn index_keys(index: &IndexDoc) -> Vec<(&str, Option<&str>)> {
    index
        .revoked_keys
        .iter()
        .map(|key| (key.key.as_str(), key.reason.as_deref()))
        .collect()
}

fn revoked_keys(revoked: Option<&RevokedDoc>) -> Vec<(&str, Option<&str>)> {
    revoked
        .map(|r| {
            r.revoked_keys
                .iter()
                .map(|key| (key.key.as_str(), key.reason.as_deref()))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Serialisation (the index CI and fixture builders write the document the parsers read)
// ---------------------------------------------------------------------------------------------

fn strings(items: &[String]) -> Vec<serde_json::Value> {
    items
        .iter()
        .map(|item| serde_json::Value::String(item.clone()))
        .collect()
}

impl Yank {
    /// The document form (`null` for not yanked is the caller's choice).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "date": self.date.to_text(), "reason": self.reason })
    }
}

impl DepRange {
    /// The document form.
    pub fn to_json(&self) -> serde_json::Value {
        let max = match &self.max_version {
            None => None,
            Some(MaxVersion::Numeric(version)) => Some(version.to_string()),
            Some(MaxVersion::Wildcard(parts)) => {
                let written: Vec<String> = parts
                    .iter()
                    .map(|part| match part {
                        WildPart::Fixed(value) => value.to_string(),
                        WildPart::Any => "x".to_string(),
                    })
                    .collect();
                Some(written.join("."))
            }
        };
        serde_json::json!({
            "id": self.id,
            "min_version": self.min_version.map(|v| v.to_string()),
            "max_version": max,
        })
    }
}

impl Release {
    /// The document form (MODREPO-01-25).
    pub fn to_json(&self) -> serde_json::Value {
        let parts: Vec<serde_json::Value> = self
            .parts
            .iter()
            .map(|part| serde_json::json!({ "size": part.size, "sha256": part.sha256 }))
            .collect();
        let depends: Vec<serde_json::Value> = self.depends.iter().map(DepRange::to_json).collect();
        let conflicts: Vec<serde_json::Value> = self
            .conflicts
            .iter()
            .map(|conflict| serde_json::json!({ "id": conflict.id, "reason": conflict.reason }))
            .collect();
        serde_json::json!({
            "version": self.version.to_string(),
            "size": self.size,
            "sha256": self.sha256,
            "mod_hash": self.mod_hash,
            "parts": parts,
            "urls": strings(&self.urls),
            "signature": self.signature,
            "requires": {
                "openforce": self.requires_openforce.to_text(),
                "package": self.requires_package,
            },
            "depends": depends,
            "conflicts": conflicts,
            "load_after": strings(&self.load_after),
            "published": self.published.to_text(),
            "yanked": self.yanked.as_ref().map(Yank::to_json),
            "changelog": self.changelog,
            "compat": self.compat.as_ref().map(|compat| serde_json::json!({
                "verdict": compat.verdict,
                "checked_with": compat.checked_with,
            })),
            "hot": self.hot,
        })
    }
}

impl ModEntry {
    /// The document form (MODREPO-01-24).
    pub fn to_json(&self) -> serde_json::Value {
        let releases: Vec<serde_json::Value> = self.releases.iter().map(Release::to_json).collect();
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "summary": self.summary,
            "description": self.description,
            "authors": strings(&self.authors),
            "licence": self.licence,
            "redistributable": self.redistributable,
            "kind": self.kind.as_str(),
            "tags": strings(&self.tags),
            "homepage": self.homepage,
            "author_keys": strings(&self.author_keys),
            "releases": releases,
        })
    }
}

impl KeyTransfer {
    /// The document form.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "from": self.from,
            "to": self.to,
            "reason": self.reason,
        })
    }
}

impl RevokedKey {
    /// The document form.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "key": self.key, "reason": self.reason })
    }
}

impl IndexDoc {
    /// The document text; [`IndexDoc::parse`] reads it back.
    pub fn to_json(&self) -> String {
        let mods: Vec<serde_json::Value> = self.mods.iter().map(ModEntry::to_json).collect();
        let transfers: Vec<serde_json::Value> = self
            .key_transfers
            .iter()
            .map(KeyTransfer::to_json)
            .collect();
        let revoked: Vec<serde_json::Value> =
            self.revoked_keys.iter().map(RevokedKey::to_json).collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": INDEX_FORMAT,
            "repo": self.repo,
            "game": self.game,
            "serial": self.serial,
            "generated": format_timestamp_of(self.generated),
            "expires": self.expires.to_text(),
            "mods": mods,
            "key_transfers": transfers,
            "revoked_keys": revoked,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }
}

impl RevokedDoc {
    /// The document text; [`RevokedDoc::parse`] reads it back.
    pub fn to_json(&self) -> String {
        let yanked: Vec<serde_json::Value> = self
            .yanked
            .iter()
            .map(|yank| {
                serde_json::json!({
                    "id": yank.id,
                    "version": yank.version.to_string(),
                    "date": yank.date.to_text(),
                    "reason": yank.reason,
                })
            })
            .collect();
        let revoked: Vec<serde_json::Value> =
            self.revoked_keys.iter().map(RevokedKey::to_json).collect();
        let transfers: Vec<serde_json::Value> = self
            .key_transfers
            .iter()
            .map(KeyTransfer::to_json)
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": REVOKED_FORMAT,
            "repo": self.repo,
            "game": self.game,
            "serial": self.serial,
            "generated": format_timestamp_of(self.generated),
            "expires": self.expires.to_text(),
            "yanked": yanked,
            "revoked_keys": revoked,
            "key_transfers": transfers,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }
}

/// A date in the timestamp spelling the writers use (midnight UTC, MODREPO-01-23).
fn format_timestamp_of(date: Date) -> String {
    crate::text::format_timestamp(date.to_unix())
}

// ---------------------------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------------------------

fn need_str(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<String, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("has no \"{key}\" string"))
}

fn opt_str(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(other) => Err(format!("\"{key}\" must be a string, got {other}")),
    }
}

fn need_bool(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<bool, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| format!("has no boolean \"{key}\""))
}

fn opt_bool(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<bool, String> {
    match object.get(key) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(b)) => Ok(*b),
        Some(other) => Err(format!("\"{key}\" must be a boolean, got {other}")),
    }
}

fn need_u64(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<u64, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| format!("has no whole-number \"{key}\""))
}

fn need_array<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a Vec<serde_json::Value>, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("has no \"{key}\" array"))
}

fn need_date(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Date, String> {
    let text = need_str(object, key)?;
    Date::parse(&text)
        .ok_or_else(|| format!("\"{key}\" {text:?} is not a YYYY-MM-DD date (MODREPO-01-23)"))
}

fn check_display(text: &str, max: usize, what: &str) -> Result<(), String> {
    if text.len() > max || !text::display_text_ok(text, false) {
        return Err(format!(
            "{what} is over {max} bytes or holds a control character (MODREPO-01-05, -72)"
        ));
    }
    Ok(())
}

fn check_short_id(text: &str, what: &str) -> Result<(), String> {
    if !text::is_id(text) {
        return Err(format!("{what} {text:?} is not a plain id (MODREPO-01-35)"));
    }
    Ok(())
}

fn check_version_text(text: &str, what: &str) -> Result<sf_mod::ModVersion, String> {
    text::parse_version(text).ok_or_else(|| {
        format!(
            "{what} {text:?} is not a version of at most {MAX_VERSION_BYTES} bytes (MODREPO-01-35)"
        )
    })
}

fn parse_url_array(
    value: &serde_json::Value,
    max: usize,
    what: &str,
) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("{what} must be an array"))?;
    if items.len() > max {
        return Err(format!(
            "{what} holds {} entries; the maximum is {max}",
            items.len()
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let url = item
            .as_str()
            .ok_or_else(|| format!("{what} holds a non-string"))?;
        if !text::is_repo_url(url) {
            return Err(format!(
                "{what} entry {url:?} is not an https URL of at most {MAX_URL_BYTES} bytes \
                 (MODREPO-01-48, -49)"
            ));
        }
        out.push(url.to_string());
    }
    Ok(out)
}

fn parse_transfer(value: &serde_json::Value, index: usize) -> Result<KeyTransfer, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("key_transfers[{index}] is not an object"))?;
    let id = need_str(object, "id")?;
    check_short_id(&id, "id")?;
    let from = need_str(object, "from")?;
    let to = need_str(object, "to")?;
    for key in [&from, &to] {
        if !text::is_keyid(key) {
            return Err(format!(
                "key_transfers[{index}]: {key:?} is not a 16-hex keyid (MODREPO-01-33)"
            ));
        }
    }
    let reason = opt_str(object, "reason")?;
    if let Some(reason) = &reason {
        check_display(reason, MAX_REASON_BYTES, "reason")?;
    }
    Ok(KeyTransfer {
        id,
        from,
        to,
        reason,
    })
}

fn parse_revoked_key(value: &serde_json::Value, index: usize) -> Result<RevokedKey, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("revoked_keys[{index}] is not an object"))?;
    let key = need_str(object, "key")?;
    if !text::is_keyid(&key) {
        return Err(format!(
            "revoked_keys[{index}]: {key:?} is not a 16-hex keyid (MODREPO-01-33)"
        ));
    }
    let reason = opt_str(object, "reason")?;
    if let Some(reason) = &reason {
        check_display(reason, MAX_REASON_BYTES, "reason")?;
    }
    Ok(RevokedKey { key, reason })
}

fn parse_part(value: &serde_json::Value, index: usize) -> Result<Part, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("parts[{index}] is not an object"))?;
    let size = need_u64(object, "size")?;
    if !(1..=MAX_PART_SIZE).contains(&size) {
        return Err(format!(
            "parts[{index}]: size {size} is not 1..={MAX_PART_SIZE} (MODREPO-01-65)"
        ));
    }
    let sha256 = need_str(object, "sha256")?;
    if !text::is_sha256(&sha256) {
        return Err(format!(
            "parts[{index}]: sha256 is not 64 lower-case hex digits (MODREPO-01-63)"
        ));
    }
    Ok(Part { size, sha256 })
}

fn parse_dep_range(value: &serde_json::Value, index: usize) -> Result<DepRange, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("depends[{index}] is not an object"))?;
    let id = need_str(object, "id")?;
    check_short_id(&id, "depends id")?;
    let min_version = match opt_str(object, "min_version")? {
        None => None,
        Some(text) => Some(check_version_text(&text, "min_version")?),
    };
    let max_version = match opt_str(object, "max_version")? {
        None => None,
        Some(text) => Some(MaxVersion::parse(&text).ok_or_else(|| {
            format!("depends[{index}]: max_version {text:?} does not parse (MODREPO-01-31)")
        })?),
    };
    if let (Some(min), Some(MaxVersion::Numeric(max))) = (&min_version, &max_version) {
        if min >= max {
            return Err(format!(
                "depends[{index}]: min_version {min} is not below max_version {max} (MODREPO-01-31)"
            ));
        }
    }
    Ok(DepRange {
        id,
        min_version,
        max_version,
    })
}

fn parse_conflict(value: &serde_json::Value, index: usize) -> Result<Conflict, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("conflicts[{index}] is not an object"))?;
    let id = need_str(object, "id")?;
    check_short_id(&id, "conflict id")?;
    let reason = opt_str(object, "reason")?;
    if let Some(reason) = &reason {
        check_display(reason, MAX_REASON_BYTES, "conflict reason")?;
    }
    Ok(Conflict { id, reason })
}

fn parse_yank(value: &serde_json::Value) -> Result<Option<Yank>, String> {
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Object(object) => {
            let date = need_date(object, "date")?;
            let reason = opt_str(object, "reason")?;
            if let Some(reason) = &reason {
                check_display(reason, MAX_REASON_BYTES, "yank reason")?;
            }
            Ok(Some(Yank { date, reason }))
        }
        other => Err(format!("\"yanked\" must be null or an object, got {other}")),
    }
}

fn parse_release(value: &serde_json::Value, index: usize) -> Result<Release, String> {
    let bad = |why: String| format!("releases[{index}]: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| bad("is not an object".to_string()))?;
    let version_text = need_str(object, "version").map_err(bad)?;
    let version = check_version_text(&version_text, "version").map_err(bad)?;
    let size = need_u64(object, "size").map_err(bad)?;
    if !(1..=MAX_RELEASE_SIZE).contains(&size) {
        return Err(bad(format!(
            "size {size} is not 1..={MAX_RELEASE_SIZE} (MODREPO-01-65)"
        )));
    }
    let sha256 = need_str(object, "sha256").map_err(bad)?;
    if !text::is_sha256(&sha256) {
        return Err(bad(
            "sha256 is not 64 lower-case hex digits (MODREPO-01-63)".to_string(),
        ));
    }
    let mod_hash = need_str(object, "mod_hash").map_err(bad)?;
    if !text::is_mod_hash(&mod_hash) {
        return Err(bad(
            "mod_hash is not 16 lower-case hex digits (MODREPO-01-64)".to_string(),
        ));
    }
    let parts = match object.get("parts") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(items)) => {
            if items.len() > MAX_PARTS {
                return Err(bad(format!(
                    "{} parts; the maximum is {MAX_PARTS} (MODREPO-01-50)",
                    items.len()
                )));
            }
            let mut out = Vec::with_capacity(items.len());
            for (part_index, item) in items.iter().enumerate() {
                out.push(parse_part(item, part_index).map_err(bad)?);
            }
            out
        }
        Some(other) => return Err(bad(format!("\"parts\" must be an array, got {other}"))),
    };
    if size > MAX_PART_SIZE && parts.is_empty() {
        return Err(bad(format!(
            "size {size} is over 2 GiB and needs parts (MODREPO-01-28)"
        )));
    }
    if !parts.is_empty() {
        if size <= MAX_PART_SIZE {
            return Err(bad(format!(
                "size {size} fits one part, so parts must be absent (MODREPO-01-28)"
            )));
        }
        let mut total: u64 = 0;
        for part in &parts {
            total = total.saturating_add(part.size);
        }
        if total != size {
            return Err(bad(format!(
                "the parts sum to {total}, not the release size {size} (MODREPO-01-28)"
            )));
        }
    }
    let urls = parse_url_array(
        object
            .get("urls")
            .ok_or_else(|| bad("has no \"urls\"".to_string()))?,
        MAX_URLS_PER_RELEASE,
        "urls",
    )
    .map_err(bad)?;
    if urls.is_empty() {
        return Err(bad(
            "urls is empty; 1..=16 are required (MODREPO-01-47)".to_string()
        ));
    }
    for url in &urls {
        if !parts.is_empty() && url.len() + ".part63".len() > MAX_URL_BYTES {
            return Err(bad(format!(
                "url {url:?} plus a part suffix would pass {MAX_URL_BYTES} bytes (MODREPO-01-28)"
            )));
        }
    }
    let signature = need_str(object, "signature").map_err(bad)?;
    if signature.is_empty() || signature.len() > MAX_RELEASE_SIGNATURE_BYTES {
        return Err(bad(format!(
            "signature is 1..={MAX_RELEASE_SIGNATURE_BYTES} bytes (MODREPO-01-66)"
        )));
    }
    let requires = object
        .get("requires")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| bad("has no \"requires\" object".to_string()))?;
    let requires_openforce_text = need_str(requires, "openforce").map_err(bad)?;
    let requires_openforce = SetupReq::parse(&requires_openforce_text).ok_or_else(|| {
        bad(format!(
            "requires.openforce {requires_openforce_text:?} is not \"*\" or \">=X.Y.Z\" (MODREPO-01-30)"
        ))
    })?;
    let requires_package = need_str(requires, "package").map_err(bad)?;
    if requires_package.is_empty() || requires_package.len() > 64 {
        return Err(bad("requires.package is not a short string".to_string()));
    }
    let parse_array = |key: &str, max: usize, what: &str| -> Result<&[serde_json::Value], String> {
        let items = match object.get(key) {
            None | Some(serde_json::Value::Null) => return Ok(&[]),
            Some(serde_json::Value::Array(items)) => items,
            Some(other) => return Err(bad(format!("\"{key}\" must be an array, got {other}"))),
        };
        if items.len() > max {
            return Err(bad(format!(
                "{what} holds {} entries; the maximum is {max}",
                items.len()
            )));
        }
        Ok(items)
    };
    let depends_values = parse_array("depends", MAX_DEPENDS, "depends")?;
    let mut depends = Vec::with_capacity(depends_values.len());
    for (dep_index, item) in depends_values.iter().enumerate() {
        depends.push(parse_dep_range(item, dep_index).map_err(bad)?);
    }
    let conflicts_values = parse_array("conflicts", MAX_CONFLICTS, "conflicts")?;
    let mut conflicts = Vec::with_capacity(conflicts_values.len());
    for (conflict_index, item) in conflicts_values.iter().enumerate() {
        conflicts.push(parse_conflict(item, conflict_index).map_err(bad)?);
    }
    let load_after_values = parse_array("load_after", MAX_LOAD_AFTER, "load_after")?;
    let mut load_after = Vec::with_capacity(load_after_values.len());
    for item in load_after_values {
        let id = item
            .as_str()
            .ok_or_else(|| bad("load_after holds a non-string".to_string()))?;
        check_short_id(id, "load_after id").map_err(bad)?;
        load_after.push(id.to_string());
    }
    let published = need_date(object, "published").map_err(bad)?;
    let yanked = match object.get("yanked") {
        None => None,
        Some(value) => parse_yank(value).map_err(bad)?,
    };
    let changelog = opt_str(object, "changelog").map_err(bad)?;
    if let Some(changelog) = &changelog {
        if changelog.len() > MAX_CHANGELOG_BYTES || !text::display_text_ok(changelog, true) {
            return Err(bad(format!(
                "changelog is over {MAX_CHANGELOG_BYTES} bytes or holds a control character (MODREPO-01-58, -72)"
            )));
        }
    }
    let compat = match object.get("compat") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Object(compat)) => {
            let verdict = need_str(compat, "verdict").map_err(bad)?;
            if !COMPAT_VERDICTS.contains(&verdict.as_str()) {
                return Err(bad(format!(
                    "compat.verdict {verdict:?} is outside the closed list (MODREPO-01-07, -73)"
                )));
            }
            let checked_with = need_str(compat, "checked_with").map_err(bad)?;
            check_display(&checked_with, 80, "compat.checked_with").map_err(bad)?;
            Some(CompatHint {
                verdict,
                checked_with,
            })
        }
        Some(other) => return Err(bad(format!("\"compat\" must be an object, got {other}"))),
    };
    let hot = opt_bool(object, "hot").map_err(bad)?;
    Ok(Release {
        version,
        size,
        sha256,
        mod_hash,
        parts,
        urls,
        signature,
        requires_openforce,
        requires_package,
        depends,
        conflicts,
        load_after,
        published,
        yanked,
        changelog,
        compat,
        hot,
    })
}

fn parse_mod_entry(
    value: &serde_json::Value,
    index: usize,
    notes: &mut Vec<String>,
) -> Result<ModEntry, String> {
    let bad = |why: String| format!("mods[{index}]: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| bad("is not an object".to_string()))?;
    let id = need_str(object, "id").map_err(bad)?;
    check_short_id(&id, "id").map_err(bad)?;
    let name = need_str(object, "name").map_err(bad)?;
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(bad(format!(
            "name is 1..={MAX_NAME_BYTES} bytes (MODREPO-01-55)"
        )));
    }
    check_display(&name, MAX_NAME_BYTES, "name").map_err(bad)?;
    let summary = need_str(object, "summary").map_err(bad)?;
    check_display(&summary, MAX_SUMMARY_BYTES, "summary").map_err(bad)?;
    let description = need_str(object, "description").map_err(bad)?;
    if description.len() > MAX_DESCRIPTION_BYTES || !text::display_text_ok(&description, true) {
        return Err(bad(format!(
            "description is over {MAX_DESCRIPTION_BYTES} bytes or holds a control character (MODREPO-01-57, -72)"
        )));
    }
    let author_values = need_array(object, "authors").map_err(bad)?;
    if author_values.is_empty() || author_values.len() > MAX_AUTHORS {
        return Err(bad(format!(
            "authors holds {} entries; 1..={MAX_AUTHORS} (MODREPO-01-59)",
            author_values.len()
        )));
    }
    let mut authors = Vec::with_capacity(author_values.len());
    for item in author_values {
        let author = item
            .as_str()
            .ok_or_else(|| bad("authors holds a non-string".to_string()))?;
        if author.is_empty() || author.len() > MAX_AUTHOR_BYTES {
            return Err(bad(format!(
                "an author is 1..={MAX_AUTHOR_BYTES} bytes (MODREPO-01-59)"
            )));
        }
        check_display(author, MAX_AUTHOR_BYTES, "author").map_err(bad)?;
        authors.push(author.to_string());
    }
    let licence = need_str(object, "licence").map_err(bad)?;
    if licence.is_empty() || licence.len() > MAX_LICENCE_BYTES {
        return Err(bad(format!(
            "licence is 1..={MAX_LICENCE_BYTES} bytes (MODREPO-01-37)"
        )));
    }
    check_display(&licence, MAX_LICENCE_BYTES, "licence").map_err(bad)?;
    let redistributable = need_bool(object, "redistributable").map_err(bad)?;
    let kind_text = need_str(object, "kind").map_err(bad)?;
    let kind = ModKind::parse(&kind_text).ok_or_else(|| {
        bad(format!(
            "kind {kind_text:?} is outside the closed list (MODREPO-01-07)"
        ))
    })?;
    let tag_values = need_array(object, "tags").map_err(bad)?;
    if tag_values.len() > MAX_TAGS {
        return Err(bad(format!(
            "{} tags; the maximum is {MAX_TAGS} (MODREPO-01-60)",
            tag_values.len()
        )));
    }
    let mut tags: Vec<String> = Vec::with_capacity(tag_values.len());
    let mut tag_seen: BTreeSet<String> = BTreeSet::new();
    for item in tag_values {
        let tag = item
            .as_str()
            .ok_or_else(|| bad("tags holds a non-string".to_string()))?;
        if tag.len() > MAX_TAG_BYTES || !TAGS.contains(&tag) {
            return Err(bad(format!(
                "tag {tag:?} is outside the closed list (MODREPO-01-07, -60)"
            )));
        }
        if !tag_seen.insert(tag.to_string()) {
            return Err(bad(format!("tag {tag:?} is listed twice (MODREPO-01-60)")));
        }
        tags.push(tag.to_string());
    }
    let homepage = opt_str(object, "homepage").map_err(bad)?;
    if let Some(homepage) = &homepage {
        if !text::is_https_url(homepage) {
            return Err(bad(format!(
                "homepage {homepage:?} is not an https URL of at most {MAX_URL_BYTES} bytes (MODREPO-01-38, -70)"
            )));
        }
    }
    let author_key_values = need_array(object, "author_keys").map_err(bad)?;
    if author_key_values.is_empty() || author_key_values.len() > MAX_AUTHOR_KEYS {
        return Err(bad(format!(
            "author_keys holds {} entries; 1..={MAX_AUTHOR_KEYS} (MODREPO-01-54)",
            author_key_values.len()
        )));
    }
    let mut author_keys = Vec::with_capacity(author_key_values.len());
    let mut key_seen: BTreeSet<String> = BTreeSet::new();
    for item in author_key_values {
        let key = item
            .as_str()
            .ok_or_else(|| bad("author_keys holds a non-string".to_string()))?;
        if !text::is_keyid(key) {
            return Err(bad(format!(
                "author key {key:?} is not 16 lower-case hex digits (MODREPO-01-54)"
            )));
        }
        if !key_seen.insert(key.to_string()) {
            return Err(bad(format!(
                "author key {key:?} is listed twice (MODREPO-01-54)"
            )));
        }
        author_keys.push(key.to_string());
    }
    let release_values = need_array(object, "releases").map_err(bad)?;
    if release_values.is_empty() || release_values.len() > MAX_RELEASES_PER_MOD {
        return Err(bad(format!(
            "releases holds {} entries; 1..={MAX_RELEASES_PER_MOD} (MODREPO-01-46)",
            release_values.len()
        )));
    }
    let mut releases: Vec<Release> = Vec::with_capacity(release_values.len());
    let mut version_seen: BTreeSet<sf_mod::ModVersion> = BTreeSet::new();
    for (release_index, item) in release_values.iter().enumerate() {
        match parse_release(item, release_index) {
            Ok(release) if version_seen.insert(release.version) => releases.push(release),
            Ok(release) => notes.push(format!(
                "mods[{index}]: release {} is listed twice; the first entry stays",
                release.version
            )),
            Err(e) => notes.push(format!("mods[{index}]: {e}; the release is dropped")),
        }
    }
    if releases.is_empty() {
        return Err(bad("no release parsed".to_string()));
    }
    Ok(ModEntry {
        id,
        name,
        summary,
        description,
        authors,
        licence,
        redistributable,
        kind,
        tags,
        homepage,
        author_keys,
        releases,
    })
}

// ---------------------------------------------------------------------------------------------
// Document parsing
// ---------------------------------------------------------------------------------------------

fn parse_header<'a>(
    value: &'a serde_json::Value,
    format: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "the document must be a single JSON object".to_string())?;
    let found = object
        .get("format")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "the document has no \"format\" string".to_string())?;
    if found != format {
        return Err(format!(
            "the document format is {found:?}; this build reads {format:?} (MODREPO-01-03)"
        ));
    }
    Ok(object)
}

fn parse_identity(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(String, String), String> {
    let repo = need_str(object, "repo")?;
    check_short_id(&repo, "repo")?;
    let game = need_str(object, "game")?;
    if !crate::root::GAMES.contains(&game.as_str()) {
        return Err(format!("\"game\" {game:?} is not sf1 or sf2"));
    }
    Ok((repo, game))
}

impl IndexDoc {
    /// Parse an `index.json` image, bounded (MODREPO-01-20..-73, -159).
    pub fn parse(bytes: &[u8]) -> Result<Parsed<IndexDoc>, String> {
        if bytes.len() as u64 > INDEX_MAX_RAW {
            return Err(format!(
                "the index is {} bytes; the maximum is {INDEX_MAX_RAW} (MODREPO-01-39)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the index nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = parse_header(&value, INDEX_FORMAT)?;
        let (repo, game) = parse_identity(object)?;
        let serial = need_u64(object, "serial")?;
        let generated_text = need_str(object, "generated")?;
        let generated = text::parse_timestamp(&generated_text).ok_or_else(|| {
            format!("\"generated\" {generated_text:?} is not YYYY-MM-DDTHH:MM:SSZ (MODREPO-01-23)")
        })?;
        let expires = need_date(object, "expires")?;
        let mod_values = need_array(object, "mods")?;
        if mod_values.len() > MAX_INDEX_MODS {
            return Err(format!(
                "the index lists {} mods; the maximum is {MAX_INDEX_MODS} (MODREPO-01-45)",
                mod_values.len()
            ));
        }
        let mut notes: Vec<String> = Vec::new();
        let mut mods: Vec<ModEntry> = Vec::new();
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();
        for (index, item) in mod_values.iter().enumerate() {
            match parse_mod_entry(item, index, &mut notes) {
                Ok(entry) if seen_ids.insert(entry.id.clone()) => mods.push(entry),
                Ok(entry) => notes.push(format!(
                    "mods[{index}]: {:?} is listed twice; the first entry stays",
                    entry.id
                )),
                Err(e) => notes.push(format!("{e}; the entry is dropped")),
            }
        }
        let mut key_transfers: Vec<KeyTransfer> = Vec::new();
        if let Some(items) = object.get("key_transfers") {
            let items = items
                .as_array()
                .ok_or_else(|| "\"key_transfers\" must be an array".to_string())?;
            if items.len() > crate::limits::MAX_REVOKED_TRANSFERS {
                return Err(format!(
                    "{} key transfers; the maximum is {} (MODREPO-01-71)",
                    items.len(),
                    crate::limits::MAX_REVOKED_TRANSFERS
                ));
            }
            for (index, item) in items.iter().enumerate() {
                match parse_transfer(item, index) {
                    Ok(transfer) => key_transfers.push(transfer),
                    Err(e) => notes.push(format!("{e}; the entry is dropped")),
                }
            }
        }
        let mut revoked_keys: Vec<RevokedKey> = Vec::new();
        if let Some(items) = object.get("revoked_keys") {
            let items = items
                .as_array()
                .ok_or_else(|| "\"revoked_keys\" must be an array".to_string())?;
            if items.len() > MAX_REVOKED_KEYS {
                return Err(format!(
                    "{} revoked keys; the maximum is {MAX_REVOKED_KEYS} (MODREPO-01-71)",
                    items.len()
                ));
            }
            for (index, item) in items.iter().enumerate() {
                match parse_revoked_key(item, index) {
                    Ok(key) => revoked_keys.push(key),
                    Err(e) => notes.push(format!("{e}; the entry is dropped")),
                }
            }
        }
        Ok(Parsed {
            value: IndexDoc {
                repo,
                game,
                serial,
                generated,
                expires,
                mods,
                key_transfers,
                revoked_keys,
            },
            notes,
        })
    }

    /// Parse the optional compressed index under its window and ratio guards
    /// (MODREPO-01-40..43).
    pub fn parse_zstd(compressed: &[u8]) -> Result<Parsed<IndexDoc>, String> {
        let decoded = decode_index_zstd(compressed)?;
        Self::parse(&decoded)
    }
}

impl RevokedDoc {
    /// Parse a `revoked.json` image (MODREPO-01-34, -71).
    pub fn parse(bytes: &[u8]) -> Result<Parsed<RevokedDoc>, String> {
        if bytes.len() as u64 > REVOKED_MAX_BYTES {
            return Err(format!(
                "revoked.json is {} bytes; the maximum is {REVOKED_MAX_BYTES} (MODREPO-01-71)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("revoked.json nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = parse_header(&value, REVOKED_FORMAT)?;
        let (repo, game) = parse_identity(object)?;
        let serial = need_u64(object, "serial")?;
        let generated_text = need_str(object, "generated")?;
        let generated = text::parse_timestamp(&generated_text).ok_or_else(|| {
            format!("\"generated\" {generated_text:?} is not RFC 3339 (MODREPO-01-23)")
        })?;
        let expires = need_date(object, "expires")?;
        let mut notes: Vec<String> = Vec::new();
        let yanked_values = need_array(object, "yanked")?;
        if yanked_values.len() > MAX_REVOKED_YANKED {
            return Err(format!(
                "{} yanked entries; the maximum is {MAX_REVOKED_YANKED} (MODREPO-01-71)",
                yanked_values.len()
            ));
        }
        let mut yanked: Vec<RevokedYank> = Vec::new();
        for (index, item) in yanked_values.iter().enumerate() {
            match parse_revoked_yank(item, index) {
                Ok(yank) => yanked.push(yank),
                Err(e) => notes.push(format!("{e}; the entry is dropped")),
            }
        }
        let key_values = need_array(object, "revoked_keys")?;
        if key_values.len() > MAX_REVOKED_KEYS {
            return Err(format!(
                "{} revoked keys; the maximum is {MAX_REVOKED_KEYS} (MODREPO-01-71)",
                key_values.len()
            ));
        }
        let mut revoked_keys: Vec<RevokedKey> = Vec::new();
        for (index, item) in key_values.iter().enumerate() {
            match parse_revoked_key(item, index) {
                Ok(key) => revoked_keys.push(key),
                Err(e) => notes.push(format!("{e}; the entry is dropped")),
            }
        }
        let transfer_values = need_array(object, "key_transfers")?;
        if transfer_values.len() > MAX_REVOKED_TRANSFERS {
            return Err(format!(
                "{} key transfers; the maximum is {MAX_REVOKED_TRANSFERS} (MODREPO-01-71)",
                transfer_values.len()
            ));
        }
        let mut key_transfers: Vec<KeyTransfer> = Vec::new();
        for (index, item) in transfer_values.iter().enumerate() {
            match parse_transfer(item, index) {
                Ok(transfer) => key_transfers.push(transfer),
                Err(e) => notes.push(format!("{e}; the entry is dropped")),
            }
        }
        Ok(Parsed {
            value: RevokedDoc {
                repo,
                game,
                serial,
                generated,
                expires,
                yanked,
                revoked_keys,
                key_transfers,
            },
            notes,
        })
    }
}

fn parse_revoked_yank(value: &serde_json::Value, index: usize) -> Result<RevokedYank, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("yanked[{index}] is not an object"))?;
    let id = need_str(object, "id")?;
    check_short_id(&id, "id")?;
    let version_text = need_str(object, "version")?;
    let version = check_version_text(&version_text, "version")?;
    let date = need_date(object, "date")?;
    let reason = opt_str(object, "reason")?;
    if let Some(reason) = &reason {
        check_display(reason, MAX_REASON_BYTES, "reason")?;
    }
    Ok(RevokedYank {
        id,
        version,
        date,
        reason,
    })
}

/// Decode `index.json.zst` under the guards of MODREPO-01-40..43: the compressed size, the
/// declared window (8 MiB), the decoded size (64 MiB) and the ratio (16x).
pub fn decode_index_zstd(compressed: &[u8]) -> Result<Vec<u8>, String> {
    if compressed.len() as u64 > INDEX_MAX_ZSTD {
        return Err(format!(
            "index.json.zst is {} bytes; the maximum is {INDEX_MAX_ZSTD} (MODREPO-01-40)",
            compressed.len()
        ));
    }
    let ratio_limit = (compressed.len() as u64)
        .saturating_mul(ZSTD_MAX_RATIO)
        .min(INDEX_MAX_DECODED);
    let window_log = {
        let mut log = 10u32;
        while (1u64 << log) < ZSTD_MAX_WINDOW {
            log += 1;
        }
        log
    };
    let mut context = zstd::zstd_safe::DCtx::create();
    context
        .set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(window_log))
        .map_err(|e| format!("cannot set the zstd window limit: {e}"))?;
    let mut decoder = zstd::stream::read::Decoder::with_context(compressed, &mut context);
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        use std::io::Read;
        let read = decoder
            .read(&mut chunk)
            .map_err(|e| format!("index.json.zst does not decode: {e}"))?;
        if read == 0 {
            break;
        }
        let next = (out.len() as u64).saturating_add(read as u64);
        if next > INDEX_MAX_DECODED {
            return Err(format!(
                "index.json.zst decodes to more than {INDEX_MAX_DECODED} bytes (MODREPO-01-41)"
            ));
        }
        if next > ratio_limit {
            return Err(format!(
                "index.json.zst passes the {ZSTD_MAX_RATIO}x ratio guard (MODREPO-01-43)"
            ));
        }
        out.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    Ok(out)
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

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const KEY: &str = "0123456789abcdef";

    fn release_json(version: &str, extra: &str) -> String {
        format!(
            r#"{{ "version": "{version}", "size": 100, "sha256": "{SHA}", "mod_hash": "{KEY}",
                 "urls": ["https://example.invalid/m.ofpak"],
                 "signature": "untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB",
                 "requires": {{ "openforce": "*", "package": "{PACKAGE_SCHEMA}" }},
                 "published": "2026-12-01", "yanked": null, "hot": false {extra} }}"#
        )
    }

    fn index_json(mods: &str) -> String {
        format!(
            r#"{{ "format": "{INDEX_FORMAT}", "repo": "demo", "game": "sf1", "serial": 7,
                 "generated": "2026-12-19T10:00:00Z", "expires": "2027-03-19",
                 "mods": [{mods}] }}"#
        )
    }

    fn mod_json(releases: &str) -> String {
        format!(
            r#"{{ "id": "demo", "name": "Demo", "summary": "s", "description": "d",
                 "authors": ["a"], "licence": "CC0-1.0", "redistributable": true,
                 "kind": "overlay", "tags": ["campaign"], "author_keys": ["{KEY}"],
                 "releases": [{releases}] }}"#
        )
    }

    /// MODREPO-01-20..-25: a full entry parses; a bad release is dropped; a mod with no
    /// release left is dropped; a duplicate version is dropped.
    #[test]
    fn index_entries_are_bounded_and_dropped_with_notes() {
        let good = release_json("1.0.0", "");
        let bad = release_json("2.0.0", "").replace("\"size\": 100", "\"size\": 0");
        let text = index_json(&mod_json(&format!("{good}, {bad}, {good}")));
        let parsed = IndexDoc::parse(text.as_bytes()).unwrap();
        assert_eq!(parsed.value.mods.len(), 1);
        assert_eq!(parsed.value.mods[0].releases.len(), 1);
        assert!(
            !parsed.notes.is_empty(),
            "the bad and duplicate releases noted"
        );
        assert!(
            parsed.notes.iter().any(|n| n.contains("releases[1]")),
            "{:?}",
            parsed.notes
        );

        // A bad document: an unknown major, a missing field, a wrong game.
        for bad_doc in [
            text.replace(INDEX_FORMAT, "openforce.modindex.v2"),
            text.replace("\"serial\": 7", "\"serial\": \"7\""),
            text.replace("\"game\": \"sf1\"", "\"game\": \"sf9\""),
            text.replace("\"expires\": \"2027-03-19\"", "\"expires\": \"19.03.2027\""),
        ] {
            assert!(IndexDoc::parse(bad_doc.as_bytes()).is_err(), "{bad_doc}");
        }
    }

    /// MODREPO-01-26: the statement is exactly the six LF-terminated lines.
    #[test]
    fn release_statement_is_six_lines() {
        let text = index_json(&mod_json(&release_json("1.2.0", "")));
        let parsed = IndexDoc::parse(text.as_bytes()).unwrap();
        let release = &parsed.value.mods[0].releases[0];
        let statement = String::from_utf8(release.statement("demo")).unwrap();
        assert_eq!(
            statement,
            format!(
                "openforce.release.v1\nid demo\nversion 1.2.0\nsize 100\nsha256 {SHA}\nmod_hash {KEY}\n"
            )
        );
    }

    /// MODREPO-01-31: the range grammar (numeric exclusive, wildcard prefix) and matching.
    #[test]
    fn dependency_ranges_match() {
        let range = |text: &str| -> DepRange {
            let value: serde_json::Value =
                serde_json::from_str(&format!(r#"{{ "id": "dep", "max_version": "{text}" }}"#))
                    .unwrap();
            parse_dep_range(&value, 0).unwrap()
        };
        let v = |text: &str| sf_mod::ModVersion::parse(text).unwrap();
        let numeric = range("2.0");
        assert!(numeric.matches(&v("1.9.9")));
        assert!(!numeric.matches(&v("2.0")));
        let wildcard = range("0.x");
        assert!(wildcard.matches(&v("0.1")));
        assert!(wildcard.matches(&v("0.9.9")));
        assert!(!wildcard.matches(&v("1.0")));
        assert!(MaxVersion::parse("1.x.2").is_none());
        let min = {
            let value: serde_json::Value =
                serde_json::from_str(r#"{ "id": "dep", "min_version": "1.2.0" }"#).unwrap();
            parse_dep_range(&value, 0).unwrap()
        };
        assert!(!min.matches(&v("1.1.9")));
        assert!(min.matches(&v("1.2")));
        let contradictory: serde_json::Value =
            serde_json::from_str(r#"{ "id": "dep", "min_version": "2.0", "max_version": "2.0" }"#)
                .unwrap();
        assert!(parse_dep_range(&contradictory, 0).is_err());
    }

    /// MODREPO-01-30: the setup requirement is `*` or `>=X.Y.Z`.
    #[test]
    fn setup_requirement_parses() {
        let v = |text: &str| sf_mod::ModVersion::parse(text).unwrap();
        assert_eq!(SetupReq::parse("*"), Some(SetupReq::Any));
        let at_least = SetupReq::parse(">=0.3.0").unwrap();
        assert!(at_least.matches(&v("0.3.1")));
        assert!(!at_least.matches(&v("0.2.9")));
        assert_eq!(SetupReq::parse(">0.3"), None);
        assert_eq!(SetupReq::parse("0.3"), None);
    }

    /// MODREPO-01-34: the effective sets are the union; the newer document's reason wins.
    #[test]
    fn effective_revocations_union() {
        let index_text = index_json(&mod_json(&release_json(
            "1.0.0",
            r#", "yanked": { "date": "2026-12-02", "reason": "broken map" }"#,
        )));
        let index = IndexDoc::parse(index_text.as_bytes()).unwrap().value;
        let revoked_text = format!(
            r#"{{ "format": "{REVOKED_FORMAT}", "repo": "demo", "game": "sf1", "serial": 9,
                 "generated": "2026-12-19T10:00:00Z", "expires": "2027-03-19",
                 "yanked": [ {{ "id": "demo", "version": "1.0.0", "date": "2026-12-03", "reason": "newer reason" }},
                             {{ "id": "demo", "version": "2.0.0", "date": "2026-12-03" }} ],
                 "revoked_keys": [ {{ "key": "aaaaaaaabbbbbbbb", "reason": "stolen" }} ],
                 "key_transfers": [] }}"#
        );
        let revoked = RevokedDoc::parse(revoked_text.as_bytes()).unwrap().value;
        let effective = EffectiveRevocations::of(&index, Some(&revoked));
        let version = sf_mod::ModVersion::parse("1.0.0").unwrap();
        // The revoked document has the higher serial, so its reason wins.
        assert_eq!(
            effective.yank_reason("demo", &version),
            Some(Some("newer reason".to_string()))
        );
        assert!(effective.is_revoked("aaaaaaaabbbbbbbb"));
        assert!(!effective.is_revoked("ccccccccdddddddd"));
    }

    /// MODREPO-01-40..43: zstd decoding is guarded by size and ratio.
    #[test]
    fn zstd_index_is_guarded() {
        let text = index_json(&mod_json(&release_json("1.0.0", "")));
        let compressed = zstd::bulk::compress(text.as_bytes(), 3).unwrap();
        let decoded = decode_index_zstd(&compressed).unwrap();
        assert_eq!(decoded, text.as_bytes());
        let parsed = IndexDoc::parse_zstd(&compressed).unwrap();
        assert_eq!(parsed.value.mods.len(), 1);
        // A highly compressible payload over the ratio guard is refused.
        let bomb = zstd::bulk::compress(&vec![b' '; 1_000_000], 19).unwrap();
        let err = decode_index_zstd(&bomb).unwrap_err();
        assert!(err.contains("MODREPO-01-4"), "{err}");
    }
}
