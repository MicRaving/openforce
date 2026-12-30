// SPDX-License-Identifier: GPL-3.0-or-later
//! The fetch policy: which URLs may be asked for, how long a connection may take, and how
//! much redirect chasing is allowed. Every bound here is a hard cap, whatever a server (or a
//! hostile index document naming URLs) asks for.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use crate::error::FetchError;

/// The longest URL a fetch will ask for (the mod index's own per-URL bound).
pub const MAX_URL_BYTES: usize = 2048;
/// The longest ETag honoured on its way back out (a server's is a few dozen bytes).
pub const MAX_ETAG_BYTES: usize = 1024;
/// The most redirects a policy may ever follow, however it is configured (the refresh flow
/// allows five; ten is the ceiling, not a suggestion).
pub const MAX_REDIRECTS_HARD: usize = 10;
/// The cap on a `Retry-After` the client will act on: a mirror asking for longer is treated
/// as "not now", and the caller falls back instead of sleeping through it.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// Default connect timeout (the refresh flow's 15 s).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Default read timeout - also the stall bound: no chunk for this long means the peer is
/// stalled and the read fails (the refresh flow's 60 s).
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Default redirect budget.
pub const DEFAULT_MAX_REDIRECTS: usize = 5;

/// How fetches behave: timeouts, redirect budget, the https-only rule, identity.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    /// Connect timeout; zero means the default.
    pub connect_timeout: Duration,
    /// Read (stall) timeout; zero means the default.
    pub read_timeout: Duration,
    /// Redirects followed per request (clamped to [`MAX_REDIRECTS_HARD`]).
    pub max_redirects: usize,
    /// Allow `http://` to a loopback host (127.0.0.0/8, `::1`, `localhost`). This is the
    /// test-only exception the local fake server needs; production policies leave it off,
    /// and every redirect hop is re-checked against it.
    pub allow_loopback_http: bool,
    /// Honour `HTTPS_PROXY`/`HTTP_PROXY`/`NO_PROXY` from the environment (ureq's own proxy
    /// handling; the plan's privacy section). Test policies turn it off so a developer's
    /// proxy can never reroute a loopback fixture.
    pub honour_proxy_env: bool,
    /// The `User-Agent` sent. Empty means [`crate::DEFAULT_USER_AGENT`].
    pub user_agent: String,
    /// An overall byte ceiling for one download on top of the caller's expectation, when the
    /// caller sets one. `None` is unbounded (the expectation's size is then the bound).
    pub max_download_bytes: Option<u64>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            allow_loopback_http: false,
            honour_proxy_env: true,
            user_agent: String::new(),
            max_download_bytes: None,
        }
    }
}

impl Policy {
    /// This policy, with the loopback-http test exception on (and proxy honouring off, so a
    /// fixture on 127.0.0.1 is never sent through a developer proxy).
    pub fn loopback_test() -> Policy {
        Policy {
            allow_loopback_http: true,
            honour_proxy_env: false,
            ..Policy::default()
        }
    }

    /// The redirect budget actually used (the policy value, clamped).
    pub fn redirect_budget(&self) -> usize {
        self.max_redirects.min(MAX_REDIRECTS_HARD)
    }

    /// The User-Agent actually sent.
    pub fn user_agent(&self) -> &str {
        if self.user_agent.trim().is_empty() {
            crate::DEFAULT_USER_AGENT
        } else {
            self.user_agent.trim()
        }
    }

