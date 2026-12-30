// SPDX-License-Identifier: GPL-3.0-or-later
//! Refreshing one repository over `sf-fetch` (MODREPO-01-105..-108): walk the root chain from
//! the pinned root, download and verify the index and `revoked.json`, and store the
//! generation atomically. **Ours**: the original has no mod repository.
//!
//! A refresh runs only on request (the player opens Browse/Updates, presses Refresh, or has
//! switched on "check on open"; D4, MODREPO-01-105). Mirrors are the player's URL first, then
//! the repository's own list, then the verified root's `mirrors` (MODREPO-01-106); a failing
//! host is named and the next mirror is tried. The index is fetched conditionally (ETag /
//! Last-Modified, MODREPO-01-107), verified under the latest root's `index` role
//! (MODREPO-01-92), checked against the stored serial (MODREPO-01-21, -95) and only then
//! written; a failure at any step leaves the stored generation complete and usable
//! (MODREPO-01-81).
//!
//! No internet connection is made before the caller asks; this module never runs on its own.

use crate::limits::{
    INDEX_MAX_RAW, INDEX_MAX_ZSTD, MAX_ROOT_CHAIN_STEPS, ROOT_MAX_BYTES, ROOT_SIG_MAX_BYTES,
};
use crate::minisig::SignatureSet;
use crate::root::RootDoc;
use crate::store::{self, IndexMeta, RepoLayout, StagedGeneration};
use crate::text::{self, Date};
use crate::trust::TrustStore;
use sf_fetch::{Fetch, FetchError, GetOutcome};

/// What one refresh found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefreshOutcome {
    /// The repository refreshed.
    pub repo_id: String,
    /// The latest root version after the chain walk.
    pub root_version: u64,
    /// The accepted index serial.
    pub index_serial: u64,
    /// How many mods the index lists.
    pub mods: usize,
    /// Whether the index changed (false for a 304 or an identical serial).
    pub index_changed: bool,
    /// Dropped-entry notes from the bounded parse (MODREPO-01-04).
    pub notes: Vec<String>,
    /// Warnings that do not stop the refresh (an expired index, MODREPO-01-22).
    pub warnings: Vec<String>,
}

/// A `User-Agent` for the setup's requests (MODREPO-01-107, -152): the setup's name and
/// version, nothing else.
pub fn user_agent() -> String {
    format!("OpenForce-Setup/{}", env!("CARGO_PKG_VERSION"))
}

/// Ensure the base URL ends with `/` (MODREPO-01-08, -16).
fn slash(url: &str) -> String {
    if url.ends_with('/') {
        url.to_string()
    } else {
        format!("{url}/")
    }
}

/// Whether a fetch failure is an HTTP 404 (the chain walk's stop).
fn is_not_found(error: &FetchError) -> bool {
    matches!(error, FetchError::Status { status: 404, .. })
}

/// How one file fetch ended.
enum Fetched {
    Bytes { body: Vec<u8>, etag: Option<String> },
    NotModified,
    NotFound,
}

/// Fetch `rel` from the first base that serves it, in order. Every failure is collected so
/// the error names each host tried (MODREPO-01-106).
fn fetch_from_bases(
    fetch: &dyn Fetch,
    bases: &[String],
    rel: &str,
    etag: Option<&str>,
    max: u64,
) -> Result<Fetched, String> {
    let mut failures: Vec<String> = Vec::new();
    for base in bases {
        let url = format!("{base}{rel}");
        match fetch.get(&url, etag, max) {
            Ok(GetOutcome::Downloaded(response)) => {
                return Ok(Fetched::Bytes {
                    body: response.body,
                    etag: response.etag,
                })
            }
            Ok(GetOutcome::NotModified { .. }) => return Ok(Fetched::NotModified),
            Err(error) if is_not_found(&error) => {
                failures.push(format!("{url}: not found"));
            }
            Err(error) => failures.push(error.to_string()),
        }
    }
    if !failures.is_empty() && failures.iter().all(|f| f.ends_with("not found")) {
        return Ok(Fetched::NotFound);
    }
    Err(format!("no mirror served {rel}: {}", failures.join("; ")))
}

