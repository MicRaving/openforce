// SPDX-License-Identifier: GPL-3.0-or-later
//! The real client: blocking HTTPS through `ureq` with rustls (the setup updater's own
//! stack, `apps/openforce-setup`'s `update.rs`), driven by a [`Policy`].
//!
//! Redirects are followed by hand (the agent's own following is off) so every hop is
//! re-checked against the https-only policy: a mirror cannot downgrade a download to plain
//! http, or bounce it somewhere the policy refuses. Downloads stream to the `.part` file in
//! 64 KiB chunks with a rolling SHA-256, resume with `Range`, and never write a chunk that
//! would cross the expected size.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::FetchError;
use crate::fetch::{CancelToken, DownloadOutcome, Fetch, GetOutcome, GetResponse};
use crate::policy::{
    authority_of, parse_retry_after, Expect, Policy, Progress, DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_READ_TIMEOUT,
};

/// Chunk size for streaming bodies to disk / hashing.
const CHUNK: usize = 64 * 1024;

/// The real network client. Cheap to clone (the agent is shared); share one by reference
/// across worker threads.
#[derive(Clone, Debug)]
pub struct UreqFetch {
    policy: Policy,
    agent: ureq::Agent,
}

impl UreqFetch {
    /// A client under the default policy (https only, 15 s connect / 60 s stall, five
    /// redirects, `HTTPS_PROXY` honoured).
    pub fn new() -> UreqFetch {
        UreqFetch::with_policy(Policy::default())
    }

    /// A client under `policy`.
    pub fn with_policy(policy: Policy) -> UreqFetch {
        let agent = build_agent(&policy);
        UreqFetch { policy, agent }
    }

    /// The policy this client runs under.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// One GET, following redirects by hand. `headers` ride along on every hop (a `Range`
    /// resume must survive a redirect to the file's real host).
    fn call(&self, url: &str, headers: &[(String, String)]) -> Result<CallOutcome, FetchError> {
        self.policy.check_url(url)?;
        let mut current = url.to_string();
        let mut followed = 0usize;
        loop {
            let mut request = self.agent.get(&current);
            for (name, value) in headers {
                request = request.set(name, value);
            }
            match request.call() {
                Ok(response) => {
                    let status = response.status();
                    if is_redirect(status) {
                        let location = response.header("Location").map(str::to_string);
                        if followed >= self.policy.redirect_budget() {
                            return Err(FetchError::TooManyRedirects {
                                url: url.to_string(),
                            });
                        }
                        let Some(location) = location else {
                            return Err(FetchError::MissingLocation {
                                url: current,
                                status,
                            });
                        };
                        current = resolve_redirect(&current, &location)?;
                        self.policy.check_url(&current)?;
                        followed += 1;
                        continue;
                    }
                    return Ok(CallOutcome {
                        response,
                        final_url: current,
                    });
                }
                Err(ureq::Error::Status(code, response)) => {
                    let retry_after = parse_retry_after(response.header("Retry-After"));
                    if code == 429 {
                        return Err(FetchError::RateLimited {
                            url: current,
                            retry_after,
                        });
                    }
                    return Err(FetchError::Status {
                        url: current,
                        status: code,
                        retry_after,
                    });
                }
                Err(ureq::Error::Transport(transport)) => {
                    return Err(FetchError::Transport {
                        url: current,
                        message: transport.to_string(),
                    });
                }
            }
        }
    }
}

impl Default for UreqFetch {
    fn default() -> Self {
        UreqFetch::new()
    }
}

/// A response that survived the redirect loop, with the URL it finally came from.
struct CallOutcome {
    response: ureq::Response,
    final_url: String,
}

fn build_agent(policy: &Policy) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(nonzero(policy.connect_timeout, DEFAULT_CONNECT_TIMEOUT))
        .timeout_read(nonzero(policy.read_timeout, DEFAULT_READ_TIMEOUT))
        .redirects(0)
        .user_agent(policy.user_agent())
        .try_proxy_from_env(policy.honour_proxy_env);
    if !policy.allow_loopback_http {
        // Belt and braces under the policy's own check: ureq itself refuses plain http and
        // https->http downgrades.
        builder = builder.https_only(true);
    }
    builder.build()
}

