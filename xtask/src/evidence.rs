// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask evidence` - the merge review's original-first check (`docs/RESEARCH.md`).
//!
//! Lanes guessed or patched around rules instead of reading the original (round 62: a respawn
//! that restores the NPC record instead of the script's faction call, a light "drafted until a
//! trace", an icon "fitted" with no engine size). This lists, for the change since `--base`:
//!
//! 1. **hedges** - added spec lines and code comments that say the rule is not the original's
//!    (drafted, assumed, fitted, guess, workaround, verified on main, ...);
//! 2. **special cases** - added rule code that compares against a string literal (a map, unit or
//!    quest name standing in for a data-driven rule);
//! 3. **KB gaps** - engine addresses cited in added spec lines or comments with no `docs/kb` entry;
//! 4. **unsourced commits** - commits that change rule code and name neither a spec id
//!    (`SPELL-01-27`) nor an engine address.
//!
//! It is a review list for the lead, not a proof: every line is either answered (a source, a KB
//! entry) or accepted in the merge note. `--strict` fails on any finding (lanes run it so before
//! they report).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// Words that mark a rule as not taken from the original.
const HEDGES: &[&str] = &[
    "drafted",
    "draft ",
    "assume",
    "fitted",
    "guess",
    "heuristic",
    "hack",
    "workaround",
    "for now",
    "until a trace",
    "approximat",
    "invented",
    "verified on main",
    "not reproduced",
    "tuned by eye",
    "magic number",
    "looks right",
];

/// Paths whose `.rs` files hold game rules (sim, script, render and UI behaviour).
const RULE_CODE: &[&str] = &[
    "crates/sf-game/src/",
    "crates/sf-ai/src/",
    "crates/sf-script/src/",
    "crates/sf-scriptapi/src/",
    "crates/sf-lua/src/",
    "crates/sf-gamesave/src/",
    "crates/sf-render/src/",
    "crates/sf-ui/src/",
    "apps/openforce/src/",
];

#[derive(Debug, Default)]
pub struct Findings {
    pub hedges: Vec<String>,
    pub special_cases: Vec<String>,
    pub kb_gaps: Vec<String>,
    pub unsourced_commits: Vec<String>,
}

impl Findings {
    fn total(&self) -> usize {
        self.hedges.len()
            + self.special_cases.len()
            + self.kb_gaps.len()
            + self.unsourced_commits.len()
    }
}

