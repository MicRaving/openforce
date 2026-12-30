// SPDX-License-Identifier: GPL-3.0-or-later
//! Publishing a release to the mod repository (MODREPO, plan section 10; lane L6). **Ours**: the
//! original game has no mod repository.
//!
//! The editor uploads nothing and makes no network call (D13): the author hosts the exported
//! `.ofpak` (a GitHub release asset, for example), and this module produces the local files a
//! submission needs:
//!
//! * **The author key** - a password-protected Ed25519 minisign key pair stored under the editor's
//!   user config folder (`OpenForce\publisher\author.key` and `author.pub`; never the repository).
//!   The author backs the two files up; without the secret key no update of the mod id can be
//!   signed (MODREPO-01-96 pins the key on the first install).
//! * **The signatures** - `<package>.minisig`, the detached minisign signature over the exact bytes
//!   of the exported package (verified with `sfkit mods.repo verify`), and the release signature
//!   inside the release record: the author's minisign box over the six-line release statement of
//!   MODREPO-01-26 (verified by the setup and the index CI).
//! * **The release record** - `<id>-<version>.release.json`: the mod's index entry (MODREPO-01-24,
//!   -25) carrying its metadata, the author key id in `author_keys`, and this one release. The
//!   licence (an SPDX expression, MODREPO-01-37) is required. `tools/modindex/convert_issue.py`
//!   merges the record into the repository's `mods/<id>.json`, and `build_index.py` wraps the
//!   entries into a signed `index.json` that `sfkit mods.repo index-check` accepts.
//! * **The copyright guard** (plan section 10.1, D8): the originals check refuses files that are
//!   byte-identical to an original game file, converted outputs of originals, whole-database
//!   `.cff` files, and edited derivatives of originals (a mod file with an original's path or the
//!   converted path of one), until the owner settles D8. The hash list is hashes only (generated
//!   with `sfkit mods.repo originals-hashlist` from a clean install); the setup and editor ship no
//!   list, the author's or the index CI's stays on disk.
//!
//! Nothing here depends on another module of the editor: the integration test
//! `apps/editor/tests/publish.rs` includes this file as a module and runs the whole flow
//! headlessly against `sfkit` and the local test server.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------------------------
// Constants of the repository formats (docs/spec/MOD-REPO.md)
// ---------------------------------------------------------------------------------------------

/// The closed mod-kind list (`ModKind::as_str`, MODREPO-01-07).
pub const KIND_WORDS: [&str; 5] = ["mod", "overlay", "pack", "campaign", "overhaul"];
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
/// The package schema every repository release must carry (MODREPO-01-30).
pub const PACKAGE_SCHEMA: &str = "openforce.package.v2";
/// The release statement's first line (MODREPO-01-26).
pub const RELEASE_STATEMENT_FORMAT: &str = "openforce.release.v1";
/// The largest single part of a release: 2 GiB (MODREPO-01-28).
pub const MAX_PART_SIZE: u64 = 2_147_483_648;
/// The largest release: 64 parts (MODREPO-01-65).
pub const MAX_RELEASE_SIZE: u64 = 64 * MAX_PART_SIZE;
/// Name limit, bytes (MODREPO-01-55).
pub const MAX_NAME_BYTES: usize = 80;
/// Summary limit, bytes (MODREPO-01-56).
pub const MAX_SUMMARY_BYTES: usize = 160;
/// Description limit, bytes (MODREPO-01-57).
pub const MAX_DESCRIPTION_BYTES: usize = 8192;
/// Changelog limit, bytes (MODREPO-01-58).
pub const MAX_CHANGELOG_BYTES: usize = 2048;
/// Author name limit, bytes (MODREPO-01-59).
pub const MAX_AUTHOR_BYTES: usize = 80;
/// Licence limit, bytes (MODREPO-01-37).
pub const MAX_LICENCE_BYTES: usize = 64;
/// URL limit, bytes (MODREPO-01-48).
pub const MAX_URL_BYTES: usize = 2048;
/// URLs per release (MODREPO-01-47).
pub const MAX_URLS: usize = 16;
/// The public issue form of the index repository (plan section 10; a placeholder org until the
/// owner creates the repository - the owner step of L6).
pub const DEFAULT_SUBMISSION_URL: &str =
    "https://github.com/openforce-community/index/issues/new?template=mod-submission.yml";
/// The public release-page base of the default repository (the index site).
pub const DEFAULT_RELEASE_PAGE_BASE: &str = "https://openforce-community.github.io/index/";

// ---------------------------------------------------------------------------------------------
// Where the editor keeps the author's files
// ---------------------------------------------------------------------------------------------

/// The publisher folder inside the editor's user config folder.
pub const PUBLISHER_DIR: &str = "publisher";
/// The author's password-protected secret key (never leave the machine).
pub const AUTHOR_SECRET_FILE: &str = "author.key";
/// The author's public key box (share it with the submission).
pub const AUTHOR_PUBLIC_FILE: &str = "author.pub";
/// The originals hash list beside the editor settings (hashes only, never committed or shipped).
pub const ORIGINALS_FILE: &str = "originals.sha256";
/// The converted-outputs hash list beside the editor settings, when the maintainer keeps one.
pub const CONVERTED_FILE: &str = "converted.sha256";
/// `OPENFORCE_ORIGINALS_HASHES` names another originals hash list (tests, scripted use).
pub const ORIGINALS_ENV: &str = "OPENFORCE_ORIGINALS_HASHES";
/// `OPENFORCE_CONVERTED_HASHES` names another converted-outputs hash list.
pub const CONVERTED_ENV: &str = "OPENFORCE_CONVERTED_HASHES";
/// `OPENFORCE_PUBLISHER_DIR` names another publisher folder (tests, scripted use).
pub const PUBLISHER_ENV: &str = "OPENFORCE_PUBLISHER_DIR";

/// The editor's user config folder: the folder of `OPENFORCE_EDITOR_SETTINGS` when set, else
/// `OpenForce` under `%APPDATA%` or `~/.config` (the same rule [`crate::ui::settings`] uses; a
/// small local copy here keeps this module self-contained for the integration test).
pub fn default_config_dir() -> Option<PathBuf> {
    if let Some(settings) = std::env::var_os("OPENFORCE_EDITOR_SETTINGS").filter(|v| !v.is_empty())
    {
        if let Some(parent) = PathBuf::from(settings).parent() {
            if !parent.as_os_str().is_empty() {
                return Some(parent.to_path_buf());
            }
            return None;
        }
    }
    let base = std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("OpenForce"))
}

/// The folder the author's key pair lives in.
pub fn default_publisher_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(PUBLISHER_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(default_config_dir()?.join(PUBLISHER_DIR))
}

/// The originals hash list the check uses when the caller names none: the `ORIGINALS_ENV` path,
/// else `originals.sha256` in the editor config folder when it exists.
pub fn discovered_originals() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(ORIGINALS_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let candidate = default_config_dir()?.join(ORIGINALS_FILE);
    candidate.is_file().then_some(candidate)
}

