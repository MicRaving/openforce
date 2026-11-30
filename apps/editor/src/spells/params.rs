// SPDX-License-Identifier: GPL-3.0-or-later
//! Plain names for a spell job's handler parameters (`Params[0..9]` of a spell row).
//!
//! The meaning of each parameter per job is the spec's inventory (`SPELL-01-T2`, carried by
//! [`super::jobinfo`] as text: "P0 hit, P1 burn, P3 interval ms"). This module reads that text
//! into named parameters with a unit, so the editor can show "Interval 2 s" instead of `P3 2000`.
//!
//! Only entries the text states plainly are named: `P<n> <words>`, where trailing `ms` means the
//! value is milliseconds (shown as seconds) and a trailing `%` a percentage. A job that says
//! "as 65" takes that job's parameters first. Everything else - ranges (`P0..P3 level bands`),
//! products (`P0*P1 ms`), offsets (`P3+1 figures`) and the parameters no text mentions - is not
//! named here: the editor offers them as "Parameter n" under Advanced, never as a guess.

use super::jobinfo::job_info;

/// What a parameter's number is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A plain number (damage, radius, a spell id, a count).
    Plain,
    /// Stored as milliseconds; shown and edited as seconds (10 ticks per second).
    Milliseconds,
    /// A percentage.
    Percent,
}

/// One named parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// The index into `Params` (0..=9).
    pub index: usize,
    /// The label in plain words ("Interval", "Damage").
    pub label: String,
    pub unit: Unit,
}

/// Split at `", "` outside parentheses.
fn segments(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let bytes = text.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 && bytes.get(i + 1) == Some(&b' ') => {
                out.push(&text[start..i]);
                start = i + 2;
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Read one `P<n> <words>` segment; `None` for the irregular forms.
fn named_segment(segment: &str) -> Option<Named> {
    let rest = segment.trim().strip_prefix('P')?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits != 1 {
        return None;
    }
    let (digit, words) = rest.split_at(digits);
    let index: usize = digit.parse().ok()?;
    // `P0..P3`, `P0/P1`, `P0*P1`, `P3+1`: the character after the digit must be a space.
    let words = words.strip_prefix(' ')?.trim();
    if words.is_empty() {
        return None;
    }
    // "ms (blows shared: ...)": a bare unit word with a note.
    let head = words.split(" (").next().unwrap_or(words).trim();
    let (label, unit) = if head == "ms" {
        ("Duration".to_string(), Unit::Milliseconds)
    } else if head == "%" {
        ("Amount".to_string(), Unit::Percent)
    } else if let Some(prefix) = head.strip_suffix(" ms") {
        (capitalise(prefix), Unit::Milliseconds)
    } else if let Some(prefix) = head.strip_suffix(" %") {
        (capitalise(prefix), Unit::Percent)
    } else {
        (capitalise(words), Unit::Plain)
    };
    Some(Named { index, label, unit })
}

fn collect(job: u16, depth: u8, out: &mut Vec<Named>) {
    let Some(info) = job_info(job) else {
        return;
    };
    let text = info.params;
    // "as 65, P4 physical damage": the job's own list continues another job's.
    let mut rest = text;
    if let Some(after) = text.strip_prefix("as ") {
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if let (Ok(base), true) = (digits.parse::<u16>(), depth < 4) {
            collect(base, depth + 1, out);
        }
        rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
        rest = rest.trim_start_matches(", ");
    }
    for segment in segments(rest) {
        if let Some(named) = named_segment(segment) {
            // The job's own entry overrides an inherited one for the same index.
            out.retain(|n| n.index != named.index);
            out.push(named);
        }
    }
}

/// The named parameters of a job, by index. Empty for a job with no plainly named parameter.
pub fn named(job: u16) -> Vec<Named> {
    let mut out = Vec::new();
    collect(job, 0, &mut out);
    out.sort_by_key(|n| n.index);
    out
}

/// The jobs whose text names no parameter although it mentions some (they stay "Parameter n").
pub fn unnamed_jobs() -> Vec<u16> {
    super::jobinfo::JOB_INFO
        .iter()
        .filter(|info| info.params.contains('P') && named(info.job).is_empty())
        .map(|info| info.job)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn plain_entries_are_named_with_their_unit() {
        let fireburst = named(1);
        assert_eq!(fireburst.len(), 4);
        assert_eq!(fireburst[0].label, "Hit");
        assert_eq!(fireburst[3].label, "Interval");
        assert_eq!(fireburst[3].unit, Unit::Milliseconds);
        let slow = named(11);
        assert_eq!(slow[0].unit, Unit::Percent);
        assert_eq!(slow[1].label, "Duration");
        assert_eq!(slow[1].unit, Unit::Milliseconds);
        assert_eq!(named(14)[0].label, "Damage");
    }

    #[test]
    fn irregular_forms_are_left_unnamed() {
        // P0/P1/P2 level bands, P0..P3 bands, P0*P1 ms, P3+1 figures.
        assert!(named(5).is_empty());
        assert!(named(55).is_empty());
        assert!(named(28).is_empty());
        let roots = named(144);
        assert!(roots.iter().all(|n| n.index != 3), "{roots:?}");
        assert!(roots.iter().any(|n| n.index == 2 && n.label == "Radius"));
    }

    #[test]
    fn a_job_that_says_as_takes_the_others_parameters() {
        // 68 RainOfStone: as 65, P4 physical damage (65's own P4 is replaced).
        let stone = named(68);
        let rain = named(65);
        assert_eq!(stone.len(), rain.len());
        assert_eq!(stone.last().unwrap().label, "Physical damage");
        assert_eq!(named(98), named(8));
    }

    #[test]
    fn every_job_parses_with_indices_in_range_and_no_repeats() {
        for info in super::super::jobinfo::JOB_INFO {
            let list = named(info.job);
            let mut seen = std::collections::BTreeSet::new();
            for n in &list {
                assert!(n.index < 10, "job {} index {}", info.job, n.index);
                assert!(
                    seen.insert(n.index),
                    "job {} repeats P{}",
                    info.job,
                    n.index
                );
                assert!(!n.label.is_empty());
            }
        }
        println!("jobs left as Parameter n: {:?}", unnamed_jobs());
    }
}
