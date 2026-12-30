// SPDX-License-Identifier: GPL-3.0-or-later
//! The validation primitives every parser in this crate shares, one function per rule of
//! `docs/spec/MOD-REPO.md` section 1 and 3.1.
//!
//! All of it is **ours** (the original game has no mod repository). The bounds are checked
//! before a value is built or indexed (MODREPO-01-159); every helper returns a verdict
//! (`bool` / `Option`) instead of panicking, so a hostile document can only be refused.

use crate::limits::{MAX_ID_BYTES, MAX_URL_BYTES, MAX_VERSION_BYTES};
use sf_mod::{is_plain_id, ModVersion};
use sha2::{Digest, Sha256};
use std::path::Path;

/// A calendar date, `YYYY-MM-DD` (MODREPO-01-23): the unit of `expires`, `published` and
/// `yanked` and of every expiry comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    /// Parse a strict `YYYY-MM-DD` (ASCII digits, separators, a calendar-valid day,
    /// MODREPO-01-23).
    pub fn parse(text: &str) -> Option<Date> {
        if text.len() != 10 {
            return None;
        }
        let bytes = text.as_bytes();
        if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
            return None;
        }
        let digits = |range: std::ops::Range<usize>| -> Option<u32> {
            let slice = text.get(range)?;
            if slice.is_empty() || !slice.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            slice.parse().ok()
        };
        let year = digits(0..4)? as i32;
        let month = digits(5..7)?;
        let day = digits(8..10)?;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        Some(Date { year, month, day })
    }

    /// The date as `YYYY-MM-DD`.
    pub fn to_text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Today in UTC (the clock no real machine reports backwards; a clock before the epoch
    /// reads as 1970-01-01).
    pub fn today() -> Date {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Date::from_unix(secs)
    }

    /// The UTC date of a unix timestamp (seconds).
    pub fn from_unix(secs: u64) -> Date {
        let days = (secs / 86_400) as i64;
        let (year, month, day) = civil_from_days(days);
        Date { year, month, day }
    }

    /// Midnight UTC of this date, in unix seconds.
    pub fn to_unix(self) -> u64 {
        let days = days_from_civil(self.year, self.month, self.day);
        (days.max(0) as u64).saturating_mul(86_400)
    }

    /// Whether this date lies before `today` (an expired document, MODREPO-01-15, -22).
    pub fn is_before(self, today: Date) -> bool {
        self < today
    }
}

/// Whether `year` is a leap year (Gregorian).
fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// The number of days of `month` in `year`, or 0 for a month outside 1..=12.
fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm; no panics on any input).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of days since 1970-01-01 (the inverse of [`days_from_civil`]).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((if m <= 2 { y + 1 } else { y }) as i32, m as u32, d as u32)
}

/// Parse a strict RFC 3339 UTC timestamp `YYYY-MM-DDTHH:MM:SSZ` (MODREPO-01-23).
pub fn parse_timestamp(text: &str) -> Option<Date> {
    if text.len() != 20 || text.get(10..11) != Some("T") || text.get(19..20) != Some("Z") {
        return None;
    }
    let date = Date::parse(text.get(0..10)?)?;
    let hours = text.get(11..13)?;
    let minutes = text.get(14..16)?;
    let seconds = text.get(17..19)?;
    let number = |s: &str, max: u32| -> Option<u32> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u32>().ok().filter(|v| *v <= max)
    };
    number(hours, 23)?;
    number(minutes, 59)?;
    number(seconds, 59)?;
    Some(date)
}

/// Format a unix timestamp as the strict RFC 3339 UTC text (MODREPO-01-23).
pub fn format_timestamp(secs: u64) -> String {
    let date = Date::from_unix(secs);
    let day = secs % 86_400;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        date.year,
        date.month,
        date.day,
        day / 3600,
        (day % 3600) / 60,
        day % 60
    )
}

/// A plain id (MODREPO-01-35, -61): 1..=64 bytes of `sf_mod::is_plain_id`'s alphabet.
pub fn is_id(text: &str) -> bool {
    text.len() <= MAX_ID_BYTES && is_plain_id(text)
}

