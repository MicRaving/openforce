// SPDX-License-Identifier: GPL-3.0-or-later
//! `base\data\crossfadeDurationTable.xml`: how long a figure blends from one job into another.
//!
//! `src: 0x0073B3E0 [decomp]` loads it and `src: 0x0073AE40 [decomp]` reads each `crossFade`
//! element: its `startJob` and `duration` attributes and, in the element's text, job names
//! separated by blanks. Every listed name gives one `(startJob, listed job) -> duration` entry; the
//! entries go into a map that keeps the **first** one for a pair (`src: 0x00739660 [decomp]`).
//! Names are resolved through the engine's table ([`crate::visjob`]), an unknown one being job 0.
//!
//! **Open**: which of the two jobs of a pair the engine treats as the one being left, and what it
//! does for a pair the table does not carry. [`Crossfade::duration`] therefore takes the pair as
//! the file spells it and returns `None` for a missing one.

use std::collections::BTreeMap;

use crate::visjob;

/// The XML-less result: the pairs the engine would hold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Crossfade {
    pairs: BTreeMap<(u32, u32), f32>,
    /// Names the engine's table does not carry; each was read as job 0.
    pub unknown_names: Vec<String>,
}

impl Crossfade {
    /// Read the table. Tolerant: a stray byte never fails, an element without a usable `duration`
    /// is skipped.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let mut table = Self::default();
        let mut rest: &str = &text;
        while let Some(start) = rest.find("<crossFade ") {
            let after = rest.get(start + "<crossFade ".len()..).unwrap_or_default();
            let Some(tag_end) = after.find('>') else {
                break;
            };
            let attributes = after.get(..tag_end).unwrap_or_default();
            let tail = after.get(tag_end + 1..).unwrap_or_default();
            let Some(close) = tail.find("</crossFade>") else {
                break;
            };
            let body = tail.get(..close).unwrap_or_default();
            rest = tail.get(close..).unwrap_or_default();

            let Some(duration) = attribute(attributes, "duration")
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let first = table.resolve(attribute(attributes, "startJob").unwrap_or_default());
            for name in body.split_whitespace() {
                let other = table.resolve(name);
                table.pairs.entry((first, other)).or_insert(duration);
            }
        }
        table
    }

    fn resolve(&mut self, name: &str) -> u32 {
        match visjob::number(name) {
            Some(job) => job,
            None => {
                if !self.unknown_names.iter().any(|known| known == name) {
                    self.unknown_names.push(name.to_string());
                }
                visjob::IDLE
            }
        }
    }

    /// The seconds for the pair `(startJob, listed job)`.
    #[must_use]
    pub fn duration(&self, start_job: u32, listed_job: u32) -> Option<f32> {
        self.pairs.get(&(start_job, listed_job)).copied()
    }

    /// Every pair, ordered.
    pub fn pairs(&self) -> impl Iterator<Item = ((u32, u32), f32)> + '_ {
        self.pairs.iter().map(|(key, value)| (*key, *value))
    }

    /// How many pairs the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// Whether the table holds no pair.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

/// The value of `name="value"` inside a tag body.
fn attribute<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = body;
    while let Some(equal) = rest.find('=') {
        let key = rest
            .get(..equal)
            .unwrap_or_default()
            .split_whitespace()
            .next_back()
            .unwrap_or_default();
        let value = rest.get(equal + 1..)?.trim_start();
        let inner = value.strip_prefix('"')?;
        let end = inner.find('"')?;
        if key == name {
            return inner.get(..end);
        }
        rest = inner.get(end + 1..).unwrap_or_default();
    }
    None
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

    const SAMPLE: &str = r#"<crossFadeTable>
        <crossFade startJob="kVisJobIdle" duration="0.1">kVisJobHit kVisJobIdle kVisJobChop</crossFade>
        <crossFade startJob="kVisJobIdle" duration="0.0">kVisJobIdle</crossFade>
        <crossFade startJob="kVisJobTalkListen" duration="2.0">kVisJobTalkTalk</crossFade>
        "kVisJobIdle",
    </crossFadeTable>"#;

    #[test]
    fn the_first_entry_of_a_pair_wins_and_unknown_names_are_job_zero() {
        let table = Crossfade::parse(SAMPLE.as_bytes());
        assert_eq!(table.duration(0, 11), Some(0.1));
        // (Idle, Idle) is listed by the first element (twice: `kVisJobChop` is unknown) and then
        // again with 0.0; the first stays.
        assert_eq!(table.duration(0, 0), Some(0.1));
        assert_eq!(table.duration(25, 24), Some(2.0));
        assert_eq!(table.duration(24, 25), None);
        assert_eq!(table.unknown_names, vec!["kVisJobChop".to_string()]);
        assert_eq!(table.len(), 3);
    }

    #[test]
    fn broken_input_does_not_fail() {
        assert!(Crossfade::parse(b"<crossFade startJob=").is_empty());
        assert!(Crossfade::parse(b"<crossFade startJob=\"a\">x</crossFade>").is_empty());
        assert!(Crossfade::parse(&[0xFF, 0x00, b'<']).is_empty());
    }
}
