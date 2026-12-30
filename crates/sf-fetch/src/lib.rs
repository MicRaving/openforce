// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-fetch — the one HTTPS transport OpenForce's setup-side code uses (layer 0: no internal
//! dependencies, like `sf-install`). The mod browser (`sf-modrepo`, the setup programme)
//! drives it; the game (`apps/openforce`) never links it — `cargo xtask layers` refuses a
//! game dependency on this crate or any HTTP/TLS client (the offline gate).
//!
//! Surface, in the plan's terms (`target/briefs/modbrowser-plan.md` §3, §7.1, §7.2, §13):
//!
//! * [`Fetch::get`] — a bounded conditional GET (ETag in, 304 out), for the signed index
//!   and root documents.
//! * [`Fetch::download`] — a resumable download to a `.part` file under an [`Expect`]
//!   (size + SHA-256): `Range`/`If-Range` resume, a 200 restarts, corruption is detected by
//!   the rolling hash and the part deleted, excess size is refused mid-stream, cancellation
//!   keeps the part.
//! * [`Policy`] — https-only (loopback http only under the explicit test exception),
//!   15 s connect / 60 s stall timeouts, a clamped redirect budget, `HTTPS_PROXY` honoured.
//! * [`UreqFetch`] (feature `net`, the default) — blocking ureq/rustls, the setup updater's
//!   own stack and versions; no new TLS stack.
//! * [`testkit::LocalServer`] — the std-only fake mirror (loopback TCP, HTTP/1.1, Range
//!   support, drop/corrupt/ignore-range/429/5xx/redirect/drip/pause knobs) tests and
//!   fixtures run against. It is compiled in unconditionally so downstream test targets can
//!   use it without feature plumbing; it is a fixture, not a client.
//!
//! No panics on input (the workspace lints): every size is bounded before it is allocated,
//! every URL validated before a connection, every failure a [`FetchError`].

pub mod error;
pub mod fetch;
pub mod policy;
pub mod testkit;

#[cfg(feature = "net")]
mod ureq_fetch;

pub use error::{FetchError, Result};
pub use fetch::{CancelToken, DownloadOutcome, Fetch, GetOutcome, GetResponse};
pub use policy::{
    authority_of, is_loopback_host, parse_retry_after, split_host, Expect, Policy, Progress,
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_REDIRECTS, DEFAULT_READ_TIMEOUT, MAX_ETAG_BYTES,
    MAX_REDIRECTS_HARD, MAX_RETRY_AFTER, MAX_URL_BYTES,
};
#[cfg(feature = "net")]
pub use ureq_fetch::UreqFetch;

/// The User-Agent a client sends when its policy names none.
pub const DEFAULT_USER_AGENT: &str = concat!("OpenForce/", env!("CARGO_PKG_VERSION"));

/// SHA-256 of `bytes`, lower-case hex (the download outcome's form, for fixtures).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes).iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn https_is_allowed_and_plain_http_is_refused_before_any_connection() {
        let policy = Policy::default();
        assert!(policy
            .check_url("https://example.com/index/index.json")
            .is_ok());
        assert!(matches!(
            policy.check_url("http://127.0.0.1:9/x"),
            Err(FetchError::RefusedScheme { .. })
        ));
        assert!(matches!(
            policy.check_url("ftp://example.com/x"),
            Err(FetchError::RefusedScheme { .. })
        ));
    }

    #[test]
    fn loopback_http_needs_the_test_exception_and_a_loopback_host() {
        let test = Policy::loopback_test();
        for url in [
            "http://127.0.0.1:8080/x.ofpak",
            "http://127.1.2.3/x",
            "http://[::1]:8080/x",
            "http://localhost/x",
        ] {
            assert!(test.check_url(url).is_ok(), "{url}");
        }
        for url in ["http://example.com/x", "http://192.168.1.1/x"] {
            assert!(
                matches!(test.check_url(url), Err(FetchError::RefusedScheme { .. })),
                "{url}"
            );
        }
    }

    #[test]
    fn malformed_urls_are_refused() {
        let policy = Policy::default();
        for url in [
            "",
            "example.com/x",
            "https:///x",
            "https://user@example.com/x",
            "https://example.com:99999/x",
            "https://example.com:ab/x",
            "https://exa mple.com/x",
            "/relative",
        ] {
            assert!(
                matches!(policy.check_url(url), Err(FetchError::InvalidUrl { .. })),
                "{url:?}"
            );
        }
        let too_long = format!("https://example.com/{}", "a".repeat(2100));
        assert!(matches!(
            policy.check_url(&too_long),
            Err(FetchError::InvalidUrl { .. })
        ));
    }

    #[test]
    fn retry_after_is_seconds_capped() {
        assert_eq!(
            parse_retry_after(Some("12")),
            Some(std::time::Duration::from_secs(12))
        );
        assert_eq!(parse_retry_after(Some("3600")), Some(MAX_RETRY_AFTER));
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            None
        );
        assert_eq!(parse_retry_after(None), None);
    }

    #[test]
    fn expectations_validate_the_hash_form() {
        assert_eq!(
            Expect::exact(3, &"AB".repeat(32))
                .validated_sha256()
                .unwrap(),
            Some("ab".repeat(32))
        );
        assert!(Expect::exact(3, "xyz").validated_sha256().is_err());
        assert!(Expect::size_only(3).validated_sha256().unwrap().is_none());
    }

    #[test]
    fn cancel_token_starts_unset() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        let clone = token.clone();
        clone.cancel();
        assert!(token.is_cancelled());
    }
}
