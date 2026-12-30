// SPDX-License-Identifier: GPL-3.0-or-later
//! `mods.repo.*` on the `sfkit` front (MODREPO, `docs/spec/MOD-REPO.md`): the authoring,
//! maintenance and browser commands over `sf-modrepo` (layer 7).
//!
//! Every command is thin: it reads its parameters, calls one library function and reports
//! what happened as JSON. Writes go under the run directory ([`crate::commands::run_dir_for`])
//! except the ones that by design change the player's mount root (install, remove, refresh,
//! pin, rollback, recover, handover apply) - those take the root's own lock through
//! `sf-mod`'s transaction path.
//!
//! The network is `sf-fetch`'s: a command that contacts a repository uses the real client
//! with the default policy (https only). The `loopback` switch exists for the test harness,
//! which serves a fixture mirror on `127.0.0.1`; it only ever permits plain http to a
//! loopback host.

use crate::commands::{run_dir_for, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_fetch::Fetch;
use sf_mod::loadorder::LoadList;
use sf_mod::{ModVersion, RepoState};
use sf_modrepo::index::{IndexDoc, Release};
use sf_modrepo::install::{self, ApplyMode, InstallStep};
use sf_modrepo::store::RepoLayout;
use sf_modrepo::text::Date;
use sf_modrepo::trust::{TrustStore, TrustedRepo};
use sf_modrepo::{cache, download, handover_flow, refresh, resolve, root as root_doc};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// Parameter helpers
// ---------------------------------------------------------------------------------------------

fn bad_params(message: String) -> Error {
    Error::new(ErrorKind::Schema).context(message)
}

fn from_library(message: String) -> Error {
    Error::new(ErrorKind::Parse).context(message)
}

fn io_error(message: String) -> Error {
    Error::new(ErrorKind::Io).context(message)
}

/// A public key as the bare base64 line: accepts the bare text or a whole `.pub` box
/// (its first line that is not a comment).
fn normalize_key(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with("untrusted comment")
                && !line.starts_with("trusted comment")
        })
        .unwrap_or_else(|| raw.trim())
        .to_string()
}

fn text_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

fn required_text<'a>(params: &'a Value, key: &str) -> R<&'a str> {
    text_param(params, key)
        .ok_or_else(|| bad_params(format!("the command needs a \"{key}\" string")))
}

fn bool_param(params: &Value, key: &str) -> bool {
    params.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn whole_param(params: &Value, key: &str) -> Option<u64> {
    params.get(key).and_then(Value::as_u64)
}

fn string_list(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// A path parameter, relative to the session's working directory.
fn path_param(ctx: &Context, params: &Value, key: &str) -> Option<PathBuf> {
    text_param(params, key).map(|text| ctx.cwd.join(text))
}

fn required_path(ctx: &Context, params: &Value, key: &str) -> R<PathBuf> {
    path_param(ctx, params, key)
        .ok_or_else(|| bad_params(format!("the command needs a \"{key}\" path")))
}

/// The mount root: `mount`, else `sf_mod::mods_root(install)`, where `install` is the
/// parameter, `SPELLFORCE_INSTALL` or the session directory (MODREPO-01-75, -76).
fn mount_root(ctx: &Context, params: &Value) -> R<PathBuf> {
    if let Some(mount) = path_param(ctx, params, "mount") {
        return sf_modrepo::store::absolute_root(&mount).map_err(io_error);
    }
    let install = path_param(ctx, params, "install")
        .or_else(|| std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from))
        .unwrap_or_else(|| ctx.cwd.clone());
    sf_modrepo::store::absolute_root(&sf_mod::mods_root(&install)).map_err(io_error)
}

fn today() -> Date {
    Date::today()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn setup_version() -> ModVersion {
    ModVersion::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

fn trust_store(root: &Path) -> R<TrustStore> {
    TrustStore::load(root).map_err(from_library)
}

fn layout(root: &Path) -> RepoLayout {
    RepoLayout::new(root)
}

/// Every verified index the trust store has, with its repository id.
fn stored_indexes(root: &Path, trust: &TrustStore) -> R<Vec<(String, IndexDoc)>> {
    sf_modrepo::store::stored_indexes(&layout(root), trust).map_err(from_library)
}

/// The fetch client: the real one, or the loopback test policy when `loopback` is set.
/// Its User-Agent is `OpenForce-Setup/<version>` and nothing else (MODREPO-01-107, -152).
fn fetch_client(params: &Value) -> sf_fetch::UreqFetch {
    let base = if bool_param(params, "loopback") {
        sf_fetch::Policy::loopback_test()
    } else {
        sf_fetch::Policy::default()
    };
    sf_fetch::UreqFetch::with_policy(sf_fetch::Policy {
        user_agent: sf_modrepo::refresh::user_agent(),
        ..base
    })
}

/// Write `bytes` under the run directory and return the path.
fn write_run(ctx: &Context, params: &Value, id: &str, rel: &str, bytes: &[u8]) -> R<String> {
    let run = run_dir_for(ctx, params, id)?;
    let path = run.resolve(rel)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| io_error(format!("create {}: {e}", parent.display())))?;
    }
    std::fs::write(&path, bytes).map_err(|e| io_error(format!("write {}: {e}", path.display())))?;
    Ok(path.display().to_string())
}

// ---------------------------------------------------------------------------------------------
// Signing and verification (authors)
// ---------------------------------------------------------------------------------------------

/// `mods.repo.keygen`: a new Ed25519 key pair, the public box and the (optionally encrypted)
/// secret box written under the run directory.
pub fn cmd_keygen(ctx: &Context, params: &Value) -> R<Value> {
    use minisign::{KeyAlgorithm, KeyPair};
    let password = text_param(params, "password").map(str::to_string);
    // `generate_encrypted_keypair` asks on the terminal when the password is None; a
    // key without a password is the unencrypted generator instead.
    let pair = match password {
        Some(password) => {
            KeyPair::generate_encrypted_keypair(KeyAlgorithm::Ed25519, Some(password))
        }
        None => KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519),
    }
    .map_err(|e| from_library(format!("cannot generate a key: {e}")))?;
    let public_box = pair
        .pk
        .to_box()
        .map_err(|e| from_library(format!("cannot write the public key: {e}")))?
        .into_string();
    let secret_box = pair
        .sk
        .to_box(None)
        .map_err(|e| from_library(format!("cannot write the secret key: {e}")))?
        .into_string();
    let prefix = text_param(params, "name").unwrap_or("modrepo");
    let public_path = write_run(
        ctx,
        params,
        "mods.repo.keygen",
        &format!("{prefix}.pub"),
        public_box.as_bytes(),
    )?;
    let secret_path = write_run(
        ctx,
        params,
        "mods.repo.keygen",
        &format!("{prefix}.key"),
        secret_box.as_bytes(),
    )?;
    Ok(json!({
        "public": public_path,
        "secret": secret_path,
        "keyid": sf_modrepo::minisig::keyid(&pair.pk.to_base64())
            .map_err(from_library)?,
    }))
}