fn nonzero(value: Duration, fallback: Duration) -> Duration {
    if value.is_zero() {
        fallback
    } else {
        value
    }
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Resolve a `Location` against the URL that produced it: absolute as-is, scheme-relative,
/// root-relative, query-only, or relative to the current path's folder. The result is
/// bounded and scheme-checked by the caller.
fn resolve_redirect(base: &str, location: &str) -> Result<String, FetchError> {
    let invalid = |reason: &str| FetchError::InvalidResponse {
        url: base.to_string(),
        reason: reason.to_string(),
    };
    let location = location.trim();
    // A fragment is never sent to a server.
    let location = location.split('#').next().unwrap_or("");
    if location.is_empty() {
        return Err(invalid("redirect to an empty Location"));
    }
    if location.contains("://") {
        return Ok(location.to_string());
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(invalid("redirect from a URL without a scheme"));
    };
    let authority = authority_of(rest);
    if let Some(after) = location.strip_prefix("//") {
        return Ok(format!("{scheme}://{after}"));
    }
    if location.starts_with('/') {
        return Ok(format!("{scheme}://{authority}{location}"));
    }
    if let Some(query) = location.strip_prefix('?') {
        let stem_end = base.find(['?', '#']).unwrap_or(base.len());
        let stem = base.get(..stem_end).unwrap_or(base);
        return Ok(format!("{stem}?{query}"));
    }
    // Relative to the folder of the current path (everything after the authority, up to and
    // including its last '/').
    let after_authority_len = "://".len() + authority.len();
    let path = base.get(after_authority_len..).unwrap_or("");
    let folder_end = path.rfind('/').map(|i| i + 1).unwrap_or(0);
    let folder = path.get(..folder_end).unwrap_or("");
    if folder.is_empty() {
        Ok(format!("{scheme}://{authority}/{location}"))
    } else {
        Ok(format!("{scheme}://{authority}{folder}{location}"))
    }
}

/// Check an ETag a caller hands back to us before it goes on the wire.
fn check_etag(etag: Option<&str>) -> Result<Option<String>, FetchError> {
    match etag {
        None => Ok(None),
        Some(text) => {
            if text.len() > crate::policy::MAX_ETAG_BYTES {
                return Err(FetchError::InvalidRequest {
                    reason: "ETag over the 1024-byte bound".to_string(),
                });
            }
            Ok(Some(text.to_string()))
        }
    }
}

impl Fetch for UreqFetch {
    fn get(&self, url: &str, etag: Option<&str>, max_bytes: u64) -> Result<GetOutcome, FetchError> {
        self.policy.check_url(url)?;
        let etag = check_etag(etag)?;
        let mut headers = Vec::new();
        if let Some(etag) = etag.as_deref() {
            headers.push(("If-None-Match".to_string(), etag.to_string()));
        }
        let CallOutcome {
            response,
            final_url,
        } = self.call(url, &headers)?;
        let status = response.status();
        let response_etag = response.header("ETag").map(str::to_string);
        if status == 304 {
            return Ok(GetOutcome::NotModified {
                etag: response_etag,
            });
        }
        if !(200..300).contains(&status) {
            return Err(FetchError::Status {
                url: final_url,
                status,
                retry_after: parse_retry_after(response.header("Retry-After")),
            });
        }
        if let Some(declared) = content_length(&response) {
            if declared > max_bytes {
                return Err(FetchError::TooLarge {
                    url: final_url,
                    limit: max_bytes,
                });
            }
        }
        let mut reader = response.into_reader();
        let mut body: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = reader.read(&mut buf).map_err(|e| FetchError::Transport {
                url: final_url.clone(),
                message: e.to_string(),
            })?;
            if n == 0 {
                break;
            }
            let chunk = buf.get(..n).unwrap_or(&[]);
            let total = (body.len() as u64)
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| FetchError::TooLarge {
                    url: final_url.clone(),
                    limit: max_bytes,
                })?;
            if total > max_bytes {
                return Err(FetchError::TooLarge {
                    url: final_url,
                    limit: max_bytes,
                });
            }
            body.extend_from_slice(chunk);
        }
        Ok(GetOutcome::Downloaded(GetResponse {
            body,
            etag: response_etag,
            final_url,
        }))
    }

    fn download(
        &self,
        url: &str,
        dest: &Path,
        expect: &Expect,
        etag: Option<&str>,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<DownloadOutcome, FetchError> {
        self.policy.check_url(url)?;
        let expected_sha = expect.validated_sha256()?;
        let etag = check_etag(etag)?;
        let url_for_errors = url.to_string();
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| io_error(parent, &e))?;
            }
        }
        if cancel.is_cancelled() {
            return Err(FetchError::Cancelled {
                url: url_for_errors,
            });
        }
        let mut offset = existing_len(dest)?;
        let mut restarted = false;
        if offset > 0 {
            if let Some(size) = expect.size {
                if offset > size {
                    // Longer than the expected file: it cannot be a prefix of it.
                    remove_part(dest);
                    offset = 0;
                    restarted = true;
                } else if offset == size {
                    // Complete on disk already: prove it without the network, or restart.
                    let hex = hash_file(dest)?;
                    if expected_sha.is_none() || expected_sha.as_deref() == Some(hex.as_str()) {
                        return Ok(DownloadOutcome {
                            dest: dest.to_path_buf(),
                            total_bytes: offset,
                            resumed_from: offset,
                            restarted: false,
                            sha256: hex,
                            etag: None,
                        });
                    }
                    remove_part(dest);
                    offset = 0;
                    restarted = true;
                }
            }
        }

        let mut fresh_retry_used = false;
        loop {
            let mut headers = Vec::new();
            if offset > 0 {
                headers.push(("Range".to_string(), format!("bytes={offset}-")));
                if let Some(etag) = etag.as_deref() {
                    headers.push(("If-Range".to_string(), etag.to_string()));
                }
            }
            let outcome = match self.call(url, &headers) {
                Ok(outcome) => outcome,
                Err(FetchError::Status { status: 416, .. }) if offset > 0 && !fresh_retry_used => {
                    // The server cannot serve from our offset (the file changed under a new
                    // ETag-less mirror, most likely): drop the part and ask for it whole,
                    // once.
                    fresh_retry_used = true;
                    remove_part(dest);
                    offset = 0;
                    restarted = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            return self.finish_download(
                outcome,
                dest,
                expect,
                expected_sha.as_deref(),
                offset,
                restarted,
                cancel,
                progress,
            );
        }
    }
}

