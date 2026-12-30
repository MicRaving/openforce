// SPDX-License-Identifier: GPL-3.0-or-later
//! What a fetch can refuse, as values (never a panic: every failure on untrusted input - a
//! hostile mirror, a truncated body, a redirect loop - is one of these).

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// A fetch failure. The URL (or the host is named in it) rides along so a caller falling back
/// to another mirror can say *which* host served bad bytes, was rate-limited, or stalled.
#[derive(Debug)]
pub enum FetchError {
    /// The URL is not a bounded absolute http(s) URL (too long, relative, userinfo, a bad
    /// port, control characters, ...).
    InvalidUrl { url: String, reason: String },
    /// The scheme is not allowed by the policy: plain `http://` outside the loopback test
    /// exception, or any other scheme. Refused before any connection is made.
    RefusedScheme { url: String },
    /// The caller's expectation is malformed (a SHA-256 that is not 64 hex characters).
    InvalidExpect { reason: String },
    /// A request parameter out of bounds (an ETag far longer than any server sends).
    InvalidRequest { reason: String },
    /// The body grew past the caller's byte limit; nothing past the limit was read into
    /// memory (for `get`) or written whole (for `download`).
    TooLarge { url: String, limit: u64 },
    /// The server answered a status the caller does not handle (4xx/5xx, or a stray 3xx).
    Status {
        url: String,
        status: u16,
        retry_after: Option<Duration>,
    },
    /// HTTP 429. `retry_after` is the server's `Retry-After` in seconds, capped (see
    /// `crate::parse_retry_after`), so a caller honouring it never hammers a mirror.
    RateLimited {
        url: String,
        retry_after: Option<Duration>,
    },
    /// More redirects than the policy allows.
    TooManyRedirects { url: String },
    /// A redirect status with no `Location` to follow.
    MissingLocation { url: String, status: u16 },
    /// The response is not the HTTP the request asked for (a `206` whose `Content-Range`
    /// does not start where the resume asked, a body that disagrees with its headers).
    InvalidResponse { url: String, reason: String },
    /// The body ended early: the connection dropped, or it is shorter than the size the
    /// caller expects. For a download the `.part` file is kept, so the next call resumes.
    Incomplete {
        url: String,
        received: u64,
        expected: Option<u64>,
    },
    /// The body is not the size the caller expects (it is longer, so it cannot be the file
    /// the index named).
    SizeMismatch {
        url: String,
        expected: u64,
        actual: u64,
    },
    /// The downloaded bytes do not hash to the expected SHA-256. The `.part` file is deleted
    /// by the download that reports this: corrupt bytes must never be resumed into.
    HashMismatch {
        url: String,
        expected: String,
        actual: String,
    },
    /// The caller cancelled (the token was set between chunks). The `.part` file is kept.
    Cancelled { url: String },
    /// The transport failed before a usable response (DNS, connect, TLS, a reset while
    /// reading headers).
    Transport { url: String, message: String },
    /// A local file operation failed (the `.part` file, its folder).
    Io { path: PathBuf, message: String },
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::InvalidUrl { url, reason } => write!(f, "invalid URL {url}: {reason}"),
            FetchError::RefusedScheme { url } => {
                write!(f, "{url}: refused (https only; http is allowed only to loopback under a test policy)")
            }
            FetchError::InvalidExpect { reason } => write!(f, "invalid expectation: {reason}"),
            FetchError::InvalidRequest { reason } => write!(f, "invalid request: {reason}"),
            FetchError::TooLarge { url, limit } => {
                write!(f, "{url}: body over the {limit}-byte limit")
            }
            FetchError::Status {
                url,
                status,
                retry_after,
            } => match retry_after {
                Some(after) => write!(f, "{url}: HTTP {status} (retry after {}s)", after.as_secs()),
                None => write!(f, "{url}: HTTP {status}"),
            },
            FetchError::RateLimited { url, retry_after } => match retry_after {
                Some(after) => write!(f, "{url}: rate limited (retry after {}s)", after.as_secs()),
                None => write!(f, "{url}: rate limited (HTTP 429)"),
            },
            FetchError::TooManyRedirects { url } => write!(f, "{url}: too many redirects"),
            FetchError::MissingLocation { url, status } => {
                write!(f, "{url}: HTTP {status} without a Location")
            }
            FetchError::InvalidResponse { url, reason } => write!(f, "{url}: {reason}"),
            FetchError::Incomplete {
                url,
                received,
                expected,
            } => match expected {
                Some(expected) => write!(f, "{url}: {received} of {expected} bytes arrived"),
                None => write!(f, "{url}: body ended after {received} bytes"),
            },
            FetchError::SizeMismatch {
                url,
                expected,
                actual,
            } => write!(f, "{url}: {actual} bytes, expected {expected}"),
            FetchError::HashMismatch {
                url,
                expected,
                actual,
            } => write!(f, "{url}: SHA-256 {actual}, expected {expected}"),
            FetchError::Cancelled { url } => write!(f, "{url}: cancelled"),
            FetchError::Transport { url, message } => write!(f, "{url}: {message}"),
            FetchError::Io { path, message } => write!(f, "{}: {message}", path.display()),
        }
    }
}

impl std::error::Error for FetchError {}

/// Shorthand used across the crate.
pub type Result<T> = std::result::Result<T, FetchError>;
