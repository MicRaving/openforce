// SPDX-License-Identifier: GPL-3.0-or-later
//! Downloading one release into the cache, with mirror fallback (MODREPO-01-109..-116).
//! **Ours**: the original has no mod repository.
//!
//! A download streams into `cache/<sha256>.part` (never into memory), resumes from the part
//! with `Range` + `If-Range` from the recorded ETag, and completes by renaming to
//! `cache/<sha256>.ofpak` only after the size and SHA-256 match. On a connect error, a
//! 4xx/5xx, a 429, a hash mismatch, a stall or the size cap the part is kept (except after a
//! hash mismatch, where corrupt bytes must never be resumed) and the next mirror URL is
//! tried; a bad host is named. Cancelling keeps the part. A download writes only under
//! `.repo/cache`, so it may run while the game runs (MODREPO-01-116).
//!
//! Large releases are split into parts (MODREPO-01-28): each part is fetched from `<url>.partNN`
//! and verified against its own size and SHA-256, then the parts are joined and the whole is
//! hashed before the rename.

use crate::index::Release;
use crate::limits::PART_RECORD_MAX_BYTES;
use crate::text;
use sf_fetch::{CancelToken, Expect, Fetch, FetchError, Progress};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The resume record beside a `.part` (MODREPO-01-82).
pub const PART_RECORD_FORMAT: &str = "openforce.modpart.v1";
/// The record's suffix after the part name.
pub const PART_RECORD_SUFFIX: &str = ".json";
/// How often a running download re-checks the free space (MODREPO-01-111).
const SPACE_CHECK_BYTES: u64 = 64 * 1024 * 1024;
/// The cache blob's suffix.
pub const CACHE_BLOB_SUFFIX: &str = ".ofpak";
/// The partial download's suffix.
pub const CACHE_PART_SUFFIX: &str = ".part";

/// One progress report of a release download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub done: u64,
    pub total: u64,
}

/// What a finished download left in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Downloaded {
    /// `cache/<sha256>.ofpak`.
    pub path: PathBuf,
    /// Bytes that were already there when this call resumed.
    pub resumed_from: u64,
    /// The verified SHA-256.
    pub sha256: String,
}

/// The resume record of MODREPO-01-82.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartRecord {
    pub sha256: String,
    pub size: u64,
    pub url: String,
    pub etag: Option<String>,
    pub updated: Option<String>,
}