impl UreqFetch {
    /// Stream one response body into the `.part`, from `offset` bytes already there.
    #[allow(clippy::too_many_arguments)]
    fn finish_download(
        &self,
        outcome: CallOutcome,
        dest: &Path,
        expect: &Expect,
        expected_sha: Option<&str>,
        offset: u64,
        restarted_before: bool,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<DownloadOutcome, FetchError> {
        let CallOutcome {
            response,
            final_url,
        } = outcome;
        let status = response.status();
        let response_etag = response.header("ETag").map(str::to_string);
        let declared = content_length(&response);
        let size_cap = effective_cap(expect.size, self.policy.max_download_bytes);

        // Open the part in the mode the status dictates, with the hasher primed with any
        // resumed prefix. `None` for a status we do not stream.
        let mut restarted = restarted_before;
        let (mut file, mut hasher, segment_start): (std::fs::File, Sha256, u64) = match status {
            200..=299 => {
                if status == 206 {
                    let start = parse_content_range_start(response.header("Content-Range"));
                    match start {
                        Some(start) if start != offset => {
                            return Err(FetchError::InvalidResponse {
                                url: final_url,
                                reason: format!("206 starts at {start}, resume asked for {offset}"),
                            });
                        }
                        _ => {}
                    }
                    let hasher = hash_prefix(dest, offset)?;
                    let file = std::fs::OpenOptions::new()
                        .append(true)
                        .open(dest)
                        .map_err(|e| io_error(dest, &e))?;
                    (file, hasher, offset)
                } else {
                    restarted = offset > 0 || restarted;
                    let file = std::fs::File::create(dest).map_err(|e| io_error(dest, &e))?;
                    (file, Sha256::new(), 0)
                }
            }
            _ => {
                return Err(FetchError::Status {
                    url: final_url,
                    status,
                    retry_after: parse_retry_after(response.header("Retry-After")),
                });
            }
        };

        let stream_url = final_url.clone();
        let mut reader = response.into_reader();
        let mut buf = vec![0u8; CHUNK];
        let mut done = segment_start;
        let mut segment_read: u64 = 0;
        let stream_result: Result<(), FetchError> = (|| {
            loop {
                if cancel.is_cancelled() {
                    return Err(FetchError::Cancelled {
                        url: stream_url.clone(),
                    });
                }
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = buf.get(..n).unwrap_or(&[]).to_vec();
                        let chunk_len = chunk.len() as u64;
                        let new_done = done.checked_add(chunk_len).ok_or_else(|| {
                            FetchError::SizeMismatch {
                                url: stream_url.clone(),
                                expected: size_cap.unwrap_or(u64::MAX),
                                actual: u64::MAX,
                            }
                        })?;
                        if let Some(cap) = size_cap {
                            if new_done > cap {
                                return Err(FetchError::SizeMismatch {
                                    url: stream_url.clone(),
                                    expected: cap,
                                    actual: new_done,
                                });
                            }
                        }
                        file.write_all(&chunk).map_err(|e| io_error(dest, &e))?;
                        hasher.update(&chunk);
                        done = new_done;
                        segment_read = segment_read.saturating_add(chunk_len);
                        let total = expect
                            .size
                            .or_else(|| declared.and_then(|d| segment_start.checked_add(d)))
                            .unwrap_or(done);
                        progress(Progress { done, total });
                    }
                    Err(_e) => {
                        return Err(FetchError::Incomplete {
                            url: stream_url.clone(),
                            received: done,
                            expected: expect
                                .size
                                .or_else(|| declared.and_then(|d| segment_start.checked_add(d))),
                        });
                    }
                }
            }
            Ok(())
        })();
        let _ = file.flush();
        drop(file);
        drop(reader);
        stream_result?;