    /// Check one URL against the policy, before any connection: bounded, absolute, no
    /// userinfo, a sane port, and https (or loopback http under the test exception).
    pub fn check_url(&self, url: &str) -> Result<(), FetchError> {
        let invalid = |reason: &str| FetchError::InvalidUrl {
            url: url.to_string(),
            reason: reason.to_string(),
        };
        if url.is_empty() {
            return Err(invalid("empty URL"));
        }
        if url.len() > MAX_URL_BYTES {
            return Err(invalid("URL over the 2048-byte bound"));
        }
        if url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
            return Err(invalid("URL contains whitespace or control characters"));
        }
        let Some((scheme, rest)) = url.split_once("://") else {
            return Err(invalid("not an absolute URL"));
        };
        if scheme.is_empty() {
            return Err(invalid("missing scheme"));
        }
        let authority = authority_of(rest);
        if authority.is_empty() {
            return Err(invalid("missing host"));
        }
        if authority.contains('@') {
            return Err(invalid("userinfo in a URL is refused"));
        }
        let (host, port) = split_host(authority).ok_or_else(|| invalid("unparsable host"))?;
        if host.is_empty() {
            return Err(invalid("missing host"));
        }
        if let Some(port) = port {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid("bad port"));
            }
            if port.parse::<u16>().is_err() {
                return Err(invalid("port out of range"));
            }
        }
        if scheme.eq_ignore_ascii_case("https") {
            return Ok(());
        }
        if scheme.eq_ignore_ascii_case("http") && self.allow_loopback_http && is_loopback_host(host)
        {
            return Ok(());
        }
        Err(FetchError::RefusedScheme {
            url: url.to_string(),
        })
    }
}

/// The authority (host[:port]) at the start of the text after `://`.
pub fn authority_of(after_scheme: &str) -> &str {
    let end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    after_scheme.get(..end).unwrap_or("")
}

/// Split an authority into (host, port text). `None` for a malformed bracketed host.
pub fn split_host(authority: &str) -> Option<(&str, Option<&str>)> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, rest) = bracketed.split_once(']')?;
        let port = match rest.strip_prefix(':') {
            Some(port) => Some(port),
            None if rest.is_empty() => None,
            None => return None,
        };
        return Some((host, port));
    }
    match authority.split_once(':') {
        // A second colon in a bare authority is an unbracketed IPv6 (or junk): keep it in
        // the port text so the digit check refuses it.
        Some((host, port)) => Some((host, Some(port))),
        None => Some((authority, None)),
    }
}

/// Whether a host is loopback: `localhost`, 127.0.0.0/8, or `::1`.
pub fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        || host.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback())
}

/// Parse a `Retry-After` header value (delta-seconds only; an HTTP date is `None`), capped
/// at [`MAX_RETRY_AFTER`] so a hostile or broken mirror cannot park the caller.
pub fn parse_retry_after(value: Option<&str>) -> Option<Duration> {
    let secs: u64 = value?.trim().parse().ok()?;
    Some(Duration::from_secs(secs).min(MAX_RETRY_AFTER))
}

/// What the caller knows a download must be: its size and/or its SHA-256, from the index.
/// Both are checked; a download that cannot prove what it was told to fetch is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expect {
    /// The exact size in bytes, when the index lists one.
    pub size: Option<u64>,
    /// The expected SHA-256 as 64 hex characters, when the index lists one.
    pub sha256: Option<String>,
}

impl Expect {
    /// Expect exactly `size` bytes hashing to `sha256` (hex, either case).
    pub fn exact(size: u64, sha256: &str) -> Expect {
        Expect {
            size: Some(size),
            sha256: Some(sha256.to_string()),
        }
    }

    /// Expect exactly `size` bytes, unchecked hash.
    pub fn size_only(size: u64) -> Expect {
        Expect {
            size: Some(size),
            sha256: None,
        }
    }

    /// The expected SHA-256, normalised to lower case, after checking it is 64 hex chars.
    pub fn validated_sha256(&self) -> Result<Option<String>, FetchError> {
        match self.sha256.as_deref() {
            None => Ok(None),
            Some(text) => {
                if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(FetchError::InvalidExpect {
                        reason: "SHA-256 expectation is not 64 hex characters".to_string(),
                    });
                }
                Ok(Some(text.to_ascii_lowercase()))
            }
        }
    }
}

/// One progress report from a download: bytes in the `.part` file so far, and the total
/// expected (the expectation's size when known, else the response's declared length, else
/// the bytes so far). Reported after every chunk written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}