/// Read a secret key box and its key (the password decrypts it).
fn read_secret_key(path: &Path, password: Option<&str>) -> R<(minisign::SecretKey, String)> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| io_error(format!("read {}: {e}", path.display())))?;
    let key_box = minisign::SecretKeyBox::from_string(&text)
        .map_err(|e| from_library(format!("{}: {e}", path.display())))?;
    // An unencrypted box has no password to give; the encrypted reader refuses it.
    let key = match password {
        Some(password) => key_box.into_secret_key(Some(password.to_string())),
        None => key_box.into_unencrypted_secret_key(),
    }
    .map_err(|e| from_library(format!("{}: {e}", path.display())))?;
    let public = minisign::PublicKey::from_secret_key(&key)
        .map_err(|e| from_library(format!("cannot derive the public key: {e}")))?;
    let keyid = sf_modrepo::minisig::keyid(&public.to_base64()).map_err(from_library)?;
    Ok((key, keyid))
}

/// `mods.repo.sign`: sign one file and append the box to its `.minisig` (or `out`), so a
/// root can collect several holders' signatures.
pub fn cmd_sign(ctx: &Context, params: &Value) -> R<Value> {
    let file = required_path(ctx, params, "file")?;
    let key_path = required_path(ctx, params, "key")?;
    let (key, keyid) = read_secret_key(&key_path, text_param(params, "password"))?;
    let bytes =
        std::fs::read(&file).map_err(|e| io_error(format!("read {}: {e}", file.display())))?;
    let box_text = minisign::sign(
        None,
        &key,
        bytes.as_slice(),
        Some("trusted comment: openforce"),
        Some("untrusted comment: openforce"),
    )
    .map_err(|e| from_library(format!("cannot sign: {e}")))?
    .into_string();
    let out_rel = text_param(params, "out")
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "{}.minisig",
                file.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string())
            )
        });
    let run = run_dir_for(ctx, params, "mods.repo.sign")?;
    let out = run.resolve(&out_rel)?;
    let mut existing = if out.is_file() {
        std::fs::read_to_string(&out)
            .map_err(|e| io_error(format!("read {}: {e}", out.display())))?
    } else {
        String::new()
    };
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(&box_text);
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    std::fs::write(&out, existing)
        .map_err(|e| io_error(format!("write {}: {e}", out.display())))?;
    Ok(json!({ "signature": out.display().to_string(), "keyid": keyid }))
}

/// `mods.repo.verify`: verify a file's signature box(es) against a public key.
pub fn cmd_verify(ctx: &Context, params: &Value) -> R<Value> {
    let file = required_path(ctx, params, "file")?;
    let sig = required_path(ctx, params, "sig")?;
    let key_text = if let Some(key) = text_param(params, "key") {
        key.to_string()
    } else {
        let key_path = required_path(ctx, params, "public")?;
        let box_text = std::fs::read_to_string(&key_path)
            .map_err(|e| io_error(format!("read {}: {e}", key_path.display())))?;
        box_text
            .lines()
            .find(|line| !line.starts_with("untrusted comment") && !line.trim().is_empty())
            .unwrap_or_default()
            .to_string()
    };
    let key_text = normalize_key(&key_text);
    let keyid = sf_modrepo::minisig::keyid(&key_text).map_err(from_library)?;
    let key = sf_modrepo::minisig::public_key(&key_text).map_err(from_library)?;
    let data =
        std::fs::read(&file).map_err(|e| io_error(format!("read {}: {e}", file.display())))?;
    let sig_bytes =
        std::fs::read(&sig).map_err(|e| io_error(format!("read {}: {e}", sig.display())))?;
    let set = sf_modrepo::minisig::SignatureSet::from_bytes(&sig_bytes).map_err(from_library)?;
    let verified = set.verifying_keyids(&[(keyid.clone(), key)], &data);
    Ok(json!({
        "verified": !verified.is_empty(),
        "keyid": keyid,
        "blocks": set.block_count(),
    }))
}

// ---------------------------------------------------------------------------------------------
// Index authoring
// ---------------------------------------------------------------------------------------------

/// `mods.repo.index-check`: parse an index under the bounds and report it.
pub fn cmd_index_check(ctx: &Context, params: &Value) -> R<Value> {
    let path = required_path(ctx, params, "index")?;
    let bytes =
        std::fs::read(&path).map_err(|e| io_error(format!("read {}: {e}", path.display())))?;
    let parsed = IndexDoc::parse(&bytes).map_err(from_library)?;
    Ok(json!({
        "repo": parsed.value.repo,
        "game": parsed.value.game,
        "serial": parsed.value.serial,
        "expires": parsed.value.expires.to_text(),
        "mods": parsed.value.mods.len(),
        "releases": parsed.value.mods.iter().map(|m| m.releases.len()).sum::<usize>(),
        "notes": parsed.notes,
    }))
}

/// `mods.repo.index-build`: validate and normalise an index document, writing it to `out`.
pub fn cmd_index_build(ctx: &Context, params: &Value) -> R<Value> {
    let path = required_path(ctx, params, "index")?;
    let bytes =
        std::fs::read(&path).map_err(|e| io_error(format!("read {}: {e}", path.display())))?;
    let parsed = IndexDoc::parse(&bytes).map_err(from_library)?;
    let text = parsed.value.to_json();
    let out = write_run(
        ctx,
        params,
        "mods.repo.index-build",
        text_param(params, "out").unwrap_or("index.json"),
        text.as_bytes(),
    )?;
    Ok(json!({ "out": out, "mods": parsed.value.mods.len(), "notes": parsed.notes }))
}

