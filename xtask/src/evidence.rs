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
//! 3. **KB gaps** - engine addresses cited in added spec lines or comments with no entry in the
//!    namespace they belong to: SF1's `SpellForce.exe` addresses against `docs/kb/*.jsonl`, the SF2
//!    Gold addresses cited by an `SF2-*` spec or an `sf2-*` crate against `docs/kb/sf2/*.jsonl`. The
//!    two never satisfy each other (`docs/kb/sf2/README.md`);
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
    // The SF2 script host: the GDS evaluator and the map-record loader are game rules, so their
    // comments are held to the hedge and special-case rules too (`docs/kb/sf2/` answers their
    // addresses; `is_sf2_source` already reads them for citations).
    "crates/sf2-script/src/",
    // The SF2 world: tick, RNG, walk-grid and flying-height rules.
    "crates/sf2-game/src/",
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
    let known = KnowledgeBase::load(root);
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

/// The two knowledge bases: SF1's `SpellForce.exe` 1.66 entries (`docs/kb/*.jsonl`) and the SF2
/// Gold 2.01 entries (`docs/kb/sf2/*.jsonl`). A citation is answered by the namespace its file lives
/// in and by no other — an SF1 address is not covered by an SF2 entry, and the reverse
/// (`docs/kb/sf2/README.md`).
#[derive(Debug, Default, Clone)]
pub struct KnowledgeBase {
    sf1: BTreeSet<String>,
    sf2: BTreeSet<String>,
}

impl KnowledgeBase {
    /// Read both namespaces under `root`.
    pub fn load(root: &Path) -> Self {
        let kb = root.join("docs").join("kb");
        Self {
            sf1: read_addresses(&kb),
            sf2: read_addresses(&kb.join("sf2")),
        }
    }

    /// A knowledge base for a test: the two sets of addresses, 8 lowercase hex digits, no `0x`.
    #[cfg(test)]
    pub fn from_sets(sf1: &[&str], sf2: &[&str]) -> Self {
        Self {
            sf1: sf1.iter().map(|a| normalised(a)).collect(),
            sf2: sf2.iter().map(|a| normalised(a)).collect(),
        }
    }

    /// Whether the entry that answers a citation of `addr` in `cited_in` exists.
    fn covers(&self, cited_in: &str, addr: &str) -> bool {
        if cites_sf2(cited_in) {
            self.sf2.contains(addr)
        } else {
            self.sf1.contains(addr)
        }
    }
}

/// A KB `addr` as the scanner compares it: 8 lowercase hex digits, no `0x`.
fn normalised(addr: &str) -> String {
    addr.trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase()
}

/// Every `addr` of the `.jsonl` files directly in `dir`, in scanner spelling.
fn read_addresses(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                if let Some(addr) = value.get("addr").and_then(serde_json::Value::as_str) {
                    out.insert(normalised(addr));
                }
            }
        }
    }
    out
}

/// Whether a file is SF2 **shipped source**: `crates/sf2-*/src/` or `apps/sf2-*/src/`. Its comments
/// are scanned for engine addresses (a source citation is a source citation), while the hedge and
/// special-case lists stay with the rule code they were written for (`RULE_CODE`): these crates are
/// format readers, and "refuses rather than guesses" is their fidelity rule, not a hedge. Tests and
/// examples are not scanned; they cite data, not rules.
pub fn is_sf2_source(path: &str) -> bool {
    let p = path.replace('\\', "/");
    if !p.ends_with(".rs") || !p.contains("/src/") || p.contains("/tests/") {
        return false;
    }
    p.starts_with("crates/sf2-") || p.starts_with("apps/sf2-")
}