impl PartRecord {
    /// Parse a record (bounded to 4096 bytes, MODREPO-01-82).
    pub fn parse(bytes: &[u8]) -> Result<PartRecord, String> {
        if bytes.len() as u64 > PART_RECORD_MAX_BYTES {
            return Err(format!(
                "the part record is {} bytes; the maximum is {PART_RECORD_MAX_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "the part record must be an object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if format != PART_RECORD_FORMAT {
            return Err(format!(
                "the part record format is {format:?}; this build reads {PART_RECORD_FORMAT:?}"
            ));
        }
        let sha256 = object
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !text::is_sha256(&sha256) {
            return Err("the part record sha256 is not 64 lower-case hex digits".to_string());
        }
        let size = object
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| "the part record has no size".to_string())?;
        let url = object
            .get("url")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !text::is_repo_url(&url) {
            return Err("the part record url is not a repository URL".to_string());
        }
        let etag = object
            .get("etag")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let updated = object
            .get("updated")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        Ok(PartRecord {
            sha256,
            size,
            url,
            etag,
            updated,
        })
    }

    /// The record text.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": PART_RECORD_FORMAT,
            "sha256": self.sha256,
            "size": self.size,
            "url": self.url,
            "etag": self.etag,
            "updated": self.updated,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }
}

/// The free-space probe (MODREPO-01-111): the setup asks the cache volume before a
/// download and every 64 MiB. `None` means the platform could not tell, and the check is
/// skipped rather than guessing (the write itself still reports a full disk).
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut available: u64 = 0;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the pointers are valid
        // for the call's duration and the function only writes through them.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return Some(available);
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// The host of a URL, for naming a bad mirror.
pub fn host_of(url: &str) -> String {
    let after = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    sf_fetch::authority_of(after).to_string()
}

/// A mirror attempt's failure, with the host named.
fn mirror_error(url: &str, error: &FetchError) -> String {
    format!("{}: {error}", host_of(url))
}

/// The cache blob path for a release.
pub fn cache_blob(cache_dir: &Path, sha256: &str) -> PathBuf {
    cache_dir.join(format!("{sha256}{CACHE_BLOB_SUFFIX}"))
}

/// The part path for a release.
pub fn cache_part(cache_dir: &Path, sha256: &str) -> PathBuf {
    cache_dir.join(format!("{sha256}{CACHE_PART_SUFFIX}"))
}

/// The record path for a release.
pub fn cache_record(cache_dir: &Path, sha256: &str) -> PathBuf {
    cache_dir.join(format!("{sha256}{CACHE_PART_SUFFIX}{PART_RECORD_SUFFIX}"))
}

/// A cached, verified blob, when one is there.
fn existing_blob(cache_dir: &Path, release: &Release) -> Result<Option<PathBuf>, String> {
    let path = cache_blob(cache_dir, &release.sha256);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if meta.len() != release.size {
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot remove the stale {}: {e}", path.display()))?;
        return Ok(None);
    }
    if text::sha256_file(&path)? != release.sha256 {
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot remove the corrupt {}: {e}", path.display()))?;
        return Ok(None);
    }
    Ok(Some(path))
}

/// Read the resume record, if any; a record that disagrees with the release is deleted with
/// its part (MODREPO-01-82).
fn load_record(cache_dir: &Path, release: &Release) -> Result<Option<PartRecord>, String> {
    let record_path = cache_record(cache_dir, &release.sha256);
    let part_path = cache_part(cache_dir, &release.sha256);
    let bytes = match text::read_bounded(&record_path, PART_RECORD_MAX_BYTES)? {
        None => return Ok(None),
        Some(bytes) => bytes,
    };
    let record = match PartRecord::parse(&bytes) {
        Ok(record) => record,
        Err(_) => {
            remove_best_effort(&record_path);
            remove_best_effort(&part_path);
            return Ok(None);
        }
    };
    let part_len = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    if record.sha256 != release.sha256 || record.size != release.size || part_len > release.size {
        remove_best_effort(&record_path);
        remove_best_effort(&part_path);
        return Ok(None);
    }
    Ok(Some(record))
}

fn remove_best_effort(path: &Path) {
    let _ = std::fs::remove_file(path);
}

fn save_record(cache_dir: &Path, release: &Release, record: &PartRecord) -> Result<(), String> {
    sf_mod::txn::write_bytes_atomic(
        &cache_record(cache_dir, &release.sha256),
        record.to_json().as_bytes(),
    )
}

/// The free-space check (MODREPO-01-111): at least twice the remaining size.
fn check_space(cache_dir: &Path, remaining: u64) -> Result<(), String> {
    if let Some(free) = free_space(cache_dir) {
        if free < remaining.saturating_mul(2) {
            return Err(format!(
                "disk full: {free} bytes free on the cache volume, {remaining} still to write \
                 (MODREPO-01-111)"
            ));
        }
    }
    Ok(())
}

/// Download one release into the cache, trying its mirrors in order (MODREPO-01-109..-115).
/// `progress` is called after every chunk. On success the verified blob is at
/// `cache/<sha256>.ofpak` and the record is gone.
pub fn download_release(
    fetch: &dyn Fetch,
    release: &Release,
    cache_dir: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<Downloaded, String> {
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("cannot create {}: {e}", cache_dir.display()))?;
    if let Some(path) = existing_blob(cache_dir, release)? {
        return Ok(Downloaded {
            path,
            resumed_from: release.size,
            sha256: release.sha256.clone(),
        });
    }
    if release.parts.is_empty() {
        download_whole(fetch, release, cache_dir, cancel, progress)
    } else {
        download_parts(fetch, release, cache_dir, cancel, progress)
    }
}

fn download_whole(
    fetch: &dyn Fetch,
    release: &Release,
    cache_dir: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<Downloaded, String> {
    let part_path = cache_part(cache_dir, &release.sha256);
    let record = load_record(cache_dir, release)?;
    let etag = record.as_ref().and_then(|r| r.etag.clone());
    let resumed_from = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    check_space(cache_dir, release.size.saturating_sub(resumed_from))?;
    let expect = Expect::exact(release.size, &release.sha256);
    let mut failures: Vec<String> = Vec::new();
    for url in &release.urls {
        // The free-space check repeats every 64 MiB written (MODREPO-01-111): a low
        // disk cancels the transfer, keeps the part, and reports the disk-full error.
        let mut space_error: Option<String> = None;
        let mut last_check = resumed_from;
        let cancel_probe = cancel.clone();
        let result = fetch.download(
            url,
            &part_path,
            &expect,
            etag.as_deref(),
            cancel,
            &mut |p| {
                progress(DownloadProgress {
                    done: p.done,
                    total: p.total,
                });
                if p.done.saturating_sub(last_check) >= SPACE_CHECK_BYTES {
                    last_check = p.done;
                    if let Err(e) = check_space(cache_dir, release.size.saturating_sub(p.done)) {
                        space_error = Some(e);
                        cancel_probe.cancel();
                    }
                }
            },
        );
        if let Some(error) = space_error {
            return Err(error);
        }
        match result {
            Ok(outcome) => {
                remove_best_effort(&cache_record(cache_dir, &release.sha256));
                let final_path = cache_blob(cache_dir, &release.sha256);
                std::fs::rename(&outcome.dest, &final_path).map_err(|e| {
                    format!(
                        "cannot place the verified download at {}: {e}",
                        final_path.display()
                    )
                })?;
                return Ok(Downloaded {
                    path: final_path,
                    resumed_from: outcome.resumed_from,
                    sha256: outcome.sha256,
                });
            }
            Err(FetchError::Cancelled { .. }) => {
                // The part stays; its record lets the retry resume (MODREPO-01-114).
                if let Some(record) = &record {
                    save_record(cache_dir, release, record)?;
                }
                return Err("the download was stopped; the partial file is kept".to_string());
            }
            Err(error) => {
                let host = host_of(url);
                if let FetchError::HashMismatch { .. } = error {
                    // Corrupt bytes are never resumed: the part is already gone.
                    remove_best_effort(&cache_record(cache_dir, &release.sha256));
                    failures.push(format!("tampered download from {host} (MODREPO-01-113)"));
                } else {
                    // Keep the part and a record, so the next try resumes (MODREPO-01-109).
                    if part_path.is_file() {
                        save_record(
                            cache_dir,
                            release,
                            &PartRecord {
                                sha256: release.sha256.clone(),
                                size: release.size,
                                url: url.clone(),
                                etag: etag.clone(),
                                updated: None,
                            },
                        )?;
                    }
                    failures.push(mirror_error(url, &error));
                }
            }
        }
    }
    Err(format!(
        "no mirror delivered {} {}: {}",
        release.version,
        release.sha256,
        failures.join("; ")
    ))
}

fn download_parts(
    fetch: &dyn Fetch,
    release: &Release,
    cache_dir: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<Downloaded, String> {
    let part_path = cache_part(cache_dir, &release.sha256);
    check_space(cache_dir, release.size)?;
    let mut done_before: u64 = 0;
    let mut failures: Vec<String> = Vec::new();
    for (index, part) in release.parts.iter().enumerate() {
        let part_file = cache_dir.join(format!("{}.part{index:02}", release.sha256));
        let expect = Expect::exact(part.size, &part.sha256);
        let mut delivered = false;
        for url in &release.urls {
            let Some(part_url) = release.part_url(url, index) else {
                failures.push(format!("{url}: part {index} URL passes the length bound"));
                continue;
            };
            let mut space_error: Option<String> = None;
            let mut last_check = done_before;
            let cancel_probe = cancel.clone();
            let result = fetch.download(
                &part_url,
                &part_file,
                &expect,
                None,
                cancel,
                &mut |p: Progress| {
                    let done = done_before.saturating_add(p.done);
                    progress(DownloadProgress {
                        done,
                        total: release.size,
                    });
                    if done.saturating_sub(last_check) >= SPACE_CHECK_BYTES {
                        last_check = done;
                        if let Err(e) = check_space(cache_dir, release.size.saturating_sub(done)) {
                            space_error = Some(e);
                            cancel_probe.cancel();
                        }
                    }
                },
            );
            if let Some(error) = space_error {
                return Err(error);
            }
            match result {
                Ok(_) => {
                    delivered = true;
                    break;
                }
                Err(FetchError::Cancelled { .. }) => {
                    return Err("the download was stopped; the parts are kept".to_string());
                }
                Err(error) => failures.push(mirror_error(&part_url, &error)),
            }
        }
        if !delivered {
            return Err(format!(
                "no mirror delivered part {index} of {}: {}",
                release.version,
                failures.join("; ")
            ));
        }
        done_before = done_before.saturating_add(part.size);
    }
    // Join the verified parts and hash the whole before the rename (MODREPO-01-115).
    let mut writer = std::fs::File::create(&part_path)
        .map_err(|e| format!("cannot create {}: {e}", part_path.display()))?;
    for index in 0..release.parts.len() {
        let part_file = cache_dir.join(format!("{}.part{index:02}", release.sha256));
        let mut reader = std::fs::File::open(&part_file)
            .map_err(|e| format!("cannot read {}: {e}", part_file.display()))?;
        std::io::copy(&mut reader, &mut writer)
            .map_err(|e| format!("cannot join {}: {e}", part_file.display()))?;
    }
    writer
        .sync_all()
        .map_err(|e| format!("cannot sync {}: {e}", part_path.display()))?;
    drop(writer);
    let whole = text::sha256_file(&part_path)?;
    if whole != release.sha256 {
        remove_best_effort(&part_path);
        return Err(format!(
            "tampered download: the joined parts hash to {whole}, the index says {} \
             (MODREPO-01-113)",
            release.sha256
        ));
    }
    let final_path = cache_blob(cache_dir, &release.sha256);
    std::fs::rename(&part_path, &final_path).map_err(|e| {
        format!(
            "cannot place the verified download at {}: {e}",
            final_path.display()
        )
    })?;
    for index in 0..release.parts.len() {
        remove_best_effort(&cache_dir.join(format!("{}.part{index:02}", release.sha256)));
    }
    Ok(Downloaded {
        path: final_path,
        resumed_from: 0,
        sha256: release.sha256.clone(),
    })
}

/// Copy a verified cache blob into a staging file and check its SHA-256 again (the
/// transaction's `staged` step, MODREPO-01-87).
pub fn stage_blob(blob: &Path, staging: &Path, expected_sha256: &str) -> Result<(), String> {
    let mut reader =
        std::fs::File::open(blob).map_err(|e| format!("cannot read {}: {e}", blob.display()))?;
    let mut writer = std::fs::File::create(staging)
        .map_err(|e| format!("cannot write {}: {e}", staging.display()))?;
    std::io::copy(&mut reader, &mut writer)
        .map_err(|e| format!("cannot stage {}: {e}", blob.display()))?;
    writer
        .sync_all()
        .map_err(|e| format!("cannot sync {}: {e}", staging.display()))?;
    let actual = text::sha256_file(staging)?;
    if actual != expected_sha256 {
        remove_best_effort(staging);
        return Err(format!(
            "the staged blob hashes to {actual}, the plan says {expected_sha256}"
        ));
    }
    Ok(())
}

/// Read a whole small file (the bundle and profile helpers).
pub fn read_file(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    text::read_bounded(path, max)
}

/// Write a whole file atomically.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    sf_mod::txn::write_bytes_atomic(path, bytes)
}

/// Read exactly `len` bytes at the start of a file (the part record check).
pub fn read_prefix(path: &Path, len: u64) -> Result<Vec<u8>, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut out = vec![0u8; usize::try_from(len).unwrap_or(0)];
    file.read_exact(&mut out)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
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

    /// MODREPO-01-82: the record round-trips, is bounded, and a bad hash is refused.
    #[test]
    fn part_records_are_bounded() {
        let record = PartRecord {
            sha256: "a".repeat(64),
            size: 100,
            url: "https://example.invalid/x.ofpak".to_string(),
            etag: Some("\"e\"".to_string()),
            updated: Some("2026-12-19T10:00:00Z".to_string()),
        };
        assert_eq!(
            PartRecord::parse(record.to_json().as_bytes()).unwrap(),
            record
        );
        assert!(PartRecord::parse(&vec![b'x'; PART_RECORD_MAX_BYTES as usize + 1]).is_err());
        let bad = record.to_json().replace(&"a".repeat(64), "zz");
        assert!(PartRecord::parse(bad.as_bytes()).is_err());
    }

    /// The host of a URL is named for mirror errors.
    #[test]
    fn hosts_are_named() {
        assert_eq!(host_of("https://example.com:8443/x"), "example.com:8443");
        assert_eq!(host_of("http://127.0.0.1:9/x"), "127.0.0.1:9");
    }
}