/// The converted-outputs hash list when one exists (optional; the originals list always applies).
pub fn discovered_converted() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(CONVERTED_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let candidate = default_config_dir()?.join(CONVERTED_FILE);
    candidate.is_file().then_some(candidate)
}

// ---------------------------------------------------------------------------------------------
// Small text helpers (no panics on any input)
// ---------------------------------------------------------------------------------------------

/// Lower-case hex of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The SHA-256 of `bytes`, lower-case hex (MODREPO-01-36).
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// Whether `text` is a display string of at most `max` bytes with no control character
/// (MODREPO-01-05, -72); `allow_breaks` permits `\n` and `\t` (description and changelog).
pub fn display_text_problem(
    text: &str,
    max: usize,
    allow_breaks: bool,
    what: &str,
) -> Option<String> {
    if text.len() > max {
        return Some(format!(
            "the {what} is {} bytes; the limit is {max}",
            text.len()
        ));
    }
    if text
        .chars()
        .any(|c| (c <= '\u{1f}' || c == '\u{7f}') && !(allow_breaks && (c == '\n' || c == '\t')))
    {
        return Some(format!("the {what} holds a control character"));
    }
    None
}

/// Whether `url` is an absolute `https://` URL with a non-empty host, no user info and no
/// fragment, at most 2048 bytes (MODREPO-01-48, -49).
pub fn is_https_url(url: &str) -> bool {
    if url.is_empty() || url.len() > MAX_URL_BYTES || url.contains('#') {
        return false;
    }
    if url.chars().any(|c| c <= ' ' || c == '\u{7f}' || c == '\\') {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    !host.is_empty()
}

/// Today's date in UTC as `YYYY-MM-DD` (MODREPO-01-23).
pub fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil-from-days algorithm (public-domain calendar arithmetic).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

/// The problem with a licence field, or `None` when it is an acceptable SPDX expression
/// (MODREPO-01-37: 1..=64 bytes, printable ASCII of an SPDX expression).
pub fn licence_problem(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(
            "no licence set: an SPDX licence expression (for example CC-BY-4.0) is required to publish"
                .to_string(),
        );
    }
    if trimmed.len() > MAX_LICENCE_BYTES {
        return Some(format!(
            "the licence is {} bytes; the limit is {MAX_LICENCE_BYTES}",
            trimmed.len()
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'(' | b')' | b' '))
    {
        return Some(
            "the licence is not an SPDX expression (letters, digits, . - + ( ) and spaces only)"
                .to_string(),
        );
    }
    if !trimmed.bytes().any(|b| b.is_ascii_alphabetic()) {
        return Some("the licence has no licence name".to_string());
    }
    None
}

// ---------------------------------------------------------------------------------------------
// The author's key pair
// ---------------------------------------------------------------------------------------------

/// The author's key, as the publish panel shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorKey {
    /// The 16 lower-case hex key id (MODREPO-01-11).
    pub keyid: String,
    /// The bare base64 Ed25519 public key (MODREPO-01-11).
    pub public_base64: String,
    /// The public key box file (`author.pub`).
    pub public_path: PathBuf,
    /// The password-protected secret key box file (`author.key`).
    pub secret_path: PathBuf,
}

/// The key id of a minisign public key: the 16 lower-case hex digits of bytes 2..10 of the
/// decoded key (MODREPO-01-11).
pub fn keyid_of(public_base64: &str) -> Result<String, String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(public_base64.trim())
        .map_err(|e| format!("the public key is not valid base64: {e}"))?;
    let id = decoded
        .get(2..10)
        .ok_or_else(|| "the public key is too short for an Ed25519 minisign key".to_string())?;
    Ok(hex_encode(id))
}

/// A public key as the bare base64 line: a bare key or a whole `.pub` box (its line that is not
/// a comment).
pub fn normalize_public_key(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with("untrusted comment")
                && !line.starts_with("trusted comment")
        })
        .unwrap_or_else(|| text.trim())
        .to_string()
}