/// `mods.repo.index-sign`: append one index-role signature to `index.json.minisig`.
pub fn cmd_index_sign(ctx: &Context, params: &Value) -> R<Value> {
    cmd_sign(ctx, params)
}

/// `mods.repo.release-json`: turn a built `.ofpak` into a signed index release entry.
pub fn cmd_release_json(ctx: &Context, params: &Value) -> R<Value> {
    let package = required_path(ctx, params, "package")?;
    let id = required_text(params, "id")?.to_string();
    let version_text = required_text(params, "version")?.to_string();
    let version = ModVersion::parse(&version_text)
        .ok_or_else(|| bad_params(format!("version {version_text:?} does not parse")))?;
    let key_path = required_path(ctx, params, "key")?;
    let (key, keyid) = read_secret_key(&key_path, text_param(params, "password"))?;
    let bytes = std::fs::read(&package)
        .map_err(|e| io_error(format!("read {}: {e}", package.display())))?;
    let opened = sf_mod::package::verify(&package).map_err(from_library)?;
    let sha256 = sf_modrepo::text::sha256_hex(&bytes);
    let mod_hash = match &opened.index.stream {
        Some(stream) => stream.clone(),
        None => sf_mod::ModFiles::open(&package)
            .and_then(|files| files.hash())
            .map(|(_, _, hash)| hash)
            .map_err(from_library)?,
    };
    let mut release = Release {
        version,
        size: bytes.len() as u64,
        sha256: sha256.clone(),
        mod_hash: mod_hash.clone(),
        parts: Vec::new(),
        urls: string_list(params, "urls"),
        signature: String::new(),
        requires_openforce: sf_modrepo::index::SetupReq::parse(
            text_param(params, "requires_openforce").unwrap_or("*"),
        )
        .ok_or_else(|| bad_params("\"requires_openforce\" is not * or >=X.Y.Z".to_string()))?,
        requires_package: sf_modrepo::index::PACKAGE_SCHEMA.to_string(),
        depends: Vec::new(),
        conflicts: Vec::new(),
        load_after: Vec::new(),
        published: Date::today(),
        yanked: None,
        changelog: None,
        compat: None,
        hot: false,
    };
    let statement = release.statement(&id);
    let signature = minisign::sign(
        None,
        &key,
        statement.as_slice(),
        Some("trusted comment: openforce release"),
        Some("untrusted comment: openforce release"),
    )
    .map_err(|e| from_library(format!("cannot sign the release statement: {e}")))?
    .into_string();
    release.signature = signature;
    let text = serde_json::to_string_pretty(&release.to_json())
        .map_err(|e| Error::new(ErrorKind::Internal).context(e.to_string()))?;
    let out = write_run(
        ctx,
        params,
        "mods.repo.release-json",
        text_param(params, "out").unwrap_or("release.json"),
        text.as_bytes(),
    )?;
    Ok(json!({ "out": out, "keyid": keyid, "sha256": sha256, "mod_hash": mod_hash }))
}

// ---------------------------------------------------------------------------------------------
// Roots
// ---------------------------------------------------------------------------------------------

/// `mods.repo.root-new`: write a root document from a JSON object (`root`) or the fields.
pub fn cmd_root_new(ctx: &Context, params: &Value) -> R<Value> {
    let raw = params
        .get("root")
        .cloned()
        .ok_or_else(|| bad_params("the command needs a \"root\" object".to_string()))?;
    let text = serde_json::to_string_pretty(&raw)
        .map_err(|e| Error::new(ErrorKind::Internal).context(e.to_string()))?;
    let parsed = root_doc::RootDoc::parse(text.as_bytes()).map_err(from_library)?;
    let out = write_run(
        ctx,
        params,
        "mods.repo.root-new",
        text_param(params, "out").unwrap_or("root.json"),
        text.as_bytes(),
    )?;
    Ok(json!({
        "out": out,
        "repo": parsed.repo,
        "version": parsed.version,
        "fingerprint": parsed.fingerprint(),
        "mirrors": parsed.mirrors,
    }))
}

/// `mods.repo.root-sign`: append one root-role signature to `root.json.minisig`.
pub fn cmd_root_sign(ctx: &Context, params: &Value) -> R<Value> {
    cmd_sign(ctx, params)
}

/// `mods.repo.root-verify`: verify a stored root chain (and, when present, the index and
/// `revoked.json`) under a repository folder, as a refresh would.
pub fn cmd_root_verify(ctx: &Context, params: &Value) -> R<Value> {
    let dir = required_path(ctx, params, "dir")?;
    let repo = required_text(params, "repo")?.to_string();
    let layout = layout(&dir);
    let pinned = sf_modrepo::store::load_pinned_root(&layout, &repo)
        .map_err(from_library)?
        .ok_or_else(|| {
            io_error(format!(
                "{} has no root.json",
                layout.index_dir(&repo).display()
            ))
        })?;
    let sig_path = layout.index_dir(&repo).join("root.json.minisig");
    let signatures = sf_modrepo::store::read_root_signatures(&sig_path)
        .map_err(from_library)?
        .ok_or_else(|| io_error(format!("{} is missing", sig_path.display())))?;
    pinned
        .verify_self(&signatures, today())
        .map_err(from_library)?;
    let latest = sf_modrepo::store::load_latest_root(&layout, &repo)
        .map_err(from_library)?
        .unwrap_or_else(|| pinned.clone());
    let mut index_report = Value::Null;
    if let Some((index, notes)) =
        sf_modrepo::store::load_index(&layout, &repo).map_err(from_library)?
    {
        let index_bytes = sf_modrepo::store::read_stored_index(&layout, &repo)
            .map_err(from_library)?
            .unwrap_or_default();
        let index_sig = std::fs::read(layout.index_dir(&repo).join("index.json.minisig"))
            .map_err(|e| io_error(format!("read index.json.minisig: {e}")))?;
        let set =
            sf_modrepo::minisig::SignatureSet::from_bytes(&index_sig).map_err(from_library)?;
        let (keys, threshold) = latest.index_role().map_err(from_library)?;
        set.verify_threshold(&keys, &index_bytes, threshold)
            .map_err(from_library)?;
        index_report = json!({
            "serial": index.serial,
            "mods": index.mods.len(),
            "expired": index.expired(today()),
            "notes": notes,
        });
    }
    Ok(json!({
        "repo": repo,
        "pinned_version": pinned.version,
        "latest_version": latest.version,
        "fingerprint": pinned.fingerprint(),
        "index": index_report,
    }))
}