        if let Some(declared) = declared {
            if segment_read != declared {
                return Err(FetchError::Incomplete {
                    url: final_url,
                    received: done,
                    expected: declared.checked_add(segment_start).or(expect.size),
                });
            }
        }
        if let Some(size) = expect.size {
            if done != size {
                return Err(FetchError::Incomplete {
                    url: final_url,
                    received: done,
                    expected: Some(size),
                });
            }
        }
        let actual_sha = hex_of(hasher.finalize());
        if let Some(expected) = expected_sha {
            if actual_sha != expected {
                remove_part(dest);
                return Err(FetchError::HashMismatch {
                    url: final_url,
                    expected: expected.to_string(),
                    actual: actual_sha,
                });
            }
        }
        Ok(DownloadOutcome {
            dest: dest.to_path_buf(),
            total_bytes: done,
            resumed_from: segment_start,
            restarted,
            sha256: actual_sha,
            etag: response_etag,
        })
    }
}

/// The byte cap for one download: the caller's expectation, narrowed by the policy's.
fn effective_cap(expected: Option<u64>, policy_cap: Option<u64>) -> Option<u64> {
    match (expected, policy_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn content_length(response: &ureq::Response) -> Option<u64> {
    response.header("Content-Length")?.trim().parse().ok()
}

/// The start offset of a `Content-Range: bytes <start>-<end>/<total>` header.
fn parse_content_range_start(value: Option<&str>) -> Option<u64> {
    let value = value?.trim();
    let range = value.strip_prefix("bytes ")?;
    let (start, _) = range.split_once('-')?;
    start.trim().parse().ok()
}

fn existing_len(dest: &Path) -> Result<u64, FetchError> {
    match std::fs::metadata(dest) {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(io_error(dest, &e)),
    }
}

fn remove_part(dest: &Path) {
    let _ = std::fs::remove_file(dest);
}

fn io_error(path: &Path, e: &std::io::Error) -> FetchError {
    FetchError::Io {
        path: path.to_path_buf(),
        message: e.to_string(),
    }
}

/// SHA-256 (lower-case hex) of a whole file, streamed.
fn hash_file(path: &Path) -> Result<String, FetchError> {
    let mut file = std::fs::File::open(path).map_err(|e| io_error(path, &e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buf).map_err(|e| io_error(path, &e))?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or(&[]));
    }
    Ok(hex_of(hasher.finalize()))
}

/// A hasher primed with the first `offset` bytes of `path` (the resumed prefix).
fn hash_prefix(path: &Path, offset: u64) -> Result<Sha256, FetchError> {
    let mut hasher = Sha256::new();
    if offset == 0 {
        return Ok(hasher);
    }
    let mut file = std::fs::File::open(path).map_err(|e| io_error(path, &e))?;
    let mut remaining = offset;
    let mut buf = vec![0u8; CHUNK];
    while remaining > 0 {
        let want = remaining.min(CHUNK as u64) as usize;
        let slice = buf.get_mut(..want).ok_or_else(|| FetchError::Io {
            path: path.to_path_buf(),
            message: "internal chunk bound".to_string(),
        })?;
        let n = file.read(slice).map_err(|e| io_error(path, &e))?;
        if n == 0 {
            return Err(FetchError::Incomplete {
                url: path.display().to_string(),
                received: offset - remaining,
                expected: Some(offset),
            });
        }
        hasher.update(slice.get(..n).unwrap_or(&[]));
        remaining -= n as u64;
    }
    Ok(hasher)
}

fn hex_of(digest: sha2::digest::Output<Sha256>) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