/// Create a new password-protected Ed25519 author key in `dir`. An existing key is never
/// overwritten: the two files must be backed up (or deliberately deleted) first.
pub fn create_author_key(dir: &Path, password: &str) -> Result<AuthorKey, String> {
    if password.is_empty() {
        return Err(
            "a password is required: the author key is stored password-protected".to_string(),
        );
    }
    let secret_path = dir.join(AUTHOR_SECRET_FILE);
    let public_path = dir.join(AUTHOR_PUBLIC_FILE);
    if secret_path.exists() || public_path.exists() {
        return Err(format!(
            "an author key already exists in {}; back up author.key and author.pub and keep them \
             safe. Delete both files deliberately to create a new key (a new key cannot update \
             mods pinned to the old one)",
            dir.display()
        ));
    }
    let pair = minisign::KeyPair::generate_encrypted_keypair(
        minisign::KeyAlgorithm::Ed25519,
        Some(password.to_string()),
    )
    .map_err(|e| format!("cannot generate the author key: {e}"))?;
    let public_box = pair
        .pk
        .to_box()
        .map_err(|e| format!("cannot write the public key: {e}"))?
        .into_string();
    let secret_box = pair
        .sk
        .to_box(None)
        .map_err(|e| format!("cannot write the secret key: {e}"))?
        .into_string();
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::write(&secret_path, secret_box.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", secret_path.display()))?;
    restrict_permissions(&secret_path);
    std::fs::write(&public_path, public_box.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", public_path.display()))?;
    load_author_key(dir)?.ok_or_else(|| "the author key was not written".to_string())
}

/// Restrict a file to its owner where the platform has permission bits.
fn restrict_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// The author key stored in `dir`, or `None` when no `author.pub` is there.
pub fn load_author_key(dir: &Path) -> Result<Option<AuthorKey>, String> {
    let public_path = dir.join(AUTHOR_PUBLIC_FILE);
    let secret_path = dir.join(AUTHOR_SECRET_FILE);
    if !public_path.is_file() {
        if secret_path.is_file() {
            return Err(format!(
                "{} holds author.key but no author.pub: the public key is missing",
                dir.display()
            ));
        }
        return Ok(None);
    }
    let text = std::fs::read_to_string(&public_path)
        .map_err(|e| format!("cannot read {}: {e}", public_path.display()))?;
    let public_base64 = normalize_public_key(&text);
    let keyid = keyid_of(&public_base64)?;
    Ok(Some(AuthorKey {
        keyid,
        public_base64,
        public_path,
        secret_path,
    }))
}

/// Decrypt an author secret box file with its password (or read an unencrypted one when no
/// password is given, as the test keys are).
pub fn read_secret_key(
    secret_path: &Path,
    password: Option<&str>,
) -> Result<minisign::SecretKey, String> {
    let text = std::fs::read_to_string(secret_path)
        .map_err(|e| format!("cannot read {}: {e}", secret_path.display()))?;
    let box_text = minisign::SecretKeyBox::from_string(&text)
        .map_err(|e| format!("{}: {e}", secret_path.display()))?;
    match password {
        Some(password) => box_text.into_secret_key(Some(password.to_string())),
        None => box_text.into_unencrypted_secret_key(),
    }
    .map_err(|e| format!("{}: {e}", secret_path.display()))
}

// ---------------------------------------------------------------------------------------------
// Publishing one release
// ---------------------------------------------------------------------------------------------

/// Everything one publish needs: the package, the author's metadata and the key.
#[derive(Clone, Debug, Default)]
pub struct PublishRequest {
    /// The mod folder (for the originals check when a hash list is configured).
    pub mod_dir: PathBuf,
    /// The exported `.ofpak` (`<id>-<version>.ofpak`).
    pub package: PathBuf,
    /// Where the release record and the detached signature are written (the package's folder).
    pub out_dir: PathBuf,
    /// The mod id (plain id, from the project and `sfmod.json`).
    pub id: String,
    /// The version text (`ModVersion`, from the project and `sfmod.json`).
    pub version: String,
    /// Display name, 1..=80 bytes.
    pub name: String,
    /// One-line summary, 0..=160 bytes.
    pub summary: String,
    /// Plain-text description, 0..=8192 bytes.
    pub description: String,
    /// Author names, separated by commas or semicolons (1..=8 names, each 1..=80 bytes).
    pub authors: String,
    /// The SPDX licence expression (required).
    pub licence: String,
    /// Whether the release may be mirrored and archived (D7).
    pub redistributable: bool,
    /// One of [`KIND_WORDS`].
    pub kind: String,
    /// Tags, separated by commas (0..=8 from [`TAGS`]).
    pub tags: String,
    /// Optional homepage (`https://`).
    pub homepage: String,
    /// Where the author hosts the package: one `https://` URL per entry, 1..=16.
    pub urls: Vec<String>,
    /// `*` or `>=X.Y.Z`.
    pub requires_openforce: String,
    /// Optional changelog, 0..=2048 bytes.
    pub changelog: String,
    /// The author's password-protected secret key file.
    pub key: PathBuf,
    /// The password of the key.
    pub password: Option<String>,
    /// Originals hash list to enforce before publishing (optional).
    pub originals: Option<PathBuf>,
    /// Converted-outputs hash list to enforce (optional).
    pub converted: Option<PathBuf>,
}

/// What one publish wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    /// The package that was signed.
    pub package: PathBuf,
    /// The detached minisign signature over the package bytes (`<package>.minisig`).
    pub signature_path: PathBuf,
    /// The release record (`<id>-<version>.release.json`), a one-release mod entry.
    pub release_json: PathBuf,
    /// The author's key id.
    pub keyid: String,
    /// The outer SHA-256 of the package (64 lower-case hex).
    pub sha256: String,
    /// The mod hash (`CONTENTS.txt` `stream`, 16 lower-case hex).
    pub mod_hash: String,
    /// The package's byte length.
    pub size: u64,
    /// Part sizes and hashes when the package is over 2 GiB (MODREPO-01-28); empty otherwise.
    pub parts: usize,
}

fn split_list(text: &str) -> Vec<String> {
    text.split([',', ';'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// One release's parts: the whole-file SHA-256, size and, for a release over 2 GiB, the parts
/// (MODREPO-01-28, -65).
type ReleaseParts = Vec<(u64, String)>;

fn hash_release_parts(path: &Path) -> Result<(u64, String, ReleaseParts), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    let size = meta.len();
    if size == 0 || size > MAX_RELEASE_SIZE {
        return Err(format!(
            "the package is {size} bytes; a release is 1..={MAX_RELEASE_SIZE} bytes (MODREPO-01-65)"
        ));
    }
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    let mut whole = Sha256::new();
    let mut part = Sha256::new();
    let mut part_len: u64 = 0;
    let mut parts: ReleaseParts = Vec::new();
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        whole.update(chunk);
        let mut consumed = 0usize;
        while consumed < chunk.len() {
            let room =
                usize::try_from(MAX_PART_SIZE.saturating_sub(part_len)).unwrap_or(usize::MAX);
            let take = room.min(chunk.len().saturating_sub(consumed));
            let slice = chunk
                .get(consumed..consumed.saturating_add(take))
                .unwrap_or_default();
            part.update(slice);
            part_len = part_len.saturating_add(take as u64);
            total = total.saturating_add(take as u64);
            consumed = consumed.saturating_add(take);
            if part_len == MAX_PART_SIZE {
                let digest = part.finalize();
                parts.push((part_len, hex_encode(digest.as_slice())));
                part = Sha256::new();
                part_len = 0;
            }
            if take == 0 {
                return Err(format!("cannot partition {} into parts", path.display()));
            }
        }
    }
    if size <= MAX_PART_SIZE {
        parts.clear();
    } else if part_len > 0 {
        let digest = part.finalize();
        parts.push((part_len, hex_encode(digest.as_slice())));
    }
    if total != size {
        return Err(format!(
            "{} changed while it was hashed ({total} of {size} bytes)",
            path.display()
        ));
    }
    let whole_digest = whole.finalize();
    Ok((size, hex_encode(whole_digest.as_slice()), parts))
}

/// The six-line release statement the author signs (MODREPO-01-26): LF-terminated lines, no
/// leading or trailing spaces.
pub fn release_statement(
    id: &str,
    version: &str,
    size: u64,
    sha256: &str,
    mod_hash: &str,
) -> Vec<u8> {
    format!(
        "{RELEASE_STATEMENT_FORMAT}\nid {id}\nversion {version}\nsize {size}\nsha256 {sha256}\nmod_hash {mod_hash}\n"
    )
    .into_bytes()
}

/// Sign `bytes` with an author minisign key: one password-protected Ed25519 signature box.
pub fn sign_box(sk: &minisign::SecretKey, bytes: &[u8], comment: &str) -> Result<String, String> {
    let trusted = format!("trusted comment: {comment}");
    let untrusted = format!("untrusted comment: {comment}");
    minisign::sign(None, sk, bytes, Some(&trusted), Some(&untrusted))
        .map(|box_text| box_text.into_string())
        .map_err(|e| format!("cannot sign: {e}"))
}

/// Verify one minisign signature box over `bytes` under a bare base64 Ed25519 public key,
/// refusing legacy signatures (MODREPO-01-12).
pub fn verify_box(public_base64: &str, bytes: &[u8], signature: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::from_base64(public_base64.trim())
        .map_err(|e| format!("the public key is not a minisign key: {e}"))?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| format!("the signature does not decode: {e}"))?;
    key.verify(bytes, &sig, false)
        .map_err(|e| format!("the signature does not verify: {e}"))
}

fn build_release_entry(
    req: &PublishRequest,
    version: &str,
    size: u64,
    sha256: &str,
    mod_hash: &str,
    parts: &[(u64, String)],
    signature: String,
) -> Result<serde_json::Value, String> {
    if !req.urls.is_empty() && req.urls.len() > MAX_URLS {
        return Err(format!(
            "a release lists 1..={MAX_URLS} download URLs, not {}",
            req.urls.len()
        ));
    }
    let mut urls: Vec<serde_json::Value> = Vec::new();
    for url in &req.urls {
        let trimmed = url.trim();
        if !is_https_url(trimmed) {
            return Err(format!(
                "download URL {trimmed:?} is not an https URL of at most {MAX_URL_BYTES} bytes \
                 (MODREPO-01-48, -49)"
            ));
        }
        urls.push(serde_json::Value::String(trimmed.to_string()));
    }
    let parts_json: Vec<serde_json::Value> = parts
        .iter()
        .map(|(size, sha)| serde_json::json!({ "size": size, "sha256": sha }))
        .collect();
    let changelog = {
        let text = req.changelog.trim_end_matches(['\r', '\n']);
        if text.trim().is_empty() {
            None
        } else {
            if let Some(why) = display_text_problem(text, MAX_CHANGELOG_BYTES, true, "changelog") {
                return Err(why);
            }
            Some(serde_json::Value::String(text.to_string()))
        }
    };
    let requires_openforce = {
        let text = req.requires_openforce.trim();
        let text = if text.is_empty() { "*" } else { text };
        if text != "*" {
            let Some(version_text) = text.strip_prefix(">=") else {
                return Err(format!(
                    "requires_openforce {text:?} is not \"*\" or \">=X.Y.Z\" (MODREPO-01-30)"
                ));
            };
            if sf_mod::ModVersion::parse(version_text.trim()).is_none() {
                return Err(format!(
                    "requires_openforce {text:?} is not \"*\" or \">=X.Y.Z\" (MODREPO-01-30)"
                ));
            }
        }
        text.to_string()
    };
    let published = today_utc();
    if !req.urls.is_empty() && urls.is_empty() {
        return Err("a release needs at least one download URL (MODREPO-01-47)".to_string());
    }
    Ok(serde_json::json!({
        "version": version,
        "size": size,
        "sha256": sha256,
        "mod_hash": mod_hash,
        "parts": parts_json,
        "urls": urls,
        "signature": signature,
        "requires": { "openforce": requires_openforce, "package": PACKAGE_SCHEMA },
        "depends": [],
        "conflicts": [],
        "load_after": [],
        "published": published,
        "yanked": serde_json::Value::Null,
        "changelog": changelog,
        "compat": serde_json::Value::Null,
        "hot": false,
    }))
}

/// Publish one exported package: check the metadata, hash the package, sign the release statement
/// and the package bytes, and write `<id>-<version>.release.json` and `<package>.minisig`.
/// Nothing is sent anywhere (D13).
pub fn publish_release(req: &PublishRequest) -> Result<Published, String> {
    let id = req.id.trim();
    if !sf_mod::is_plain_id(id) {
        return Err(format!(
            "the mod id {id:?} is not a plain id (letters, digits, _ - . only, MODREPO-01-35)"
        ));
    }
    let version_text = req.version.trim();
    let Some(version) = sf_mod::ModVersion::parse(version_text) else {
        return Err(format!(
            "version {version_text:?} is not dotted numeric (MODREPO-01-35)"
        ));
    };
    let version_text = version.to_string();
    let name = req.name.trim();
    if name.is_empty() {
        return Err("the mod needs a display name (1..=80 bytes)".to_string());
    }
    if let Some(why) = display_text_problem(name, MAX_NAME_BYTES, false, "name") {
        return Err(why);
    }
    let summary = req.summary.trim();
    if let Some(why) = display_text_problem(summary, MAX_SUMMARY_BYTES, false, "summary") {
        return Err(why);
    }
    if let Some(why) =
        display_text_problem(&req.description, MAX_DESCRIPTION_BYTES, true, "description")
    {
        return Err(why);
    }
    if let Some(why) = licence_problem(&req.licence) {
        return Err(why);
    }
    let licence = req.licence.trim().to_string();
    let authors = split_list(&req.authors);
    if authors.is_empty() || authors.len() > 8 {
        return Err(format!(
            "list 1..=8 authors separated by commas (MODREPO-01-59); found {}",
            authors.len()
        ));
    }
    for author in &authors {
        if author.is_empty() || author.len() > MAX_AUTHOR_BYTES {
            return Err(format!(
                "an author is 1..={MAX_AUTHOR_BYTES} bytes (MODREPO-01-59)"
            ));
        }
        if let Some(why) = display_text_problem(author, MAX_AUTHOR_BYTES, false, "author") {
            return Err(why);
        }
    }
    let kind = req.kind.trim().to_ascii_lowercase();
    if !KIND_WORDS.contains(&kind.as_str()) {
        return Err(format!(
            "kind {kind:?} is outside the closed list {KIND_WORDS:?} (MODREPO-01-07)"
        ));
    }
    let tags = split_list(&req.tags);
    if tags.len() > 8 {
        return Err("a mod lists at most 8 tags (MODREPO-01-60)".to_string());
    }
    let mut seen_tags: BTreeSet<String> = BTreeSet::new();
    for tag in &tags {
        if !TAGS.contains(&tag.as_str()) {
            return Err(format!(
                "tag {tag:?} is outside the closed list {TAGS:?} (MODREPO-01-07, -60)"
            ));
        }
        if !seen_tags.insert(tag.clone()) {
            return Err(format!("tag {tag:?} is listed twice (MODREPO-01-60)"));
        }
    }
    let homepage = {
        let text = req.homepage.trim();
        if text.is_empty() {
            None
        } else if is_https_url(text) {
            Some(serde_json::Value::String(text.to_string()))
        } else {
            return Err(format!(
                "homepage {text:?} is not an https URL of at most {MAX_URL_BYTES} bytes \
                 (MODREPO-01-38, -70)"
            ));
        }
    };
    if req.urls.is_empty() {
        return Err(
            "give at least one download URL where the package is hosted (1..=16 https URLs, \
             MODREPO-01-47)"
                .to_string(),
        );
    }
    if req.urls.len() > MAX_URLS {
        return Err(format!(
            "one release lists 1..={MAX_URLS} download URLs (MODREPO-01-47)"
        ));
    }

    // The package must be the mod it claims to be and pass the end-to-end check (MODREPO-01-74).
    if !req.package.is_file() {
        return Err(format!(
            "{} is not a file: export the package first",
            req.package.display()
        ));
    }
    let opened = sf_mod::package::verify(&req.package)
        .map_err(|e| format!("{} does not verify: {e}", req.package.display()))?;
    if opened.index.mod_id != id {
        return Err(format!(
            "the package carries mod id {:?}, not {id:?}",
            opened.index.mod_id
        ));
    }
    let package_version = sf_mod::ModVersion::parse(&opened.index.version);
    if package_version != Some(version) {
        return Err(format!(
            "the package carries version {:?}, not {version_text:?}",
            opened.index.version
        ));
    }
    let mod_hash = match &opened.index.stream {
        Some(stream) => stream.clone(),
        None => sf_mod::ModFiles::open(&req.package)
            .and_then(|files| files.hash())
            .map(|(_, _, hash)| hash)
            .map_err(|e| format!("cannot hash {}: {e}", req.package.display()))?,
    };

    // The copyright guard runs before anything is signed or handed on (plan section 10.1).
    let originals = match &req.originals {
        Some(path) => Some(load_hashlist(path)?),
        None => None,
    };
    let converted = match &req.converted {
        Some(path) => Some(load_hashlist(path)?),
        None => None,
    };
    if let Some(list) = &originals {
        if req.mod_dir.is_dir() {
            let findings = check_originals_dir(&req.mod_dir, list, converted.as_ref())?;
            if let Some(first) = findings.first() {
                // This file is also a test's `#[path]` module, where the ui crate root does not
                // exist: the word's ending is written here instead of the shared helper's.
                let ending = if findings.len() == 1 { "" } else { "s" };
                return Err(format!(
                    "publish refused by the originals check: {}: {} ({} finding{})",
                    first.path,
                    first.message,
                    findings.len(),
                    ending
                ));
            }
        }
    }

    let (size, sha256, parts) = hash_release_parts(&req.package)?;
    let statement = release_statement(id, &version_text, size, &sha256, &mod_hash);
    let public_base64 = {
        let text = std::fs::read_to_string(
            req.key
                .parent()
                .map(|dir| dir.join(AUTHOR_PUBLIC_FILE))
                .unwrap_or_default(),
        )
        .ok();
        match text {
            Some(text) if !normalize_public_key(&text).is_empty() => normalize_public_key(&text),
            _ => {
                // The public key is derived from the secret key the caller named (a test key
                // may sit alone outside a publisher folder).
                let sk = read_secret_key(&req.key, req.password.as_deref())?;
                let pk = minisign::PublicKey::from_secret_key(&sk)
                    .map_err(|e| format!("cannot derive the public key: {e}"))?;
                pk.to_base64()
            }
        }
    };
    let keyid = keyid_of(&public_base64)?;
    let sk = read_secret_key(&req.key, req.password.as_deref())?;
    let release_signature = sign_box(&sk, &statement, "openforce release")?;
    // Verify what was just produced before writing it: a wrong key or algorithm is caught here.
    verify_box(&public_base64, &statement, &release_signature)?;
    let file_signature = {
        let mut file = std::fs::File::open(&req.package)
            .map_err(|e| format!("cannot open {}: {e}", req.package.display()))?;
        minisign::sign(
            None,
            &sk,
            &mut file,
            Some("trusted comment: openforce release package"),
            Some("untrusted comment: openforce release package"),
        )
        .map_err(|e| format!("cannot sign the package: {e}"))?
        .into_string()
    };
    // The detached package signature is over the file's exact bytes; verify it through the
    // streaming verifier, so the pre-hashed Ed25519 path is checked without reading it all.
    {
        let key = minisign_verify::PublicKey::from_base64(&public_base64)
            .map_err(|e| format!("the public key is not a minisign key: {e}"))?;
        let sig = minisign_verify::Signature::decode(&file_signature)
            .map_err(|e| format!("the package signature does not decode: {e}"))?;
        let mut verifier = key
            .verify_stream(&sig)
            .map_err(|e| format!("the package signature cannot be verified: {e}"))?;
        let mut file = std::fs::File::open(&req.package)
            .map_err(|e| format!("cannot open {}: {e}", req.package.display()))?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|e| format!("cannot read {}: {e}", req.package.display()))?;
            if read == 0 {
                break;
            }
            verifier.update(buffer.get(..read).unwrap_or_default());
        }
        verifier
            .finalize()
            .map_err(|e| format!("the package signature does not verify: {e}"))?;
    }

    let release = build_release_entry(
        req,
        &version_text,
        size,
        &sha256,
        &mod_hash,
        &parts,
        release_signature,
    )?;
    let entry = serde_json::json!({
        "id": id,
        "name": name,
        "summary": summary,
        "description": req.description,
        "authors": authors,
        "licence": licence,
        "redistributable": req.redistributable,
        "kind": kind,
        "tags": tags,
        "homepage": homepage,
        "author_keys": [keyid],
        "releases": [release],
    });
    let text = serde_json::to_string_pretty(&entry)
        .map_err(|e| format!("cannot write the release record: {e}"))?;
    let out_dir = if req.out_dir.as_os_str().is_empty() {
        req.package
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    } else {
        req.out_dir.clone()
    };
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let release_json = out_dir.join(format!("{id}-{version_text}.release.json"));
    write_atomic(&release_json, format!("{text}\n").as_bytes())?;
    let package_name = req
        .package
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", req.package.display()))?;
    let signature_path = out_dir.join(format!("{package_name}.minisig"));
    write_atomic(&signature_path, file_signature.as_bytes())?;
    Ok(Published {
        package: req.package.clone(),
        signature_path,
        release_json,
        keyid,
        sha256,
        mod_hash,
        size,
        parts: parts.len(),
    })
}