// ---------------------------------------------------------------------------------------------
// Trust store and refresh
// ---------------------------------------------------------------------------------------------

/// `mods.repo.add`: add a repository by URL, pinning the root it serves.
pub fn cmd_repo_add(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let url = required_text(params, "url")?.to_string();
    if !sf_modrepo::text::is_repo_url(&url) {
        return Err(bad_params(format!("{url:?} is not an https URL")));
    }
    let base = if url.ends_with('/') {
        url.clone()
    } else {
        format!("{url}/")
    };
    let fetch = fetch_client(params);
    let response = fetch
        .get(
            &format!("{base}root.json"),
            None,
            sf_modrepo::limits::ROOT_MAX_BYTES,
        )
        .map_err(|e| from_library(format!("{base}root.json: {e}")))?;
    let sf_fetch::GetOutcome::Downloaded(body) = response else {
        return Err(io_error(format!(
            "{base}root.json: the server answered 304"
        )));
    };
    let root = root_doc::RootDoc::parse(&body.body).map_err(from_library)?;
    let sig = fetch
        .get(
            &format!("{base}root.json.minisig"),
            None,
            sf_modrepo::limits::ROOT_SIG_MAX_BYTES,
        )
        .map_err(|e| from_library(format!("{base}root.json.minisig: {e}")))?;
    let sf_fetch::GetOutcome::Downloaded(sig) = sig else {
        return Err(io_error(format!(
            "{base}root.json.minisig: the server answered 304"
        )));
    };
    let signatures =
        sf_modrepo::minisig::SignatureSet::from_bytes(&sig.body).map_err(from_library)?;
    root.verify_self(&signatures, today())
        .map_err(from_library)?;
    let mut trust = trust_store(&root_dir)?;
    let expected = text_param(params, "fingerprint")
        .unwrap_or(&root.fingerprint())
        .to_string();
    if expected != root.fingerprint() {
        return Err(from_library(format!(
            "the root served has fingerprint {}; the caller pinned {expected} (MODREPO-01-99)",
            root.fingerprint()
        )));
    }
    trust
        .add_repo(TrustedRepo {
            id: root.repo.clone(),
            name: Some(root.name.clone()),
            url: base,
            mirrors: Vec::new(),
            root_fingerprint: root.fingerprint(),
            enabled: true,
            last_serial: 0,
            revoked_serial: 0,
            last_refresh: None,
            author_pins: Vec::new(),
        })
        .map_err(from_library)?;
    trust.save(&root_dir).map_err(from_library)?;
    Ok(json!({
        "repo": root.repo,
        "name": root.name,
        "fingerprint": root.fingerprint(),
        "version": root.version,
    }))
}

/// `mods.repo.remove`: remove a repository from the trust store.
pub fn cmd_repo_remove(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let id = required_text(params, "repo")?.to_string();
    let mut trust = trust_store(&root_dir)?;
    let removed = trust.remove_repo(&id);
    trust.save(&root_dir).map_err(from_library)?;
    Ok(json!({ "removed": removed, "repo": id }))
}

/// `mods.repo.list`: every repository with its status.
pub fn cmd_repo_list(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let trust = trust_store(&root_dir)?;
    let repo_layout = layout(&root_dir);
    let rows: Vec<Value> = trust
        .repositories
        .iter()
        .map(|repo| {
            let stored = sf_modrepo::store::load_index(&repo_layout, &repo.id)
                .ok()
                .flatten()
                .map(|(index, _)| index);
            json!({
                "id": repo.id,
                "name": repo.name,
                "url": repo.url,
                "enabled": repo.enabled,
                "root_fingerprint": repo.root_fingerprint,
                "last_serial": repo.last_serial,
                "last_refresh": repo.last_refresh,
                "cached_mods": stored.map(|index| index.mods.len()),
            })
        })
        .collect();
    Ok(json!({
        "online_browsing": trust.online_browsing,
        "check_on_open": trust.check_on_open,
        "repositories": rows,
    }))
}

/// `mods.repo.refresh`: refresh one repository (or every enabled one).
pub fn cmd_refresh(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let mut trust = trust_store(&root_dir)?;
    let layout = layout(&root_dir);
    let fetch = fetch_client(params);
    let ids: Vec<String> = match text_param(params, "repo") {
        Some(id) => vec![id.to_string()],
        None => trust
            .repositories
            .iter()
            .filter(|repo| repo.enabled)
            .map(|repo| repo.id.clone())
            .collect(),
    };
    if ids.is_empty() {
        return Err(io_error(
            "the trust store lists no enabled repository".to_string(),
        ));
    }
    let mut outcomes = Vec::new();
    let mut failures = Vec::new();
    for id in ids {
        match refresh::refresh(&fetch, &layout, &mut trust, &id, today(), now_secs()) {
            Ok(outcome) => outcomes.push(json!({
                "repo": outcome.repo_id,
                "root_version": outcome.root_version,
                "serial": outcome.index_serial,
                "mods": outcome.mods,
                "changed": outcome.index_changed,
                "notes": outcome.notes,
                "warnings": outcome.warnings,
            })),
            // One repository failing never changes another (MODREPO-01-95).
            Err(e) => failures.push(json!({ "repo": id, "error": e })),
        }
    }
    Ok(json!({ "refreshed": outcomes, "failed": failures }))
}

// ---------------------------------------------------------------------------------------------
// Browse, install, update, remove, rollback, pin, recover
// ---------------------------------------------------------------------------------------------