/// Whether a citing file belongs to the SF2 namespace: the SF2 specs and the `sf2-*` crates and
/// apps. Everything else (SF1's specs, its crates and apps) cites the SF1 knowledge base.
pub fn cites_sf2(path: &str) -> bool {
    let p = path.replace('\\', "/");
    (p.starts_with("docs/spec/SF2-") && p.ends_with(".md"))
        || p.starts_with("crates/sf2-")
        || p.starts_with("apps/sf2-")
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
pub fn scan_diff(diff: &str, known: &KnowledgeBase) -> Findings {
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
        let sf2 = is_sf2_source(&file);
        if !spec && !code && !sf2 {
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
        // The hedge list stays with the specs and the rule code; SF2 source is read for addresses.
        let hedged = spec || code;
        if let Some(text) = comment {
            if hedged {
                if let Some(w) = hedge(text) {
                    f.hedges
                        .push(format!("{at}  [{w}]  {}", clip(added.trim())));
                }
            }
            for a in addresses(text) {
                if !known.covers(&file, &a) {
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
        let known = KnowledgeBase::from_sets(&["006b9d30"], &[]);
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
        let f = scan_diff(diff, &KnowledgeBase::default());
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
    fn a_file_cites_one_namespace_only() {
        assert!(cites_sf2("docs/spec/SF2-MAP.md"));
        assert!(cites_sf2("crates/sf2-map/src/lib.rs"));
        assert!(cites_sf2("apps/sf2-inspect/src/main.rs"));
        assert!(!cites_sf2("docs/spec/RTS-01-01.md"));
        assert!(!cites_sf2("crates/sf-map/src/lib.rs"));
        assert!(!cites_sf2("apps/openforce/src/main.rs"));
        // The SF2 process documents are not specs: they cite nothing the gate reads.
        assert!(!cites_sf2("docs/sf2/MERGE.md"));
    }

    #[test]
    fn sf2_shipped_source_is_scanned_but_its_tests_are_not() {
        assert!(is_sf2_source("crates/sf2-map/src/world.rs"));
        assert!(is_sf2_source("apps/sf2-inspect/src/main.rs"));
        assert!(!is_sf2_source("crates/sf2-map/tests/corpus.rs"));
        assert!(!is_sf2_source("crates/sf2-map/examples/terrain_png.rs"));
        assert!(!is_sf2_source("crates/sf-map/src/lib.rs"));
        assert!(!is_sf2_source("crates/sf2-map/Cargo.toml"));
    }

    #[test]
    fn an_sf2_address_is_answered_by_the_sf2_kb_and_by_nothing_else() {
        // 0x005190C0 is the SF2 terrain-object reader; 0x006B9D30 is an SF1 address.
        let diff = "\
+++ b/docs/spec/SF2-MAP.md
@@ -1,0 +2,2 @@
+- the terrain object (0x005190C0) and the SF1 one (0x006B9D30)
";
        let both = KnowledgeBase::from_sets(&["006b9d30"], &["005190c0"]);
        let f = scan_diff(diff, &both);
        assert_eq!(
            f.kb_gaps,
            vec!["docs/spec/SF2-MAP.md:2  0x006B9D30".to_string()],
            "the SF1 entry must not answer an SF2 citation"
        );
        // The SF2 entry alone answers it.
        let sf2_only = KnowledgeBase::from_sets(&[], &["005190c0"]);
        assert_eq!(scan_diff(diff, &sf2_only).kb_gaps.len(), 1);
    }

    #[test]
    fn an_sf1_address_is_never_answered_by_the_sf2_kb() {
        let diff = "\
+++ b/docs/spec/RTS-01-01.md
@@ -1,0 +2,1 @@
+- the job dispatch (0x006F0EF0)
";
        let sf2_only = KnowledgeBase::from_sets(&[], &["006f0ef0"]);
        let f = scan_diff(diff, &sf2_only);
        assert_eq!(
            f.kb_gaps,
            vec!["docs/spec/RTS-01-01.md:2  0x006F0EF0".to_string()]
        );
        let sf1_only = KnowledgeBase::from_sets(&["006f0ef0"], &[]);
        assert!(scan_diff(diff, &sf1_only).kb_gaps.is_empty());
    }

    #[test]
    fn an_sf2_crate_comment_cites_the_sf2_kb() {
        let diff = "\
+++ b/crates/sf2-map/src/world.rs
@@ -1,0 +3,1 @@
+    // the field the reader stores at world +0x138 (0x005190C0)
";
        let sf1 = KnowledgeBase::from_sets(&["005190c0"], &[]);
        assert_eq!(scan_diff(diff, &sf1).kb_gaps.len(), 1);
        let sf2 = KnowledgeBase::from_sets(&[], &["005190c0"]);
        assert!(scan_diff(diff, &sf2).kb_gaps.is_empty());
    }

    /// The SF2 namespace on disk: four fields, an address spelling and uniqueness, `area` against
    /// the file name, and every `spec` id present as a heading in `docs/spec/SF2-<AREA>.md`.
    #[test]
    fn the_sf2_namespace_on_disk_is_well_formed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let dir = root.join("docs").join("kb").join("sf2");
        // The public snapshot carries no knowledge base (`kb --check` skips there too).
        if !root.join("docs").join("kb").is_dir() {
            eprintln!("skipped: docs/kb is not in this tree (public snapshot)");
            return;
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut entries = 0usize;
        let files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .collect();
        assert!(!files.is_empty(), "docs/kb/sf2 holds no entry file");
        for path in files {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let mut previous = String::new();
            for line in text.lines() {
                let value: serde_json::Value = serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let object = value
                    .as_object()
                    .unwrap_or_else(|| panic!("{}: not an object", path.display()));
                let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
                keys.sort_unstable();
                assert_eq!(
                    keys,
                    vec!["addr", "area", "role", "spec"],
                    "{}",
                    path.display()
                );
                let addr = object["addr"].as_str().unwrap_or_default().to_string();
                assert!(
                    addr.len() == 10
                        && addr.starts_with("0x")
                        && addr[2..]
                            .chars()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()),
                    "{}: address {addr}",
                    path.display()
                );
                assert!(addr > previous, "{}: {addr} is not sorted", path.display());
                previous = addr.clone();
                assert!(seen.insert(addr.clone()), "{addr} appears twice");
                assert_eq!(
                    object["area"].as_str(),
                    Some(name.as_str()),
                    "{}",
                    path.display()
                );
                let role = object["role"].as_str().unwrap_or_default();
                assert!(
                    !role.trim().is_empty(),
                    "{}: {addr} has no role",
                    path.display()
                );
                for spec in object["spec"].as_array().unwrap_or(&Vec::new()) {
                    let id = spec.as_str().unwrap_or_default();
                    // `SF2-DB-READ` resolves in `docs/spec/SF2-DB.md`, whichever area file holds
                    // the entry (an address several specs cite lives in the first one's file).
                    let mut area = id.split('-').nth(1).unwrap_or("").to_ascii_uppercase();
                    // The effects lane keeps its own vocabulary: its ids are `SF2-FX-*`, and the
                    // file they live in is `SF2-EFFECTS.md` (the merge's name).
                    if area == "FX" {
                        area = "EFFECTS".to_string();
                    }
                    let spec_path = root
                        .join("docs")
                        .join("spec")
                        .join(format!("SF2-{area}.md"));
                    let spec_text = std::fs::read_to_string(&spec_path)
                        .unwrap_or_else(|e| panic!("{}: {e}", spec_path.display()));
                    assert!(
                        spec_text
                            .lines()
                            .any(|line| line.starts_with("## ") && line.contains(id)),
                        "{}: {addr} cites {id}, which SF2-{area}.md has no heading for",
                        path.display()
                    );
                }
                entries += 1;
            }
        }
        assert!(entries > 300, "the SF2 namespace holds {entries} entries");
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