/// Write `bytes` through a temporary file and a rename in the same folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let staging = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&staging, bytes)
        .map_err(|e| format!("cannot write {}: {e}", staging.display()))?;
    std::fs::rename(&staging, path).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot move {} into place: {e}", path.display())
    })
}

/// The public release page URL of a mod id on the default repository's site.
pub fn release_page_url(base: &str, id: &str) -> String {
    let base = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    format!("{base}mods/{id}.html")
}

/// Opens `url` in the player's system browser (never inside the editor, never from a background
/// thread). The caller has already checked the URL is `https://` and confirmed it with the
/// author. Returns the command that was started; the editor itself makes no network call.
pub fn open_external(url: &str) -> Result<(), String> {
    if !is_https_url(url) {
        return Err(format!("{url:?} is not an https URL"));
    }
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open the browser: {e}"))
}

// ---------------------------------------------------------------------------------------------
// The copyright guard: the originals check (plan section 10.1, D8; ours)
// ---------------------------------------------------------------------------------------------

/// The most lines one hash list may hold.
pub const MAX_HASHLIST_ENTRIES: usize = 500_000;
/// The largest hash list read, in bytes.
pub const MAX_HASHLIST_BYTES: u64 = 64 * 1024 * 1024;
/// A `.cff` with at least this many distinct tables is treated as a whole database: a delta
/// database carries the tables the mod edits; the original's `GameData.cff` carries its whole set.
pub const WHOLE_DATABASE_TABLES: usize = 32;