/// Fetch a root version (document + signature) from the bases.
fn fetch_root(
    fetch: &dyn Fetch,
    bases: &[String],
    rel: &str,
) -> Result<Option<(RootDoc, SignatureSet)>, String> {
    let body = fetch_from_bases(fetch, bases, rel, None, ROOT_MAX_BYTES)?;
    let bytes = match body {
        Fetched::Bytes { body, .. } => body,
        Fetched::NotModified => return Err(format!("{rel}: a root is never answered 304")),
        Fetched::NotFound => return Ok(None),
    };
    let sig_rel = format!("{rel}.minisig");
    let sig_bytes = match fetch_from_bases(fetch, bases, &sig_rel, None, ROOT_SIG_MAX_BYTES)? {
        Fetched::Bytes { body, .. } => body,
        Fetched::NotModified | Fetched::NotFound => {
            return Err(format!("{rel}: its signature {sig_rel} is missing"))
        }
    };
    let root = RootDoc::parse(&bytes).map_err(|e| format!("{rel}: {e}"))?;
    let signatures = SignatureSet::from_bytes(&sig_bytes).map_err(|e| format!("{sig_rel}: {e}"))?;
    Ok(Some((root, signatures)))
}

/// Refresh one repository: verify the root chain, fetch and verify the index, store it,
/// and update the trust store's serials. On error nothing stored changes.
pub fn refresh(
    fetch: &dyn Fetch,
    layout: &RepoLayout,
    trust: &mut TrustStore,
    repo_id: &str,
    today: Date,
    now_unix: u64,
) -> Result<RefreshOutcome, String> {
    let repo = trust
        .repo(repo_id)
        .cloned()
        .ok_or_else(|| format!("repository {repo_id:?} is not in the trust store"))?;
    if !repo.enabled {
        return Err(format!("repository {repo_id:?} is disabled"));
    }
    let mut bases: Vec<String> = Vec::new();
    bases.push(slash(&repo.url));
    for mirror in &repo.mirrors {
        let mirror = slash(mirror);
        if !bases.contains(&mirror) {
            bases.push(mirror);
        }
    }

    let mut stage = StagedGeneration::new();
    let mut warnings: Vec<String> = Vec::new();

    // 1. The pinned root: either already stored, or fetched now and checked against the
    //    fingerprint the player added (MODREPO-01-19, -99).
    let mut latest = match store::load_pinned_root(layout, repo_id)? {
        Some(root) => {
            if root.fingerprint() != repo.root_fingerprint {
                return Err(format!(
                    "the stored root of {repo_id:?} has fingerprint {}; the player pinned {} \
                     (MODREPO-01-99)",
                    root.fingerprint(),
                    repo.root_fingerprint
                ));
            }
            root
        }
        None => {
            let (root, signatures) = fetch_root(fetch, &bases, crate::root::ROOT_NAME)?
                .ok_or_else(|| format!("no mirror served {}", crate::root::ROOT_NAME))?;
            root.verify_self(&signatures, today)
                .map_err(|e| format!("the pinned root: {e}"))?;
            if root.repo != repo_id {
                return Err(format!(
                    "the root names repository {:?}, the trust store {repo_id:?}",
                    root.repo
                ));
            }
            if root.fingerprint() != repo.root_fingerprint {
                return Err(format!(
                    "the root served has fingerprint {}; the player pinned {} (MODREPO-01-99)",
                    root.fingerprint(),
                    repo.root_fingerprint
                ));
            }
            stage.push(crate::root::ROOT_NAME, root.bytes().to_vec());
            stage.push(
                &format!("{}{}", crate::root::ROOT_NAME, crate::root::MINISIG_SUFFIX),
                signatures_text(&signatures),
            );
            root
        }
    };

    // 2. The n+1 chain (MODREPO-01-10, -18): stop at the first 404, keep the last good one.
    for _ in 0..MAX_ROOT_CHAIN_STEPS {
        let next_version = latest.version.saturating_add(1);
        let rel = format!("root/{next_version}.json");
        match fetch_root(fetch, &bases, &rel) {
            Ok(None) => break,
            Ok(Some((next, signatures))) => {
                latest
                    .verify_successor(&next, &signatures, today)
                    .map_err(|e| {
                        format!("root version {next_version}: {e}; the last verified root stays")
                    })?;
                stage.push(&rel, next.bytes().to_vec());
                stage.push(&format!("{rel}.minisig"), signatures_text(&signatures));
                latest = next;
            }
            Err(e) => {
                warnings.push(format!(
                    "the root chain stopped at version {next_version}: {e}"
                ));
                break;
            }
        }
    }

    // 3. The index (MODREPO-01-108): prefer the compressed form, else the plain one with a
    //    conditional GET from the stored ETag.
    let meta = store::load_meta(layout, repo_id)?;
    let stored_index = store::read_stored_index(layout, repo_id)?;
    let mut index_bytes: Option<Vec<u8>> = None;
    let mut index_etag: Option<String> = meta.etag.clone();
    let index_last_modified: Option<String> = meta.last_modified.clone();
    let mut index_changed = false;
    let mut compressed: Option<Vec<u8>> = None;
    let mut not_modified = false;
    // zst first: a repository publishing it wants it fetched.
    match fetch_from_bases(
        fetch,
        &bases,
        crate::index::INDEX_ZST_NAME,
        None,
        INDEX_MAX_ZSTD,
    )? {
        Fetched::Bytes { body, .. } => {
            compressed = Some(body.clone());
            index_bytes = Some(
                crate::index::decode_index_zstd(&body)
                    .map_err(|e| format!("{}: {e}", crate::index::INDEX_ZST_NAME))?,
            );
            index_changed = true;
        }
        Fetched::NotModified => not_modified = true,
        Fetched::NotFound => {
            match fetch_from_bases(
                fetch,
                &bases,
                crate::index::INDEX_NAME,
                meta.etag.as_deref(),
                INDEX_MAX_RAW,
            )? {
                Fetched::Bytes { body, etag } => {
                    index_etag = etag;
                    index_bytes = Some(body);
                    index_changed = true;
                }
                Fetched::NotModified => not_modified = true,
                Fetched::NotFound => {
                    return Err(format!(
                        "no mirror served {} or {}",
                        crate::index::INDEX_NAME,
                        crate::index::INDEX_ZST_NAME
                    ))
                }
            }
        }
    }
    if not_modified {
        let Some(ref stored) = stored_index else {
            return Err("the server answered 304 but no index is stored".to_string());
        };
        index_bytes = Some(stored.clone());
    }
    let index_bytes = index_bytes.ok_or_else(|| "the index fetch produced no bytes".to_string())?;

    // The detached signature, verified under the latest root's index role (MODREPO-01-92).
    let sig_bytes = match fetch_from_bases(
        fetch,
        &bases,
        crate::index::INDEX_SIG_NAME,
        None,
        crate::limits::ROOT_SIG_MAX_BYTES,
    )? {
        Fetched::Bytes { body, .. } => body,
        Fetched::NotModified | Fetched::NotFound => {
            return Err(format!("no mirror served {}", crate::index::INDEX_SIG_NAME))
        }
    };
    let signatures = SignatureSet::from_bytes(&sig_bytes)
        .map_err(|e| format!("{}: {e}", crate::index::INDEX_SIG_NAME))?;
    let (index_keys, index_threshold) = latest.index_role()?;
    signatures
        .verify_threshold(&index_keys, &index_bytes, index_threshold)
        .map_err(|e| format!("{}: {e}", crate::index::INDEX_NAME))?;
    let parsed = crate::index::IndexDoc::parse(&index_bytes)
        .map_err(|e| format!("{}: {e}", crate::index::INDEX_NAME))?;
    let index = parsed.value;
    if index.repo != latest.repo || index.game != latest.game {
        return Err(format!(
            "the index names {} {:?}; the root {} {:?}",
            index.repo, index.game, latest.repo, latest.game
        ));
    }
    // Serial (MODREPO-01-21, -95): never lower; equal only for identical bytes.
    if index.serial < repo.last_serial {
        return Err(format!(
            "the index serial {} is lower than the stored {} (rollback refused, \
             MODREPO-01-21)",
            index.serial, repo.last_serial
        ));
    }
    if index.serial == repo.last_serial {
        match &stored_index {
            Some(stored) if stored == &index_bytes => {
                index_changed = false;
            }
            _ => {
                return Err(format!(
                    "the index serial {} equals the stored one but its bytes differ \
                     (MODREPO-01-21)",
                    index.serial
                ))
            }
        }
    }
    if index.expired(today) {
        warnings.push(format!(
            "the index expired on {}; installs stay allowed (MODREPO-01-22)",
            index.expires.to_text()
        ));
    }

    // revoked.json, when present (MODREPO-01-34, -108).
    let mut revoked_serial = repo.revoked_serial;
    if let Fetched::Bytes { body, .. } = fetch_from_bases(
        fetch,
        &bases,
        crate::index::REVOKED_NAME,
        None,
        crate::limits::REVOKED_MAX_BYTES,
    )? {
        let revoked_sig = match fetch_from_bases(
            fetch,
            &bases,
            crate::index::REVOKED_SIG_NAME,
            None,
            crate::limits::ROOT_SIG_MAX_BYTES,
        )? {
            Fetched::Bytes { body, .. } => body,
            Fetched::NotModified | Fetched::NotFound => {
                return Err(format!(
                    "{} is present without {}",
                    crate::index::REVOKED_NAME,
                    crate::index::REVOKED_SIG_NAME
                ))
            }
        };
        let revoked_signatures = SignatureSet::from_bytes(&revoked_sig)
            .map_err(|e| format!("{}: {e}", crate::index::REVOKED_SIG_NAME))?;
        revoked_signatures
            .verify_threshold(&index_keys, &body, index_threshold)
            .map_err(|e| format!("{}: {e}", crate::index::REVOKED_NAME))?;
        let revoked = crate::index::RevokedDoc::parse(&body)
            .map_err(|e| format!("{}: {e}", crate::index::REVOKED_NAME))?
            .value;
        if revoked.repo != latest.repo || revoked.game != latest.game {
            return Err(format!(
                "revoked.json names {} {:?}; the root {} {:?}",
                revoked.repo, revoked.game, latest.repo, latest.game
            ));
        }
        if revoked.serial < repo.revoked_serial {
            return Err(format!(
                "revoked.json serial {} is lower than the stored {} (MODREPO-01-34)",
                revoked.serial, repo.revoked_serial
            ));
        }
        revoked_serial = revoked.serial;
        stage.push(crate::index::REVOKED_NAME, body);
        stage.push(crate::index::REVOKED_SIG_NAME, revoked_sig);
    } else if let Some(stored) = text::read_bounded(
        &layout.index_dir(repo_id).join(crate::index::REVOKED_NAME),
        crate::limits::REVOKED_MAX_BYTES,
    )? {
        // The mirror no longer serves it: the stored verified copy stays.
        stage.push(crate::index::REVOKED_NAME, stored);
    }

    // 4. Store the generation, only now that every check passed (MODREPO-01-81).
    stage.push(crate::index::INDEX_NAME, index_bytes);
    stage.push(crate::index::INDEX_SIG_NAME, sig_bytes);
    if let Some(compressed) = compressed {
        stage.push(crate::index::INDEX_ZST_NAME, compressed);
    }
    let meta = IndexMeta {
        etag: index_etag,
        last_modified: index_last_modified,
        fetched: Some(text::format_timestamp(now_unix)),
    };
    stage.push(crate::store::INDEX_META_NAME, meta.to_json().into_bytes());
    let root_version = latest.version;
    let mod_count = index.mods.len();
    let serial = index.serial;
    stage.commit(layout, repo_id)?;

    // 5. The trust store's serials and refresh time (MODREPO-01-95).
    if let Some(entry) = trust.repo_mut(repo_id) {
        entry.last_serial = serial;
        entry.revoked_serial = revoked_serial;
        entry.last_refresh = Some(text::format_timestamp(now_unix));
    }
    trust.save(layout.root())?;

    Ok(RefreshOutcome {
        repo_id: repo_id.to_string(),
        root_version,
        index_serial: serial,
        mods: mod_count,
        index_changed,
        notes: parsed.notes,
        warnings,
    })
}

/// The text of a signature set (the boxes joined with LF, as the file form).
fn signatures_text(signatures: &SignatureSet) -> Vec<u8> {
    signatures.as_text().into_bytes()
}