/// Whether `text` is exactly `len` lower-case hex digits (MODREPO-01-36).
pub fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A SHA-256 spelling: 64 lower-case hex digits (MODREPO-01-63).
pub fn is_sha256(text: &str) -> bool {
    is_lower_hex(text, 64)
}

/// A `mod_hash` spelling: 16 lower-case hex digits (MODREPO-01-64).
pub fn is_mod_hash(text: &str) -> bool {
    is_lower_hex(text, 16)
}

/// A keyid spelling: 16 lower-case hex digits (MODREPO-01-11, -67).
pub fn is_keyid(text: &str) -> bool {
    is_lower_hex(text, 16)
}

/// A version text within its bound (MODREPO-01-35, -62) that parses.
pub fn parse_version(text: &str) -> Option<ModVersion> {
    if text.is_empty() || text.len() > MAX_VERSION_BYTES {
        return None;
    }
    ModVersion::parse(text)
}

/// Whether a display string carries no control character (MODREPO-01-05, -72); `allow_breaks`
/// (description and changelog only) also permits `\n` and `\t`.
pub fn display_text_ok(text: &str, allow_breaks: bool) -> bool {
    text.chars()
        .all(|c| !(c <= '\u{1f}' || c == '\u{7f}') || (allow_breaks && (c == '\n' || c == '\t')))
}

/// Whether `url` is an absolute `https://` URL with a non-empty host, no user info and no
/// fragment, at most 2048 bytes (MODREPO-01-48, -49). The loopback-`http` test exception is
/// the fetch policy's, not the document's: a repository document never holds one.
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