/// One entry of an originals or converted-outputs hash list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashListEntry {
    pub sha256: String,
    pub rel: String,
}

/// A hash list (`<64 lower hex>  <relative path>` per line, the `sfkit mods.repo
/// originals-hashlist` format): hashes only, never the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HashList {
    pub entries: Vec<HashListEntry>,
    /// sha256 -> relative path.
    pub by_sha256: BTreeMap<String, String>,
    /// lower-cased relative path -> relative path.
    pub by_path: BTreeMap<String, String>,
}

/// Parse a hash list: blank lines skipped; every other line is 64 lower-case hex digits, two
/// spaces (or whitespace), and a relative path without control characters.
pub fn parse_hashlist(text: &str) -> Result<HashList, String> {
    if text.len() as u64 > MAX_HASHLIST_BYTES {
        return Err(format!(
            "the hash list is {} bytes; the maximum is {MAX_HASHLIST_BYTES}",
            text.len()
        ));
    }
    let mut list = HashList::default();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if list.entries.len() >= MAX_HASHLIST_ENTRIES {
            return Err(format!(
                "the hash list holds more than {MAX_HASHLIST_ENTRIES} entries"
            ));
        }
        let (hash, rel) = match line.split_once("  ") {
            Some((hash, rel)) => (hash, rel),
            None => {
                let mut parts = line.splitn(2, char::is_whitespace);
                (
                    parts.next().unwrap_or_default(),
                    parts.next().unwrap_or_default().trim_start(),
                )
            }
        };
        let hash = hash.trim();
        let rel = rel.trim();
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!(
                "line {}: {hash:?} is not 64 lower-case hex digits",
                number + 1
            ));
        }
        if rel.is_empty() || rel.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}') {
            return Err(format!(
                "line {}: the path is empty or has a control character",
                number + 1
            ));
        }
        let rel = rel.replace('\\', "/");
        list.by_sha256.insert(hash.to_string(), rel.clone());
        list.by_path.insert(rel.to_ascii_lowercase(), rel.clone());
        list.entries.push(HashListEntry {
            sha256: hash.to_string(),
            rel,
        });
    }
    Ok(list)
}