/// `mods.repo.search`: query the stored indexes (no network).
pub fn cmd_search(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let trust = trust_store(&root_dir)?;
    let indexes = stored_indexes(&root_dir, &trust)?;
    let query = text_param(params, "query")
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = text_param(params, "kind");
    let tag = text_param(params, "tag");
    let installed = RepoState::load(&root_dir).map_err(from_library)?;
    let mut rows = Vec::new();
    for (repo_id, index) in &indexes {
        for entry in &index.mods {
            if !query.is_empty()
                && !entry.id.to_ascii_lowercase().contains(&query)
                && !entry.name.to_ascii_lowercase().contains(&query)
                && !entry.summary.to_ascii_lowercase().contains(&query)
            {
                continue;
            }
            if let Some(kind) = kind {
                if entry.kind.as_str() != kind {
                    continue;
                }
            }
            if let Some(tag) = tag {
                if !entry.tags.iter().any(|t| t == tag) {
                    continue;
                }
            }
            let latest = entry.latest();
            rows.push(json!({
                "id": entry.id,
                "name": entry.name,
                "summary": entry.summary,
                "kind": entry.kind.as_str(),
                "tags": entry.tags,
                "repo": repo_id,
                "latest": latest.map(|r| r.version.to_string()),
                "size": latest.map(|r| r.size),
                "installed": installed.get(&entry.id).map(|row| row.version.to_string()),
            }));
        }
    }
    rows.sort_by_key(|row| {
        row.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
    });
    let total = rows.len();
    if let Some(limit) = whole_param(params, "limit") {
        rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    Ok(json!({ "total": total, "mods": rows }))
}

/// The release index entry of `id` in the stored indexes.
fn find_entry(
    indexes: &[(String, IndexDoc)],
    id: &str,
) -> Option<(String, sf_modrepo::index::ModEntry)> {
    for (repo_id, index) in indexes {
        if let Some(entry) = index.mod_by_id(id) {
            return Some((repo_id.clone(), entry.clone()));
        }
    }
    None
}

/// Verify one release's author signature against the pin (or a caller-provided key) and
/// return the key to pin once the player confirms (MODREPO-01-27, -96).
fn author_key(
    trust: &TrustStore,
    entry: &sf_modrepo::index::ModEntry,
    release: &Release,
    given: Option<&str>,
    accept: bool,
) -> R<String> {
    let statement = release.statement(&entry.id);
    if let Some(pin) = trust.pin(&entry.id) {
        let key = sf_modrepo::minisig::public_key(&pin.key).map_err(from_library)?;
        let verified = sf_modrepo::minisig::verify_release_signature(
            &release.signature,
            &[(pin.keyid.clone(), key)],
            &statement,
        )
        .map_err(|e| {
            from_library(format!(
                "\"{}\": {e}; the update is refused, the pinned key is {} (MODREPO-01-96)",
                entry.id, pin.keyid
            ))
        })?;
        return Ok(verified);
    }
    let Some(given) = given else {
        return Err(from_library(format!(
            "the author key of \"{}\" is not trusted yet: pass the author's public key (author_key) and accept_key to pin it",
            entry.id
        )));
    };
    if !accept {
        return Err(from_library(format!(
            "the author key of \"{}\" would be pinned: pass accept_key after checking its fingerprint",
            entry.id
        )));
    }
    let given = normalize_key(given);
    let keyid = sf_modrepo::minisig::keyid(&given).map_err(from_library)?;
    if !entry.author_keys.contains(&keyid) {
        return Err(from_library(format!(
            "key {keyid} is not among \"{}\"'s author keys (MODREPO-01-27)",
            entry.id
        )));
    }
    let key = sf_modrepo::minisig::public_key(&given).map_err(from_library)?;
    sf_modrepo::minisig::verify_release_signature(
        &release.signature,
        &[(keyid.clone(), key)],
        &statement,
    )
    .map_err(|e| from_library(format!("\"{}\": {e}", entry.id)))?;
    Ok(keyid)
}

struct InstallOutcome {
    report: Value,
}

/// The shared install path: resolve, verify, download, classify, prepare and apply (or
/// prepare only), then pin confirmed author keys.
fn run_plan(ctx: &Context, params: &Value, request: resolve::ResolveRequest) -> R<InstallOutcome> {
    let root_dir = mount_root(ctx, params)?;
    let mut trust = trust_store(&root_dir)?;
    let indexes = stored_indexes(&root_dir, &trust)?;
    if indexes.is_empty() {
        return Err(io_error(
            "no verified index is stored: run mods.repo.refresh first".to_string(),
        ));
    }
    let layout = layout(&root_dir);
    let state = RepoState::load(&root_dir).map_err(from_library)?;
    let current = LoadList::load(&root_dir)
        .map_err(from_library)?
        .unwrap_or_default();
    let docs: Vec<IndexDoc> = indexes.iter().map(|(_, index)| index.clone()).collect();
    let resolver = resolve::Resolver {
        indexes: &docs,
        setup_version: setup_version(),
        installed: &state,
        current: &current,
        // The packages are not on disk yet: the transaction checks the list before writing
        // it (MODREPO-01-119), so resolution does not.
        mount_root: None,
    };
    let outcome = resolver
        .resolve(&request)
        .map_err(|dead| from_library(dead.report()))?;

    if outcome.ops.is_empty() {
        return Ok(InstallOutcome {
            report: json!({
                "mount": root_dir.display().to_string(),
                "mode": "unchanged",
                "ops": [],
                "mods": [],
                "warnings": outcome.warnings,
            }),
        });
    }

    // Author signatures and pins (MODREPO-01-27, -96).
    let given = text_param(params, "author_key");
    let accept = bool_param(params, "accept_key");
    let mut pin_now: Vec<(String, String, String)> = Vec::new();
    for picked in &outcome.selected {
        let (_, entry) = find_entry(&indexes, &picked.id)
            .ok_or_else(|| io_error(format!("{:?} vanished from the indexes", picked.id)))?;
        let keyid = author_key(&trust, &entry, &picked.release, given, accept)?;
        if trust.pin(&picked.id).is_none() {
            let key_text = given
                .map(str::to_string)
                .ok_or_else(|| from_library("no key text to pin".to_string()))?;
            pin_now.push((picked.id.clone(), key_text, keyid));
        }
    }

    // A revoked author key blocks the install (MODREPO-01-97).
    for picked in &outcome.selected {
        if let Some(pin) = trust.pin(&picked.id) {
            let mut revoked = false;
            for repo in &trust.repositories {
                let Some((index, _)) =
                    sf_modrepo::store::load_index(&layout, &repo.id).map_err(from_library)?
                else {
                    continue;
                };
                let revoked_doc =
                    sf_modrepo::store::load_revoked(&layout, &repo.id).map_err(from_library)?;
                let effective =
                    sf_modrepo::index::EffectiveRevocations::of(&index, revoked_doc.as_ref());
                if effective.is_revoked(&pin.keyid) {
                    revoked = true;
                }
            }
            if revoked {
                return Err(from_library(format!(
                    "the author key {} of {:?} is revoked: no install or update (MODREPO-01-97)",
                    pin.keyid, picked.id
                )));
            }
        }
    }

    // Download and verify (MODREPO-01-91).
    let fetch = fetch_client(params);
    let mut steps: Vec<InstallStep> = Vec::new();
    for picked in &outcome.selected {
        let downloaded = download::download_release(
            &fetch,
            &picked.release,
            &layout.cache_dir(),
            &sf_fetch::CancelToken::new(),
            &mut |_| {},
        )
        .map_err(from_library)?;
        let verified = install::verify_release(&downloaded.path, &picked.id, &picked.release)
            .map_err(from_library)?;
        let hot = if bool_param(params, "game_running") {
            let candidate = sf_mod::HotCandidate {
                id: picked.id.clone(),
                kind: verified.kind,
                files: verified.files.clone(),
                depends: picked
                    .release
                    .depends
                    .iter()
                    .map(|range| range.id.clone())
                    .collect(),
            };
            let context = sf_mod::HotContext {
                mounted_ids: current
                    .entries
                    .iter()
                    .filter(|entry| entry.enabled)
                    .map(|entry| entry.id.clone())
                    .collect(),
                existing_paths: Vec::new(),
                lan_active: bool_param(params, "lan"),
            };
            sf_mod::classify(&outcome.ops, &[candidate], &context).is_hot()
        } else {
            false
        };
        steps.push(InstallStep {
            id: picked.id.clone(),
            release: picked.release.clone(),
            // A repository identity the state can hold: the loopback test mirror's plain
            // http URL is not one (sf-mod's RepoRef is https-only, MODREPO-01-49), so the
            // row records the mod's origin without it.
            repo: trust
                .repo(&picked.repo_id)
                .map(TrustedRepo::repo_ref)
                .filter(|repo_ref| repo_ref.validate().is_ok()),
            author_key: trust
                .pin(&picked.id)
                .map(|pin| pin.keyid.clone())
                .or_else(|| {
                    pin_now
                        .iter()
                        .find(|(id, _, _)| *id == picked.id)
                        .map(|(_, _, kid)| kid.clone())
                }),
            hot,
        });
    }
    let (plan, pending) = install::prepare(
        &outcome.ops,
        &steps,
        outcome.new_list.clone(),
        &state,
        now_secs(),
    )
    .map_err(from_library)?;
    let game_running = bool_param(params, "game_running");
    let any_hot = steps.iter().any(|step| step.hot);
    let mode = install::decide_apply_mode(game_running, any_hot);
    let recovery = match mode {
        ApplyMode::Now => install::apply(&root_dir, plan).map_err(from_library)?,
        ApplyMode::Prepared => {
            install::write_pending(&root_dir, &pending).map_err(from_library)?;
            sf_mod::RecoveryReport::default()
        }
    };
    // Pin only after the apply: a failed transaction pins nothing.
    for (id, key, keyid) in pin_now {
        let repo_id = outcome
            .selected
            .iter()
            .find(|picked| picked.id == id)
            .map(|picked| picked.repo_id.clone())
            .unwrap_or_default();
        if let Some(repo) = trust.repo_mut(&repo_id) {
            if repo.pin(&id).is_none() {
                repo.pin_author(&id, &key, &keyid, today());
            }
        }
    }
    trust.save(&root_dir).map_err(from_library)?;
    let report = json!({
        "mount": root_dir.display().to_string(),
        "mode": match mode { ApplyMode::Now => "applied", ApplyMode::Prepared => "prepared" },
        "ops": outcome.ops.iter().map(|op| json!({
            "id": op.id, "op": op.op.as_str(), "from": op.from_sha256, "to": op.to_sha256,
        })).collect::<Vec<_>>(),
        "mods": outcome.selected.iter().map(|picked| json!({
            "id": picked.id, "version": picked.release.version.to_string(),
            "repo": picked.repo_id, "size": picked.release.size,
        })).collect::<Vec<_>>(),
        "warnings": outcome.warnings,
        "recovered": recovery.found,
        "pending": matches!(mode, ApplyMode::Prepared),
    });
    Ok(InstallOutcome { report })
}

/// `mods.repo.install`: install or update the named mods.
pub fn cmd_install(ctx: &Context, params: &Value) -> R<Value> {
    let ids = string_list(params, "ids");
    if ids.is_empty() {
        return Err(bad_params(
            "the command needs a non-empty \"ids\" list".to_string(),
        ));
    }
    run_plan(
        ctx,
        params,
        resolve::ResolveRequest {
            install: ids,
            ..resolve::ResolveRequest::default()
        },
    )
    .map(|outcome| outcome.report)
}

/// `mods.repo.update`: update every installed mod that has a release in the indexes.
pub fn cmd_update(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let trust = trust_store(&root_dir)?;
    let indexes = stored_indexes(&root_dir, &trust)?;
    let state = RepoState::load(&root_dir).map_err(from_library)?;
    let update: Vec<String> = state
        .mods
        .iter()
        .filter(|row| !row.pinned)
        .filter(|row| {
            indexes
                .iter()
                .any(|(_, index)| index.mod_by_id(&row.id).is_some())
        })
        .map(|row| row.id.clone())
        .collect();
    if update.is_empty() {
        return Ok(json!({ "status": "nothing to update" }));
    }
    run_plan(
        ctx,
        params,
        resolve::ResolveRequest {
            update,
            ..resolve::ResolveRequest::default()
        },
    )
    .map(|outcome| outcome.report)
}

/// `mods.repo.remove`: remove the named mods (their package goes to its rollback slot).
pub fn cmd_remove(ctx: &Context, params: &Value) -> R<Value> {
    let ids = string_list(params, "ids");
    if ids.is_empty() {
        return Err(bad_params(
            "the command needs a non-empty \"ids\" list".to_string(),
        ));
    }
    run_plan(
        ctx,
        params,
        resolve::ResolveRequest {
            remove: ids,
            ..resolve::ResolveRequest::default()
        },
    )
    .map(|outcome| outcome.report)
}

/// `mods.repo.rollback`: restore one mod's previous version.
pub fn cmd_rollback(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let id = required_text(params, "id")?.to_string();
    let message = install::rollback(&root_dir, &id).map_err(from_library)?;
    Ok(json!({ "message": message, "id": id }))
}

/// `mods.repo.pin`: pin or unpin one mod (no update offers while pinned).
pub fn cmd_pin(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let id = required_text(params, "id")?.to_string();
    let pinned = params
        .get("pinned")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    install::set_pinned(&root_dir, &id, pinned).map_err(from_library)?;
    Ok(json!({ "id": id, "pinned": pinned }))
}

/// `mods.repo.recover`: undo an interrupted transaction.
pub fn cmd_recover(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let report = sf_mod::txn::recover(&root_dir).map_err(from_library)?;
    Ok(json!({
        "found": report.found,
        "committed_only": report.committed_only,
        "undone_steps": report.undone_steps,
        "notes": report.notes,
    }))
}

// ---------------------------------------------------------------------------------------------
// Handover
// ---------------------------------------------------------------------------------------------

struct HandoverParts {
    path: PathBuf,
    handover: sf_mod::Handover,
    indexes: Vec<(String, IndexDoc)>,
    list: LoadList,
    state: RepoState,
}

fn handover_parts(ctx: &Context, params: &Value) -> R<HandoverParts> {
    let root_dir = mount_root(ctx, params)?;
    let layout = layout(&root_dir);
    let path = path_param(ctx, params, "handover").unwrap_or_else(|| layout.handover_path());
    let handover = sf_mod::Handover::load_from(&path)
        .map_err(|e| from_library(format!("the mod list from the game could not be read: {e}")))?;
    let trust = trust_store(&root_dir)?;
    let indexes = stored_indexes(&root_dir, &trust)?;
    let list = LoadList::load(&root_dir)
        .map_err(from_library)?
        .unwrap_or_default();
    let state = RepoState::load(&root_dir).map_err(from_library)?;
    Ok(HandoverParts {
        path,
        handover,
        indexes,
        list,
        state,
    })
}

fn handover_report(parts: &HandoverParts) -> Value {
    let docs: Vec<IndexDoc> = parts
        .indexes
        .iter()
        .map(|(_, index)| index.clone())
        .collect();
    let local = handover_flow::local_mods(&parts.list, &parts.state);
    let diff = handover_flow::diff(&parts.handover, &local, &docs);
    let local_hash = resolve::local_set_hash(&parts.list, &parts.state);
    let stale = handover_flow::stale_checks(
        &parts.handover,
        now_secs(),
        &setup_version().to_string(),
        &local_hash,
    );
    let plan = resolve::plan_handover(&parts.handover, &docs, &parts.list, &parts.state);
    json!({
        "host": { "name": parts.handover.host.name, "address": parts.handover.host.address },
        "target_set_hash": parts.handover.target.set_hash,
        "diff": {
            "missing": diff.missing,
            "other_version": diff.other_version.iter().map(|d| json!({
                "id": d.id, "host": d.host_version.to_string(),
                "local": d.local_version.map(|v| v.to_string()),
            })).collect::<Vec<_>>(),
            "extra": diff.extra,
            "order_differs": diff.order_differs,
            "not_available": diff.not_available,
        },
        "stale": { "notes": stale.notes, "ask": stale.ask_use_anyway, "already_equal": stale.already_equal },
        "plan": {
            "resolved": plan.selected.iter().map(|p| json!({
                "id": p.id, "version": p.release.version.to_string(), "repo": p.repo_id,
            })).collect::<Vec<_>>(),
            "unresolved": plan.unresolved.iter().map(|u| json!({
                "id": u.id, "version": u.version.to_string(), "mod_hash": u.mod_hash,
                "repo": u.repo.as_ref().map(|r| json!({
                    "id": r.id, "url": r.url, "fingerprint": r.root_fingerprint,
                })),
            })).collect::<Vec<_>>(),
            "repo_offers": plan.repo_offers.iter().map(|r| json!({
                "id": r.id, "url": r.url, "fingerprint": r.root_fingerprint,
            })).collect::<Vec<_>>(),
            "ops": plan.ops.iter().map(|op| json!({
                "id": op.id, "op": op.op.as_str(), "from": op.from_sha256, "to": op.to_sha256,
            })).collect::<Vec<_>>(),
        },
        "return": { "action": parts.handover.ret.action, "address": parts.handover.ret.address },
    })
}

/// `mods.repo.handover-show`: read a handover file and report the diff, the stale checks
/// and the exact plan (nothing changes).
pub fn cmd_handover_show(ctx: &Context, params: &Value) -> R<Value> {
    let parts = handover_parts(ctx, params)?;
    Ok(handover_report(&parts))
}

/// `mods.repo.handover-apply`: save the restore point, apply the exact plan, delete the
/// handover and report the relaunch command (MODREPO-01-147, -148).
pub fn cmd_handover_apply(ctx: &Context, params: &Value) -> R<Value> {
    let parts = handover_parts(ctx, params)?;
    let report = handover_report(&parts);
    let root_dir = mount_root(ctx, params)?;
    let docs: Vec<IndexDoc> = parts
        .indexes
        .iter()
        .map(|(_, index)| index.clone())
        .collect();
    let plan = resolve::plan_handover(&parts.handover, &docs, &parts.list, &parts.state);
    let fix_what_can = bool_param(params, "fix_what_can");
    if !plan.unresolved.is_empty() && !fix_what_can {
        let ids: Vec<&str> = plan.unresolved.iter().map(|u| u.id.as_str()).collect();
        return Err(from_library(format!(
            "the host has mods no verified repository has: {}; add the offered repositories or pass fix_what_can (the join will still be refused)",
            ids.join(", ")
        )));
    }
    let layout = layout(&root_dir);
    let restore = handover_flow::RestorePoint::capture(&layout, &parts.handover, now_secs())
        .map_err(from_library)?;
    restore.save(&layout).map_err(from_library)?;
    if !plan.ops.is_empty() {
        let fetch = fetch_client(params);
        let mut steps: Vec<InstallStep> = Vec::new();
        for picked in &plan.selected {
            let downloaded = download::download_release(
                &fetch,
                &picked.release,
                &layout.cache_dir(),
                &sf_fetch::CancelToken::new(),
                &mut |_| {},
            )
            .map_err(from_library)?;
            install::verify_release(&downloaded.path, &picked.id, &picked.release)
                .map_err(from_library)?;
            steps.push(InstallStep {
                id: picked.id.clone(),
                release: picked.release.clone(),
                repo: None,
                author_key: None,
                hot: false,
            });
        }
        let (apply_plan, _pending) = install::prepare(
            &plan.ops,
            &steps,
            plan.new_list.clone(),
            &parts.state,
            now_secs(),
        )
        .map_err(from_library)?;
        install::apply(&root_dir, apply_plan).map_err(from_library)?;
    } else {
        // Only the order or the enabled flags change: one locked, checked list write
        // (MODREPO-01-119). Recovery takes the lock itself, so it runs first.
        let _ = sf_mod::txn::recover(&root_dir).map_err(from_library)?;
        let _guard =
            sf_mod::LockGuard::acquire(&root_dir).map_err(|e| from_library(e.to_string()))?;
        install::check_list(&plan.new_list, &root_dir).map_err(from_library)?;
        plan.new_list
            .write_atomic(&root_dir)
            .map_err(from_library)?;
    }
    std::fs::remove_file(&parts.path)
        .map_err(|e| io_error(format!("cannot delete {}: {e}", parts.path.display())))?;
    Ok(json!({
        "applied": true,
        "report": report,
        "restore_point": layout.profile_path().display().to_string(),
        "relaunch": format!("openforce --join-lan {}", parts.handover.ret.address),
    }))
}

// ---------------------------------------------------------------------------------------------
// Cache, bundles and the copyright guard
// ---------------------------------------------------------------------------------------------

/// `mods.repo.gc`: collect the cache under its budget (referenced blobs stay).
pub fn cmd_gc(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let layout = layout(&root_dir);
    let state = RepoState::load(&root_dir).map_err(from_library)?;
    let referenced: std::collections::BTreeSet<String> =
        state.mods.iter().map(|row| row.sha256.clone()).collect();
    let budget = whole_param(params, "budget").unwrap_or_else(cache::default_budget);
    let report =
        cache::gc(&layout.cache_dir(), budget, &referenced, now_secs()).map_err(from_library)?;
    Ok(json!({
        "removed": report.removed,
        "kept": report.kept,
        "bytes_after": report.bytes_after,
        "budget": budget,
    }))
}

/// `mods.repo.bundle-export`: copy the named mods' cached packages and their index entries
/// into a folder (for a LAN party without internet).
pub fn cmd_bundle_export(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let trust = trust_store(&root_dir)?;
    let indexes: Vec<IndexDoc> = stored_indexes(&root_dir, &trust)?
        .into_iter()
        .map(|(_, index)| index)
        .collect();
    let mut ids = string_list(params, "ids");
    if ids.is_empty() {
        ids = RepoState::load(&root_dir)
            .map_err(from_library)?
            .mods
            .iter()
            .map(|row| row.id.clone())
            .collect();
    }
    let out_dir = path_param(ctx, params, "out")
        .ok_or_else(|| bad_params("the command needs an \"out\" folder".to_string()))?;
    let bundle = cache::export_bundle(&out_dir, &layout(&root_dir).cache_dir(), &indexes, &ids)
        .map_err(from_library)?;
    Ok(json!({
        "out": out_dir.display().to_string(),
        "blobs": bundle.blobs.len(),
        "indexes": bundle.indexes.len(),
    }))
}

/// `mods.repo.bundle-import`: re-verify a bundle's packages into the cache.
pub fn cmd_bundle_import(ctx: &Context, params: &Value) -> R<Value> {
    let root_dir = mount_root(ctx, params)?;
    let in_dir = path_param(ctx, params, "in")
        .ok_or_else(|| bad_params("the command needs an \"in\" folder".to_string()))?;
    let imported =
        cache::import_bundle(&in_dir, &layout(&root_dir).cache_dir()).map_err(from_library)?;
    Ok(json!({
        "blobs": imported.blobs.len(),
        "indexes": imported.indexes.len(),
        "notes": imported.notes,
    }))
}

/// `mods.repo.originals-hashlist`: the SHA-256 list of a folder of original game files,
/// for the index CI's originals check (hashes only, never the files).
pub fn cmd_originals_hashlist(ctx: &Context, params: &Value) -> R<Value> {
    let dir = required_path(ctx, params, "dir")?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(next) = stack.pop() {
        let entries = std::fs::read_dir(&next)
            .map_err(|e| io_error(format!("read {}: {e}", next.display())))?;
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(kind) if kind.is_file() => files.push(path),
                _ => {}
            }
        }
    }
    files.sort();
    let base = &dir;
    let mut lines: Vec<String> = Vec::with_capacity(files.len());
    for file in &files {
        let hash = sf_modrepo::text::sha256_file(file).map_err(from_library)?;
        let rel = file
            .strip_prefix(base)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        lines.push(format!("{hash}  {rel}"));
    }
    let text = format!("{}\n", lines.join("\n"));
    let out = write_run(
        ctx,
        params,
        "mods.repo.originals-hashlist",
        text_param(params, "out").unwrap_or("originals.sha256"),
        text.as_bytes(),
    )?;
    Ok(json!({ "out": out, "files": files.len() }))
}