/// Whether `url` is a plain `http://` URL to a loopback host: the test-only exception of
/// MODREPO-01-49 that lets the fixture mirror run on `127.0.0.1`. A released build never
/// requests it, because every request is checked by `sf-fetch`'s [`sf_fetch::Policy`],
/// which refuses plain http unless the explicit loopback test policy is on.
pub fn is_loopback_http(url: &str) -> bool {
    if url.is_empty() || url.len() > MAX_URL_BYTES || url.contains('#') {
        return false;
    }
    if url.chars().any(|c| c <= ' ' || c == '\u{7f}' || c == '\\') {
        return false;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = sf_fetch::authority_of(rest);
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    match sf_fetch::split_host(authority) {
        Some((host, _)) => sf_fetch::is_loopback_host(host),
        None => false,
    }
}

/// A repository URL as a document may hold it (MODREPO-01-49): `https://` always, and
/// `http://` to a loopback host only for the test harness, which the fetch policy then
/// decides on.
pub fn is_repo_url(url: &str) -> bool {
    is_https_url(url) || is_loopback_http(url)
}

/// Whether the JSON value nests arrays/objects at most `max` deep (iterative, so a hostile
/// document cannot grow the call stack; MODREPO-01-44).
pub fn json_depth_ok(value: &serde_json::Value, max: usize) -> bool {
    let mut stack: Vec<(&serde_json::Value, usize)> = vec![(value, 1)];
    while let Some((node, depth)) = stack.pop() {
        if depth > max {
            return false;
        }
        match node {
            serde_json::Value::Array(items) => {
                for item in items {
                    stack.push((item, depth.saturating_add(1)));
                }
            }
            serde_json::Value::Object(map) => {
                for item in map.values() {
                    stack.push((item, depth.saturating_add(1)));
                }
            }
            _ => {}
        }
    }
    true
}

/// Read a whole file of at most `max` bytes: `Ok(None)` when it is missing, `Err` when it is
/// larger (checked from the metadata, before the read) or unreadable.
pub fn read_bounded(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > max {
        return Err(format!(
            "{} is {} bytes; the maximum is {max}",
            path.display(),
            meta.len()
        ));
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The SHA-256 of `bytes`, lower-case hex (MODREPO-01-36).
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// The SHA-256 of a file, streamed (a release is never held in memory, MODREPO-01-109).
pub fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Lower-case hex of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The bytes `hex` spells, when it is even-length lower-case hex.
pub fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2)
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!("{hex:?} is not lower-case hex"));
    }
    let raw = hex.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks(2) {
        let hi = (pair.first().copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| "bad hex".to_string())?;
        let lo = (pair.get(1).copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| "bad hex".to_string())?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

/// Today's date, in UTC.
pub fn today() -> Date {
    Date::today()
}

/// A short display string (no control characters, at most `max` bytes).
pub fn short_display_ok(text: &str, max: usize) -> bool {
    text.len() <= max && display_text_ok(text, false)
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

    /// MODREPO-01-23: dates are strict and calendar-valid; timestamps are exactly
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    #[test]
    fn dates_are_strict() {
        assert_eq!(
            Date::parse("2026-12-20"),
            Some(Date {
                year: 2026,
                month: 12,
                day: 20
            })
        );
        assert_eq!(
            Date::parse("2024-02-29"),
            Some(Date {
                year: 2024,
                month: 2,
                day: 29
            })
        );
        for bad in [
            "2023-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-1-01",
            "2026-12-32",
            "26-12-20",
            "2026/12/20",
            "",
            "2026-12-2x",
        ] {
            assert_eq!(Date::parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            parse_timestamp("2026-12-19T10:00:00Z"),
            Date::parse("2026-12-19")
        );
        for bad in [
            "2026-12-19T10:00:00",
            "2026-12-19 10:00:00Z",
            "2026-12-19T24:00:00Z",
            "2026-12-19T10:60:00Z",
        ] {
            assert_eq!(parse_timestamp(bad), None, "{bad:?}");
        }
    }

    /// The unix conversions round-trip across the epoch and a leap day.
    #[test]
    fn unix_conversions_round_trip() {
        for (secs, text) in [
            (0u64, "1970-01-01"),
            (951_782_400, "2000-02-29"),
            (1_797_724_800, "2026-12-20"),
        ] {
            let date = Date::from_unix(secs);
            assert_eq!(date.to_text(), text);
            assert_eq!(Date::parse(text).unwrap().to_unix(), secs);
        }
    }

    /// MODREPO-01-48, -49: only absolute https URLs with a host and no user info pass.
    #[test]
    fn https_urls_are_checked() {
        assert!(is_https_url("https://example.com/index/"));
        assert!(is_https_url("https://example.com:8443/x?y=1"));
        for bad in [
            "http://example.com/x",
            "https:///x",
            "https://user@example.com/x",
            "https://example.com/x#frag",
            "",
            "ftp://example.com/x",
        ] {
            assert!(!is_https_url(bad), "{bad:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(2100));
        assert!(!is_https_url(&long));
    }

    /// MODREPO-01-05, -72: display text refuses control characters; description may keep
    /// line breaks and tabs.
    #[test]
    fn display_text_hygiene() {
        assert!(display_text_ok("a normal name", false));
        assert!(!display_text_ok("bell\u{7}", false));
        assert!(!display_text_ok("line\nbreak", false));
        assert!(display_text_ok("line\nbreak\ttab", true));
        assert!(!display_text_ok("nul\0", true));
    }

    /// MODREPO-01-36: the hex spellings are exact and lower-case only.
    #[test]
    fn hex_spellings_are_exact() {
        assert!(is_sha256(&"a".repeat(64)));
        assert!(!is_sha256(&"A".repeat(64)));
        assert!(!is_sha256(&"a".repeat(63)));
        assert!(is_mod_hash("0123456789abcdef"));
        assert!(!is_mod_hash("0123456789abcde"));
        assert!(is_keyid("0123456789abcdef"));
    }

    /// MODREPO-01-35: ids and versions obey sf-mod's own rules.
    #[test]
    fn ids_and_versions_follow_sf_mod() {
        assert!(is_id("greyfell_extended"));
        assert!(!is_id(""));
        assert!(!is_id("with space"));
        assert!(parse_version("1.2.0").is_some());
        assert!(parse_version("1.2.0.4").is_some());
        assert!(parse_version("1.2.0.4.5").is_none());
        assert!(parse_version("").is_none());
    }
}