/// Read and parse a hash list file.
pub fn load_hashlist(path: &Path) -> Result<HashList, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > MAX_HASHLIST_BYTES {
        return Err(format!(
            "{} is {} bytes; the maximum is {MAX_HASHLIST_BYTES}",
            path.display(),
            meta.len()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8", path.display()))?;
    parse_hashlist(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// One copyright-guard finding: the mod file and what is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalFinding {
    pub path: String,
    pub message: String,
}

/// The converted outputs a stock OpenForce setup would make from each original file, by path
/// (plan section 2 "Never hosted": `textures_hd/*.ktx2`, `models_hd/*.glb`, `audio/*.opus` made
/// from originals). A mod file at one of these paths is an edited or converted derivative of an
/// original and is refused until D8 is decided.
pub fn converted_paths_of(originals: &HashList) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for entry in &originals.entries {
        let rel = entry.rel.replace('\\', "/");
        let lower = rel.to_ascii_lowercase();
        let (dir, name) = match lower.rsplit_once('/') {
            Some((dir, name)) => (dir, name),
            None => ("", lower.as_str()),
        };
        let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
        let path_name = rel.rsplit_once('/').map(|(_, n)| n).unwrap_or(&rel);
        let _ = path_name;
        let mut add = |converted: String| {
            out.entry(converted).or_insert_with(|| entry.rel.clone());
        };
        if dir == "texture" || dir == "textures" {
            add(format!("textures/{stem}.ktx2"));
            add(format!("textures_hd/{stem}.ktx2"));
        }
        if dir == "mesh"
            || dir == "skinning"
            || dir == "animation"
            || dir == "object"
            || dir == "figure_template"
        {
            add(format!("models_hd/{stem}.glb"));
        }
        if dir == "sound" || dir == "audio" || dir == "speech" || dir == "music" {
            add(format!("audio/{stem}.opus"));
            add(format!("audio/sound/{stem}.opus"));
            if let Some((prefix, rest)) = lower.split_once('/') {
                let rest_stem = rest.rsplit_once('.').map(|(s, _)| s).unwrap_or(rest);
                add(format!("audio/{prefix}/{rest_stem}.opus"));
            }
        }
        // A converted output whose stem is the original's file name at the same top folder.
        if lower.ends_with(".ktx2") || lower.ends_with(".glb") || lower.ends_with(".opus") {
            add(lower);
        }
    }
    out
}

/// Walk a mod folder (or an extracted package): the same exclusions as the export walk
/// (`.sfedit`, `*.zip`, `*.ofpak`, `*.tmp`, hidden names, `dist/` and `target/` at the root).
pub fn walk_for_originals(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    fn walk_into(
        dir: &Path,
        prefix: &str,
        depth: usize,
        out: &mut Vec<(String, PathBuf)>,
    ) -> Result<(), String> {
        if depth > 12 {
            return Err(format!("{} nests deeper than 12 levels", dir.display()));
        }
        if out.len() > 100_000 {
            return Err(format!("{} holds more than 100000 files", dir.display()));
        }
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| format!("a name in {} is not UTF-8", dir.display()))?;
            if name.starts_with('.') || name.chars().any(|c| c.is_control()) {
                continue;
            }
            let file_type = entry
                .file_type()
                .map_err(|e| format!("cannot stat {name}: {e}"))?;
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if file_type.is_dir() {
                if depth == 0 && (name == "dist" || name == "target") {
                    continue;
                }
                walk_into(&entry.path(), &rel, depth + 1, out)?;
            } else if file_type.is_file() {
                if depth == 0 && name == sf_mod::package::INDEX_NAME {
                    continue;
                }
                if [".sfedit", ".zip", ".ofpak", ".tmp"]
                    .iter()
                    .any(|ext| name.ends_with(ext))
                {
                    continue;
                }
                out.push((rel, entry.path()));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk_into(dir, "", 0, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Why a `.cff` file is a whole game database, when it is one: the canonical path
/// `data/GameData.cff`, or a chunk container carrying at least [`WHOLE_DATABASE_TABLES`] tables.
pub fn whole_database_reason(rel: &str, bytes: &[u8]) -> Option<String> {
    let lower = rel.to_ascii_lowercase();
    if lower == "data/gamedata.cff" || lower.ends_with("/gamedata.cff") {
        return Some(
            "is data/GameData.cff, the whole game database: refused always (plan section 10.1)"
                .to_string(),
        );
    }
    let Ok(container) = sf_io::chunkfile::ChunkFile::parse(bytes) else {
        return None;
    };
    let ids: BTreeSet<u16> = container.chunks().iter().map(|c| c.base_id()).collect();
    if ids.len() >= WHOLE_DATABASE_TABLES {
        return Some(format!(
            "holds {} tables: a whole game database, not a delta database: refused always \
             (plan section 10.1)",
            ids.len()
        ));
    }
    None
}

/// Run the copyright guard over the mod files directly under `dir` (a mod folder or an extracted
/// package): byte-identical originals, converted outputs of originals, whole-database `.cff`
/// files, and edited derivatives (a mod file at an original path or at a converted output's
/// path) until D8 is decided.
pub fn check_originals_dir(
    dir: &Path,
    originals: &HashList,
    converted: Option<&HashList>,
) -> Result<Vec<OriginalFinding>, String> {
    let converted_paths = converted_paths_of(originals);
    let mut findings: Vec<OriginalFinding> = Vec::new();
    for (rel, path) in walk_for_originals(dir)? {
        let lower = rel.to_ascii_lowercase();
        let bytes =
            std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let hash = sha256_hex(&bytes);
        if let Some(original) = originals.by_sha256.get(&hash) {
            findings.push(OriginalFinding {
                path: rel.clone(),
                message: format!(
                    "is byte-identical to the original game file {original}: an original game \
                     file may never be shipped or mirrored"
                ),
            });
            continue;
        }
        if let Some(list) = converted {
            if let Some(original) = list.by_sha256.get(&hash) {
                findings.push(OriginalFinding {
                    path: rel.clone(),
                    message: format!(
                        "is a converted output of the original game file {original}: refused \
                         always (plan section 10.1)"
                    ),
                });
                continue;
            }
        }
        if let Some(original) = originals.by_path.get(&lower) {
            findings.push(OriginalFinding {
                path: rel.clone(),
                message: format!(
                    "has the path of the original game file {original}: an edited derivative is \
                     refused until D8 is decided"
                ),
            });
            continue;
        }
        if let Some(original) = converted_paths.get(&lower) {
            findings.push(OriginalFinding {
                path: rel.clone(),
                message: format!(
                    "is at the path a stock setup converts to from the original game file \
                     {original}: a converted output of an original is refused always"
                ),
            });
            continue;
        }
        if lower.starts_with("data/") && lower.ends_with(".cff") {
            if let Some(reason) = whole_database_reason(&rel, &bytes) {
                findings.push(OriginalFinding {
                    path: rel.clone(),
                    message: reason,
                });
            }
        }
    }
    Ok(findings)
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

    fn fresh(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("editor-publish-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        root
    }

    fn sample_package(root: &Path, id: &str, version: &str, extra: &[(&str, &[u8])]) -> PathBuf {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (
                "sfmod.json".to_string(),
                format!(r#"{{"id":"{id}","name":"Demo","version":"{version}"}}"#).into_bytes(),
            ),
            (
                "sfsf/campaigns/demo.json".to_string(),
                br#"{"name":"Demo campaign"}"#.to_vec(),
            ),
        ];
        for (rel, bytes) in extra {
            files.push((rel.to_string(), bytes.to_vec()));
        }
        let package = sf_mod::package::build(id, version, None, files).expect("build");
        let path = root.join(format!("{id}-{version}.ofpak"));
        std::fs::write(&path, package).expect("write");
        path
    }

    fn request(root: &Path, package: &Path, key: &Path, password: Option<&str>) -> PublishRequest {
        PublishRequest {
            mod_dir: root.join("mod"),
            package: package.to_path_buf(),
            out_dir: root.join("out"),
            id: "demo".to_string(),
            version: "1.0.0".to_string(),
            name: "Demo campaign".to_string(),
            summary: "A campaign for the tests".to_string(),
            description: "Plain text.".to_string(),
            authors: "Test Author".to_string(),
            licence: "CC-BY-4.0".to_string(),
            redistributable: true,
            kind: "campaign".to_string(),
            tags: "campaign".to_string(),
            homepage: String::new(),
            urls: vec!["https://example.com/demo-1.0.0.ofpak".to_string()],
            requires_openforce: "*".to_string(),
            changelog: String::new(),
            key: key.to_path_buf(),
            password: password.map(str::to_string),
            originals: None,
            converted: None,
        }
    }

    #[test]
    fn an_author_key_is_password_protected_backed_up_by_the_author_and_never_overwritten() {
        let root = fresh("key");
        let publisher = root.join("publisher");
        assert_eq!(
            create_author_key(&publisher, "").expect_err("no password"),
            "a password is required: the author key is stored password-protected"
        );
        let key = create_author_key(&publisher, "correct horse").expect("key");
        assert_eq!(key.keyid.len(), 16);
        assert!(key.secret_path.is_file() && key.public_path.is_file());
        // The public key is readable again, its key id is the one reported.
        let loaded = load_author_key(&publisher).expect("load").expect("some");
        assert_eq!(loaded, key);
        // The secret box needs the password: a wrong one is refused.
        assert!(read_secret_key(&key.secret_path, Some("wrong")).is_err());
        let sk = read_secret_key(&key.secret_path, Some("correct horse")).expect("secret");
        let signature = sign_box(&sk, b"hello", "test").expect("sign");
        verify_box(&key.public_base64, b"hello", &signature).expect("verifies");
        assert!(verify_box(&key.public_base64, b"other", &signature).is_err());
        // A second creation refuses rather than replacing the key.
        let err = create_author_key(&publisher, "another").expect_err("existing key");
        assert!(err.contains("back up author.key"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn licence_spellings_and_control_text() {
        assert!(licence_problem("CC-BY-4.0").is_none());
        assert!(licence_problem("MIT OR Apache-2.0").is_none());
        assert!(licence_problem("GPL-3.0-or-later WITH Classpath-exception-2.0").is_none());
        for bad in ["", "   ", "CC-BY\n4.0", "a".repeat(65).as_str(), "!!!"] {
            assert!(licence_problem(bad).is_some(), "{bad:?} must be refused");
        }
        assert!(display_text_problem("ok", 4, false, "x").is_none());
        assert!(display_text_problem("line\nbreak", 20, false, "x").is_some());
        assert!(display_text_problem("line\nbreak", 20, true, "x").is_none());
        assert!(display_text_problem("bell\u{7}", 20, true, "x").is_some());
    }

    #[test]
    fn publish_signs_the_package_and_writes_the_release_record() {
        let root = fresh("publish");
        let publisher = root.join("publisher");
        let key = create_author_key(&publisher, "pw").expect("key");
        let package = sample_package(&root, "demo", "1.0.0", &[]);
        let req = request(&root, &package, &key.secret_path, Some("pw"));
        let done = publish_release(&req).expect("publish");
        assert_eq!(done.keyid, key.keyid);
        let package_bytes_expected = std::fs::read(&package).expect("read");
        assert_eq!(
            done.sha256,
            sha256_hex(&package_bytes_expected),
            "the release sha256 is the SHA-256 of the package bytes"
        );
        assert_eq!(done.size, package_bytes_expected.len() as u64);
        assert_eq!(
            done.release_json,
            root.join("out").join("demo-1.0.0.release.json")
        );
        assert!(done.signature_path.ends_with("demo-1.0.0.ofpak.minisig"));
        // The package signature verifies over the exact package bytes.
        let package_bytes = std::fs::read(&package).expect("read");
        let signature_text = std::fs::read_to_string(&done.signature_path).expect("sig");
        verify_box(&key.public_base64, &package_bytes, &signature_text).expect("package sig");
        assert!(verify_box(&key.public_base64, b"other bytes", &signature_text).is_err());
        // The release record is the mod's index entry with this release signed over the statement.
        let text = std::fs::read_to_string(&done.release_json).expect("record");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["id"], "demo");
        assert_eq!(value["licence"], "CC-BY-4.0");
        assert_eq!(value["kind"], "campaign");
        assert_eq!(value["author_keys"][0], key.keyid);
        let release = &value["releases"][0];
        assert_eq!(release["version"], "1.0.0");
        assert_eq!(release["size"], package_bytes.len() as u64);
        assert_eq!(release["sha256"], done.sha256);
        assert_eq!(release["mod_hash"], done.mod_hash);
        assert_eq!(release["requires"]["package"], PACKAGE_SCHEMA);
        let statement = release_statement(
            "demo",
            "1.0.0",
            package_bytes.len() as u64,
            &done.sha256,
            &done.mod_hash,
        );
        verify_box(
            &key.public_base64,
            &statement,
            release["signature"].as_str().expect("signature"),
        )
        .expect("release signature");
        // And no network call is made: nothing in this module opens a socket or a client.
        let source = include_str!("publish.rs");
        let tokens = [
            ["std::", "net::"].concat(),
            ["Tcp", "Stream"].concat(),
            ["Udp", "Socket"].concat(),
            ["ur", "eq::"].concat(),
            ["req", "west"].concat(),
        ];
        for token in tokens {
            assert!(!source.contains(&token), "publish.rs names {token}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_refuses_a_missing_licence_bad_url_and_wrong_package_identity() {
        let root = fresh("publish-refuse");
        let publisher = root.join("publisher");
        let key = create_author_key(&publisher, "pw").expect("key");
        let package = sample_package(&root, "demo", "1.0.0", &[]);
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.licence.clear();
        assert!(publish_release(&req)
            .expect_err("no licence")
            .contains("licence"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.urls = vec!["http://example.com/x.ofpak".to_string()];
        assert!(publish_release(&req)
            .expect_err("plain http")
            .contains("https"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.urls.clear();
        assert!(publish_release(&req)
            .expect_err("no url")
            .contains("download URL"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.version = "2.0.0".to_string();
        assert!(publish_release(&req)
            .expect_err("version mismatch")
            .contains("version"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.kind = "plugin".to_string();
        assert!(publish_release(&req)
            .expect_err("kind")
            .contains("closed list"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.tags = "campaign, campaign".to_string();
        assert!(publish_release(&req)
            .expect_err("duplicate tag")
            .contains("twice"));
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.password = Some("wrong".to_string());
        assert!(publish_release(&req)
            .expect_err("wrong password")
            .contains("author.key"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_originals_check_refuses_a_fixture_original_a_whole_database_and_edited_derivatives() {
        let root = fresh("originals");
        let original_bytes = b"SPELLFORCE ORIGINAL GAME FILE FIXTURE";
        let original_sha = sha256_hex(original_bytes);
        let list_text = format!(
            "{original_sha}  texture/fire.dds\n{}  maps/greyfell.map\n{}  sound/click.wav\n",
            "a".repeat(64),
            "b".repeat(64),
        );
        let originals = parse_hashlist(&list_text).expect("list");
        // A clean mod: its own files, none an original, none at an original or converted path.
        let clean = root.join("clean");
        std::fs::create_dir_all(clean.join("data")).expect("dir");
        std::fs::create_dir_all(clean.join("map").join("my_campaign")).expect("dir");
        std::fs::write(clean.join("data").join("2026.json"), b"{}").expect("write");
        std::fs::write(
            clean.join("map").join("my_campaign").join("start.map"),
            b"map",
        )
        .expect("write");
        assert!(check_originals_dir(&clean, &originals, None)
            .expect("check")
            .is_empty());

        // The fixture original, byte-identical, under any name.
        let leaked = root.join("leaked");
        std::fs::create_dir_all(leaked.join("data")).expect("dir");
        std::fs::write(leaked.join("data").join("leaked.bin"), original_bytes).expect("write");
        let findings = check_originals_dir(&leaked, &originals, None).expect("check");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "data/leaked.bin");
        assert!(
            findings[0].message.contains("texture/fire.dds"),
            "{findings:?}"
        );

        // A whole-database .cff is refused by its canonical path.
        let whole = root.join("whole");
        std::fs::create_dir_all(whole.join("data")).expect("dir");
        std::fs::write(
            whole.join("data").join("GameData.cff"),
            b"not even a container",
        )
        .expect("write");
        let findings = check_originals_dir(&whole, &originals, None).expect("check");
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("whole game database"),
            "{findings:?}"
        );

        // An edited derivative: a mod file at an original path, and one at a converted path.
        let edited = root.join("edited");
        std::fs::create_dir_all(edited.join("textures_hd")).expect("dir");
        std::fs::write(edited.join("textures_hd").join("fire.ktx2"), b"converted").expect("write");
        let findings = check_originals_dir(&edited, &originals, None).expect("check");
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("texture/fire.dds"),
            "{findings:?}"
        );

        let shadow = root.join("shadow");
        std::fs::create_dir_all(shadow.join("texture")).expect("dir");
        std::fs::write(shadow.join("texture").join("fire.dds"), b"edited bytes").expect("write");
        let findings = check_originals_dir(&shadow, &originals, None).expect("check");
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("edited derivative"),
            "{findings:?}"
        );

        // A converted output matching the converted hash list is refused always.
        let converted_bytes = b"ktx2 made by the stock setup from fire.dds";
        let converted_list = parse_hashlist(&format!(
            "{}  textures_hd/fire.ktx2\n",
            sha256_hex(converted_bytes)
        ))
        .expect("converted list");
        let made = root.join("made");
        std::fs::create_dir_all(made.join("textures_hd")).expect("dir");
        std::fs::write(made.join("textures_hd").join("copy.ktx2"), converted_bytes).expect("write");
        let findings =
            check_originals_dir(&made, &originals, Some(&converted_list)).expect("check");
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("converted output"),
            "{findings:?}"
        );

        // Backslashes and blank lines parse; a malformed line is refused.
        assert_eq!(parse_hashlist("\n").expect("empty").entries.len(), 0);
        assert!(parse_hashlist("xyz  a").is_err());
        assert!(parse_hashlist(&format!("{}  a\n", "A".repeat(64))).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_enforces_the_originals_list_before_signing() {
        let root = fresh("publish-originals");
        let publisher = root.join("publisher");
        let key = create_author_key(&publisher, "pw").expect("key");
        let leaked = b"SPELLFORCE ORIGINAL GAME FILE FIXTURE";
        let hashlist = root.join("originals.sha256");
        std::fs::write(
            &hashlist,
            format!("{}  texture/fire.dds\n", sha256_hex(leaked)),
        )
        .expect("write");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(mod_dir.join("data")).expect("dir");
        std::fs::write(mod_dir.join("data").join("leaked.bin"), leaked).expect("write");
        let package = sample_package(&root, "demo", "1.0.0", &[("data/leaked.bin", leaked)]);
        let mut req = request(&root, &package, &key.secret_path, Some("pw"));
        req.mod_dir = mod_dir;
        req.originals = Some(hashlist);
        let err = publish_release(&req).expect_err("originals guard");
        assert!(err.contains("originals check"), "{err}");
        assert!(err.contains("data/leaked.bin"), "{err}");
        // Nothing was written for a refused publish.
        assert!(!root.join("out").join("demo-1.0.0.release.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