pub fn run(root: &Path, base: &str, strict: bool) -> i32 {
    if !research_present(root) {
        println!(
            "[evidence] SKIPPED docs/spec is not in this tree (public snapshot): \
             the review list reads the development specs and the knowledge base"
        );
        return 0;
    }
    let Some(mb) = git(root, &["merge-base", base, "HEAD"]).map(|s| s.trim().to_string()) else {
        println!("[evidence] FAIL no merge base with {base}");
        return 1;
    };
    let diff = git(root, &["diff", "-U0", "--no-color", &mb]).unwrap_or_default();
    let known = kb_addresses(root);
    let mut f = scan_diff(&diff, &known);
    let log = git(
        root,
        &["log", "--format=%H%x1f%s%x1f%B%x1e", &format!("{mb}..HEAD")],
    )
    .unwrap_or_default();
    for rec in log.split('\u{1e}') {
        let mut parts = rec.trim().splitn(3, '\u{1f}');
        let (Some(hash), Some(subject), Some(body)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if subject.to_ascii_lowercase().contains("merge") || cites_source(body) {
            continue;
        }
        let files = git(root, &["show", "--name-only", "--format=", hash]).unwrap_or_default();
        if files.lines().any(is_rule_code) {
            f.unsourced_commits
                .push(format!("{} {subject}", &hash[..hash.len().min(8)]));
        }
    }
    print_section("hedges (a rule not taken from the original?)", &f.hedges);
    print_section(
        "special cases (a literal standing in for a data rule?)",
        &f.special_cases,
    );
    print_section(
        "KB gaps (cited address without a docs/kb entry)",
        &f.kb_gaps,
    );
    print_section(
        "unsourced commits (rule code, no spec id or address)",
        &f.unsourced_commits,
    );
    let n = f.total();
    let ok = n == 0 || !strict;
    println!(
        "[evidence] {} {n} finding(s) since {}{}",
        if ok { "OK" } else { "FAIL" },
        &mb[..mb.len().min(8)],
        if strict {
            " (strict)"
        } else {
            " (review list)"
        }
    );
    i32::from(!ok)
}

fn print_section(title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    println!("[evidence] {title}: {}", lines.len());
    for l in lines.iter().take(60) {
        println!("    {l}");
    }
    if lines.len() > 60 {
        println!("    ... and {} more", lines.len() - 60);
    }
}

/// Whether this tree carries the research documents the review list reads. The public snapshot
/// does not: it is source plus user/modder documentation, so the review list skips there.
fn research_present(root: &Path) -> bool {
    root.join("docs").join("spec").is_dir()
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every `addr` of `docs/kb/*.jsonl`, as 8 lowercase hex digits.
fn kb_addresses(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(dir) = std::fs::read_dir(root.join("docs").join("kb")) else {
        return out;
    };
    for entry in dir.flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "jsonl") {
            if let Ok(text) = std::fs::read_to_string(&p) {
                for line in text.lines() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                        if let Some(a) = v.get("addr").and_then(serde_json::Value::as_str) {
                            out.insert(a.trim_start_matches("0x").to_ascii_lowercase());
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn is_rule_code(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.ends_with(".rs")
        && RULE_CODE.iter().any(|r| p.starts_with(r))
        && !p.contains("/tests/")
        && !p.ends_with("/tests.rs")
        && !p.ends_with("_tests.rs")
        && !p.contains("/scenario/")
        && !p.contains("_smoke.rs")
}

fn is_spec(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.starts_with("docs/spec/") && p.ends_with(".md")
}

/// The diff's added lines, sorted into the four lists (commits aside).
pub fn scan_diff(diff: &str, known: &BTreeSet<String>) -> Findings {
    let mut f = Findings::default();
    let mut file = String::new();
    let mut line_no: usize = 0;
    let mut in_test_mod = false;
    for raw in diff.lines() {
        if let Some(p) = raw.strip_prefix("+++ ") {
            file = p.trim_start_matches("b/").to_string();
            in_test_mod = false;
            continue;
        }
        if raw.starts_with("--- ") || raw.starts_with("diff ") || raw.starts_with("index ") {
            continue;
        }
        if let Some(h) = raw.strip_prefix("@@") {
            // @@ -a,b +c,d @@
            line_no = h
                .split_whitespace()
                .find_map(|t| t.strip_prefix('+'))
                .and_then(|t| t.split(',').next())
                .and_then(|t| t.parse().ok())
                .unwrap_or(0);
            continue;
        }
        let Some(added) = raw.strip_prefix('+') else {
            continue;
        };
        let at = format!("{file}:{line_no}");
        line_no += 1;
        let spec = is_spec(&file);
        let code = is_rule_code(&file);
        if !spec && !code {
            continue;
        }
        if code && added.contains("#[cfg(test)]") {
            in_test_mod = true;
        }
        if code && in_test_mod {
            continue;
        }
        let comment = if spec {
            Some(added)
        } else {
            added.find("//").map(|i| &added[i..])
        };
        if let Some(text) = comment {
            if let Some(w) = hedge(text) {
                f.hedges
                    .push(format!("{at}  [{w}]  {}", clip(added.trim())));
            }
            for a in addresses(text) {
                if !known.contains(&a) {
                    f.kb_gaps
                        .push(format!("{at}  0x{}", a.to_ascii_uppercase()));
                }
            }
        }
        if code {
            let code_part = added.find("//").map_or(added, |i| &added[..i]);
            if special_case(code_part) {
                f.special_cases
                    .push(format!("{at}  {}", clip(added.trim())));
            }
        }
    }
    f.kb_gaps.sort();
    f.kb_gaps.dedup();
    f
}

fn clip(s: &str) -> String {
    if s.chars().count() <= 140 {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(137).collect::<String>())
    }
}

/// The first hedge word in `text`, if any.
pub fn hedge(text: &str) -> Option<&'static str> {
    let t = text.to_ascii_lowercase();
    HEDGES.iter().copied().find(|w| t.contains(w))
}

/// A comparison or match arm against a string literal of a name-like word, outside logging and
/// environment switches: `== "Liannon"`, `.contains("terror")`, `"Fallen Hero" =>`.
pub fn special_case(code: &str) -> bool {
    let c = code.trim();
    if c.is_empty()
        || c.contains("env::var")
        || c.contains("eprintln!")
        || c.contains("println!")
        || c.contains("format!")
        || c.contains("assert")
        || c.contains("note(")
        || c.contains("log::")
    {
        return false;
    }
    let lit_after = |pat: &str| {
        c.match_indices(pat).any(|(i, _)| {
            let rest = &c[i + pat.len()..];
            let word: String = rest.chars().take_while(|ch| *ch != '"').collect();
            word.len() >= 4
                && word.chars().any(char::is_alphabetic)
                && !word.contains(['.', '/', '\\', '{'])
        })
    };
    lit_after("== \"")
        || lit_after("!= \"")
        || lit_after(".contains(\"")
        || lit_after(".starts_with(\"")
        || lit_after(".eq_ignore_ascii_case(\"")
        || (c.starts_with('"') && c.contains("\" =>") && !c.contains("=> \""))
}

/// Engine addresses `0x00XXXXXX` in `text`, as 8 lowercase hex digits.
pub fn addresses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(window) = b.get(i..i + 10) {
        let prefix = window.starts_with(b"0x00") || window.starts_with(b"0X00");
        let hex = window.get(2..).unwrap_or_default();
        let boundary = b.get(i + 10).is_none_or(|c| !c.is_ascii_hexdigit());
        let text = String::from_utf8_lossy(hex).to_ascii_lowercase();
        // Only the image's range counts (0x00401000..0x00D00000): `0x000A0000` is a value, not code.
        let in_image =
            u32::from_str_radix(&text, 16).is_ok_and(|v| (0x0040_1000..0x00D0_0000).contains(&v));
        if prefix && hex.iter().all(u8::is_ascii_hexdigit) && boundary && in_image {
            out.push(text);
            i += 10;
        } else {
            i += 1;
        }
    }
    out
}

/// A spec id (`SPELL-01-27`, `RENDER-02`, `SAVE-01-I1`) or an engine address in a commit message.
pub fn cites_source(msg: &str) -> bool {
    if !addresses(msg).is_empty() {
        return true;
    }
    msg.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|tok| {
            let mut parts = tok.split('-');
            let head = parts.next().unwrap_or("");
            let rest: Vec<&str> = parts.collect();
            head.len() >= 2
                && head
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                && head.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && rest
                    .first()
                    .is_some_and(|r| r.len() >= 2 && r.chars().all(|c| c.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_planted_diff_yields_every_kind() {
        let diff = "\
+++ b/crates/sf-game/src/rts/x.rs
@@ -1,0 +10,3 @@
+    // the light is drafted until a trace names it (0x00ABCDEF)
+    if map.name == \"Liannon\" { faction = 2; }
+    let x = 1; // ordinary
+++ b/docs/spec/X-01.md
@@ -1,0 +5,1 @@
+- the claim (0x006B9D30) is assumed to persist
";
        let known: BTreeSet<String> = ["006b9d30".to_string()].into_iter().collect();
        let f = scan_diff(diff, &known);
        assert_eq!(f.hedges.len(), 2, "{:?}", f.hedges);
        assert_eq!(f.special_cases.len(), 1, "{:?}", f.special_cases);
        assert_eq!(
            f.kb_gaps,
            vec!["crates/sf-game/src/rts/x.rs:10  0x00ABCDEF".to_string()]
        );
        assert!(f
            .hedges
            .first()
            .unwrap()
            .starts_with("crates/sf-game/src/rts/x.rs:10"));
    }

    #[test]
    fn test_code_and_logging_are_not_findings() {
        let diff = "\
+++ b/crates/sf-game/src/a.rs
@@ -1,0 +1,4 @@
+    eprintln!(\"draft {}\", name == \"Liannon\");
+#[cfg(test)]
+mod tests {
+    // assumed fixture: if name == \"Liannon\" {}
";
        let f = scan_diff(diff, &BTreeSet::new());
        assert!(f.hedges.is_empty() && f.special_cases.is_empty(), "{f:?}");
    }

    #[test]
    fn sources_in_commit_messages() {
        assert!(cites_source("r62 game-r62: summon pets (SPELL-01-27)"));
        assert!(cites_source("fix: the claim at 0x006B9D30"));
        assert!(cites_source("save import (SAVE-01-I1)"));
        assert!(!cites_source(
            "r62 ui-r62: the monument picture is fitted, not stretched"
        ));
        assert!(!cites_source("round 62: merge ui-r62"));
    }

    #[test]
    fn rule_code_paths() {
        assert!(is_rule_code("crates/sf-game/src/heroes.rs"));
        assert!(!is_rule_code("crates/sf-game/tests/spells_r62.rs"));
        assert!(!is_rule_code("apps/openforce/src/scenario/probe.rs"));
        assert!(!is_rule_code("apps/editor/src/main.rs"));
    }

    /// The public snapshot has no `docs/spec`: the review list must skip there, and a development
    /// tree with the specs must never skip.
    #[test]
    fn only_a_tree_without_the_specs_skips() {
        let base =
            std::env::temp_dir().join(format!("sf-evidence-presence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(!research_present(&base));
        std::fs::create_dir_all(base.join("docs").join("spec")).ok();
        assert!(research_present(&base));
        let _ = std::fs::remove_dir_all(&base);
    }
}
