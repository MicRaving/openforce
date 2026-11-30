// SPDX-License-Identifier: GPL-3.0-or-later
//! The knowledge-base entry schema and its validator (`docs/kb/README.md` is the reader's copy).
//!
//! Pure functions over text: the caller reads `docs/kb/*.jsonl`, the spec, and says which
//! `impl_at` paths exist. That keeps every rule here testable on fixtures.

use crate::cleanroom;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const STATUSES: &[&str] = &["settled", "draft", "open"];
pub const SOURCES: &[&str] = &["tolua", "rtti", "assert", "sfsf", "decomp", "trace"];
pub const IMPLS: &[&str] = &["yes", "partial", "no", "n/a"];
const REQUIRED: &[&str] = &[
    "addr", "name", "area", "role", "reads", "writes", "rule", "status", "source", "impl",
];
/// `calls` and `called_by` are address arrays (direct calls, either way); `tags` are sub-area
/// labels, free strings such as `race-row`. All three may be absent.
const OPTIONAL: &[&str] = &["impl_at", "by", "calls", "called_by", "tags"];

/// One validated entry, with where it came from. The views (INDEX, TODO) need these fields; the
/// rest of a line is checked and then not kept.
#[derive(Debug, Clone)]
pub struct Entry {
    pub file: String,
    pub line: usize,
    pub addr: String,
    pub name: String,
    pub area: String,
    pub role: String,
    pub rule: Option<String>,
    pub status: String,
    pub implementation: String,
    pub impl_at: Option<String>,
    pub tags: Vec<String>,
}

/// What the validator found: the entries that passed, and one message per problem.
#[derive(Debug, Default)]
pub struct Checked {
    pub entries: Vec<Entry>,
    pub errors: Vec<String>,
}

/// What an `impl_at` path is in the tree: the file it names, a directory (always an error: the
/// entry must name the file that implements it), or nothing at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    Missing,
    File,
    Dir,
}

/// `0x` then exactly eight uppercase hex digits: the one address spelling the KB uses.
pub fn is_addr(s: &str) -> bool {
    s.strip_prefix("0x").is_some_and(|h| {
        h.len() == 8
            && h.chars()
                .all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))
    })
}

/// Our own name style: lowercase snake_case, starting with a letter.
pub fn is_snake(s: &str) -> bool {
    matches!(s.chars().next(), Some(c) if c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A spec rule ID, as the specs write it: `FIG-JOB-15`, `AI-01-27a`, `RENDER-01-22`, `RTS-01-T1`,
/// `CAMPAIGN-01-20-cloak`. Uppercase prefix, at least two hyphens (so a section number such as
/// `AI-01` or a lane tag such as `T-001` is not one), and a digit somewhere.
pub fn is_rule_id(s: &str) -> bool {
    matches!(s.chars().next(), Some(c) if c.is_ascii_uppercase())
        && s.matches('-').count() >= 2
        && s.chars().any(|c| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !s.ends_with('-')
        && !s.contains("--")
}

/// The rule ID that opens a spec line, if any. The specs define a rule in four places: a heading
/// of any level (`## AI-01-01 - ...`), a line that opens with a bold label (`**UI-01-66, round 2**`,
/// `- **MOD-02-1** ...`), a table row whose first cell is the ID, or a list item opening with the
/// bold ID. Text that merely cites an ID mid-line does not define it.
fn defined_rules_at(line: &str) -> Vec<String> {
    let t = line.trim_start();
    let heading = t.starts_with('#');
    let body: &str = if heading {
        t.trim_start_matches('#').trim_start()
    } else if let Some(cell) = t.strip_prefix('|') {
        cell.split('|').next().unwrap_or("").trim_start()
    } else {
        // A list item or a quote opens with the ID; so does a line that starts bold. Prose that
        // happens to start with an ID does not define one.
        let mut b = t;
        let mut marked = false;
        for marker in ["- ", "* ", "> "] {
            if let Some(rest) = b.strip_prefix(marker) {
                b = rest.trim_start();
                marked = true;
            }
        }
        if !marked && !b.starts_with("**") {
            return Vec::new();
        }
        b
    };
    let body = body.trim_start_matches(['*', '`']);
    let token: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if is_rule_id(&token) {
        return vec![token];
    }
    // A heading with no ID of its own may end in its ID in parentheses: `## The row (RACE-01-01)`.
    // A heading that leads with an ID and cites another in parentheses does not define that one.
    if heading {
        if let Some(inner) = t.trim_end().strip_suffix(')') {
            if let Some((_, id)) = inner.rsplit_once('(') {
                if is_rule_id(id) {
                    return vec![id.to_string()];
                }
            }
        }
    }
    Vec::new()
}

/// Every rule ID the spec files define (see `defined_rule_at`), and each spec file's own ID: a
/// spec whose title is `# FOG-01 - Fog of war` (in `FOG-01.md`) names the whole spec as `FOG-01`.
/// That ID is accepted whatever its shape (`FIG-JOB` has no number), because the specs cite it
/// as the rule for behaviour they state in their sections.
pub fn spec_rule_ids(specs: &[(String, String)]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (file, text) in specs {
        let stem = file.strip_suffix(".md").unwrap_or(file);
        let title_id = text
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("# "))
            .and_then(|t| t.split_whitespace().next())
            .map(|t| t.trim_end_matches(':'));
        if title_id == Some(stem) {
            out.insert(stem.to_string());
        }
        for line in text.lines() {
            out.extend(defined_rules_at(line));
        }
    }
    out
}

/// JSON punctuation turned into spaces, so the cleanroom scanner (which splits on whitespace)
/// sees a fingerprint that sits inside a quoted JSON string.
fn scrub(line: &str) -> String {
    line.chars()
        .map(|c| {
            if matches!(c, '"' | ',' | ':' | '{' | '}' | '[' | ']') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Validate every `(file name, text)` pair. `rules` are the spec rule IDs; `path_kind` tells
/// whether an `impl_at` path is a file, a directory, or absent.
pub fn check_files(
    files: &[(String, String)],
    rules: &BTreeSet<String>,
    path_kind: &dyn Fn(&str) -> PathKind,
) -> Checked {
    let mut checked = Checked::default();
    for (file, text) in files {
        let stem = file.strip_suffix(".jsonl").unwrap_or(file);
        let mut here: Vec<Entry> = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = i.saturating_add(1);
            if raw.trim().is_empty() {
                continue;
            }
            if let Some(what) = cleanroom::line_violation(&scrub(raw)) {
                checked
                    .errors
                    .push(format!("{file}:{line}: decompiler fingerprint ({what})"));
                continue;
            }
            let value: Value = match serde_json::from_str(raw) {
                Ok(v) => v,
                Err(e) => {
                    checked.errors.push(format!("{file}:{line}: not JSON: {e}"));
                    continue;
                }
            };
            let Some(obj) = value.as_object() else {
                checked
                    .errors
                    .push(format!("{file}:{line}: not a JSON object"));
                continue;
            };
            let (entry, msgs) = parse_entry(file, line, stem, obj, rules, path_kind);
            checked
                .errors
                .extend(msgs.into_iter().map(|m| format!("{file}:{line}: {m}")));
            if let Some(entry) = entry {
                here.push(entry);
            }
        }
        // Sorted by address, one entry per address within the file.
        for pair in here.windows(2) {
            if let [a, b] = pair {
                if b.addr < a.addr {
                    checked.errors.push(format!(
                        "{file}:{}: out of address order (after line {})",
                        b.line, a.line
                    ));
                } else if b.addr == a.addr {
                    checked.errors.push(format!(
                        "{file}:{}: address {} repeats line {} of this file",
                        b.line, b.addr, a.line
                    ));
                }
            }
        }
        checked.entries.extend(here);
    }
    // One entry per address across all files.
    let mut first: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for e in &checked.entries {
        match first.get(&e.addr) {
            Some((prev_file, prev_line)) if prev_file != &e.file => {
                checked.errors.push(format!(
                    "{}:{}: address {} conflicts with {}:{} (one entry per address)",
                    e.file, e.line, e.addr, prev_file, prev_line
                ));
            }
            Some(_) => {}
            None => {
                first.insert(e.addr.clone(), (e.file.clone(), e.line));
            }
        }
    }
    checked
}

fn get_str(obj: &Map<String, Value>, key: &str, msgs: &mut Vec<String>) -> Option<String> {
    match obj.get(key) {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(_) => {
            msgs.push(format!("`{key}` must be a non-empty string"));
            None
        }
    }
}

fn get_strs(obj: &Map<String, Value>, key: &str, msgs: &mut Vec<String>) -> Option<Vec<String>> {
    let value = obj.get(key)?;
    let Value::Array(items) = value else {
        msgs.push(format!("`{key}` must be an array"));
        return None;
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) if !s.trim().is_empty() => out.push(s.clone()),
            _ => {
                msgs.push(format!("`{key}` must hold non-empty strings"));
                return None;
            }
        }
    }
    Some(out)
}

fn get_addrs(obj: &Map<String, Value>, key: &str, msgs: &mut Vec<String>) -> Option<Vec<String>> {
    let items = get_strs(obj, key, msgs)?;
    if let Some(bad) = items.iter().find(|a| !is_addr(a)) {
        msgs.push(format!(
            "`{key}` holds `{bad}`, not an address (0x + 8 uppercase hex)"
        ));
        return None;
    }
    Some(items)
}

fn one_of(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    msgs: &mut Vec<String>,
) -> Option<String> {
    let s = get_str(obj, key, msgs)?;
    if allowed.contains(&s.as_str()) {
        Some(s)
    } else {
        msgs.push(format!(
            "`{key}` is `{s}`; expected one of {}",
            allowed.join(", ")
        ));
        None
    }
}

/// One line's object: its fields, or the messages that say why it is not an entry.
fn parse_entry(
    file: &str,
    line: usize,
    stem: &str,
    obj: &Map<String, Value>,
    rules: &BTreeSet<String>,
    path_kind: &dyn Fn(&str) -> PathKind,
) -> (Option<Entry>, Vec<String>) {
    let mut msgs = Vec::new();
    for key in obj.keys() {
        if !REQUIRED.contains(&key.as_str()) && !OPTIONAL.contains(&key.as_str()) {
            msgs.push(format!("unknown field `{key}`"));
        }
    }
    for key in REQUIRED {
        if !obj.contains_key(*key) {
            msgs.push(format!("missing field `{key}`"));
        }
    }

    let addr = get_str(obj, "addr", &mut msgs);
    if let Some(a) = &addr {
        if !is_addr(a) {
            msgs.push(format!("`addr` `{a}` is not 0x + 8 uppercase hex"));
        }
    }
    let name = get_str(obj, "name", &mut msgs);
    if let Some(n) = &name {
        if !is_snake(n) {
            msgs.push(format!("`name` `{n}` is not lowercase snake_case"));
        }
    }
    let area = get_str(obj, "area", &mut msgs);
    if let Some(a) = &area {
        if a != stem {
            msgs.push(format!("`area` `{a}` does not match the file `{stem}`"));
        }
    }
    let role = get_str(obj, "role", &mut msgs);
    let reads = get_strs(obj, "reads", &mut msgs);
    let writes = get_strs(obj, "writes", &mut msgs);
    // Optional: a malformed value is reported by its getter; an absent one is empty.
    let calls = get_addrs(obj, "calls", &mut msgs);
    let called_by = get_addrs(obj, "called_by", &mut msgs);
    let tags = get_strs(obj, "tags", &mut msgs).unwrap_or_default();
    // A scanner that reads the decompiled signature line reports the entry's own address as a
    // call. It is not one: the call graph is for other functions (reach and fan-in); a recursive
    // function says so in `role` instead.
    if let Some(a) = &addr {
        for (key, list) in [("calls", &calls), ("called_by", &called_by)] {
            if list
                .as_ref()
                .is_some_and(|list| list.iter().any(|x| x == a))
            {
                msgs.push(format!(
                    "`{key}` holds the entry's own address `{a}` (the signature line, not a call); \
                     state recursion in `role`"
                ));
            }
        }
    }

    let rule = match obj.get("rule") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if rules.contains(s) => Some(s.clone()),
        Some(Value::String(s)) => {
            msgs.push(format!(
                "`rule` `{s}` is not a rule ID heading in docs/spec"
            ));
            None
        }
        Some(_) => {
            msgs.push("`rule` must be a spec rule ID or null".to_string());
            None
        }
    };
    let status = one_of(obj, "status", STATUSES, &mut msgs);
    let source = one_of(obj, "source", SOURCES, &mut msgs);
    let implementation = one_of(obj, "impl", IMPLS, &mut msgs);

    let impl_at = match obj.get("impl_at") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            msgs.push("`impl_at` must be a path string or null".to_string());
            None
        }
    };
    if let Some(imp) = &implementation {
        let has_code = imp == "yes" || imp == "partial";
        match (&impl_at, has_code) {
            (None, true) => msgs.push(format!("`impl_at` is required when `impl` is `{imp}`")),
            (Some(p), true) => match path_kind(p) {
                PathKind::Missing => {
                    msgs.push(format!("`impl_at` `{p}` does not exist in the tree"));
                }
                PathKind::Dir => msgs.push(format!(
                    "`impl_at` `{p}` is a directory; name the file that implements it"
                )),
                PathKind::File => {}
            },
            (Some(_), false) => {
                msgs.push(format!(
                    "`impl_at` is only for `impl` yes or partial, not `{imp}`"
                ));
            }
            _ => {}
        }
    }
    get_str(obj, "by", &mut msgs);

    // Every required field must have parsed; `reads`, `writes`, `source` and `by` are checked
    // above and not kept.
    let (
        Some(addr),
        Some(name),
        Some(area),
        Some(role),
        Some(_),
        Some(_),
        Some(status),
        Some(_),
        Some(implementation),
    ) = (
        addr,
        name,
        area,
        role,
        reads,
        writes,
        status,
        source,
        implementation,
    )
    else {
        return (None, msgs);
    };
    if !msgs.is_empty() {
        return (None, msgs);
    }
    let entry = Entry {
        file: file.to_string(),
        line,
        addr,
        name,
        area,
        role,
        rule,
        status,
        implementation,
        impl_at,
        tags,
    };
    (Some(entry), msgs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fingerprint assembled at run time, so this file never contains one.
    fn fingerprint() -> String {
        ['F', 'U', 'N', '_', '0', '0', '6', 'F', '0', 'E', 'F']
            .iter()
            .collect()
    }

    fn line(addr: &str, extra: &str) -> String {
        format!(
            "{{\"addr\":\"{addr}\",\"name\":\"figure_job_dispatch\",\"area\":\"fig-job\",\
             \"role\":\"decides the next job\",\"reads\":[\"job record +0x2A\"],\
             \"writes\":[\"figure job\"],\"calls\":[\"0x006DF980\"],\"called_by\":[],\
             \"rule\":\"FIG-JOB-15\",\"status\":\"settled\",\"source\":\"decomp\",\
             \"impl\":\"no\"{extra}}}"
        )
    }

    fn rules() -> BTreeSet<String> {
        ["FIG-JOB-15".to_string()].into_iter().collect()
    }

    fn check(text: &str) -> Checked {
        let files = vec![("fig-job.jsonl".to_string(), text.to_string())];
        check_files(&files, &rules(), &|_| PathKind::File)
    }

    #[test]
    fn a_valid_entry_passes() {
        let c = check(&line("0x006F0EF0", ""));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert_eq!(c.entries.len(), 1);
    }

    #[test]
    fn a_decompiler_fingerprint_in_a_role_is_refused() {
        let text = line("0x006F0EF0", "").replace("decides the next job", &fingerprint());
        let c = check(&text);
        assert!(c.entries.is_empty());
        assert!(
            c.errors.iter().any(|e| e.contains("fingerprint")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn an_unknown_rule_is_refused() {
        let text = line("0x006F0EF0", "").replace("FIG-JOB-15", "NOPE-99");
        let c = check(&text);
        assert!(
            c.errors.iter().any(|e| e.contains("NOPE-99")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn bad_address_and_bad_name_are_refused() {
        let c = check(&line("0x6f0ef0", "").replace("figure_job_dispatch", "FigureJob"));
        assert!(
            c.errors.iter().any(|e| e.contains("not 0x + 8")),
            "{:?}",
            c.errors
        );
        assert!(
            c.errors.iter().any(|e| e.contains("snake_case")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn missing_field_and_unknown_field_are_refused() {
        let text = line("0x006F0EF0", ",\"colour\":\"red\"")
            .replace("\"role\":\"decides the next job\",", "");
        let c = check(&text);
        assert!(
            c.errors.iter().any(|e| e.contains("missing field `role`")),
            "{:?}",
            c.errors
        );
        assert!(
            c.errors
                .iter()
                .any(|e| e.contains("unknown field `colour`")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn impl_yes_needs_an_existing_impl_at() {
        let text = line("0x006F0EF0", "").replace("\"impl\":\"no\"", "\"impl\":\"yes\"");
        let c = check(&text);
        assert!(
            c.errors.iter().any(|e| e.contains("`impl_at` is required")),
            "{:?}",
            c.errors
        );
        let text = text.replacen('}', ",\"impl_at\":\"crates/x.rs\"}", 1);
        let files = vec![("fig-job.jsonl".to_string(), text)];
        let c = check_files(&files, &rules(), &|_| PathKind::Missing);
        assert!(
            c.errors.iter().any(|e| e.contains("does not exist")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn impl_at_must_be_a_file_not_a_directory() {
        let text = line("0x006F0EF0", "").replace("\"impl\":\"no\"", "\"impl\":\"yes\"");
        let text = text.replacen('}', ",\"impl_at\":\"crates/sf-ui\"}", 1);
        let files = vec![("fig-job.jsonl".to_string(), text)];
        let c = check_files(&files, &rules(), &|_| PathKind::Dir);
        assert!(
            c.errors.iter().any(|e| e.contains("is a directory")),
            "{:?}",
            c.errors
        );
        assert!(c.entries.is_empty());
    }

    #[test]
    fn a_self_reference_is_refused() {
        for key in ["calls", "called_by"] {
            let text = line("0x006F0EF0", "").replace(
                if key == "calls" {
                    "\"calls\":[\"0x006DF980\"]"
                } else {
                    "\"called_by\":[]"
                },
                &format!("\"{key}\":[\"0x006F0EF0\"]"),
            );
            let c = check(&text);
            assert!(
                c.errors.iter().any(|e| e.contains("entry's own address")),
                "{key}: {:?}",
                c.errors
            );
            assert!(c.entries.is_empty(), "{key}: {:?}", c.errors);
        }
    }

    #[test]
    fn order_duplicates_and_cross_file_conflicts_are_refused() {
        let unsorted = format!("{}\n{}\n", line("0x006F1000", ""), line("0x006F0EF0", ""));
        let c = check(&unsorted);
        assert!(
            c.errors.iter().any(|e| e.contains("out of address order")),
            "{:?}",
            c.errors
        );

        let twice = format!("{}\n{}\n", line("0x006F0EF0", ""), line("0x006F0EF0", ""));
        let c = check(&twice);
        assert!(
            c.errors.iter().any(|e| e.contains("repeats line")),
            "{:?}",
            c.errors
        );

        let ui_copy = line("0x006F0EF0", "").replace("\"area\":\"fig-job\"", "\"area\":\"ui\"");
        let files = vec![
            ("fig-job.jsonl".to_string(), line("0x006F0EF0", "")),
            ("ui.jsonl".to_string(), ui_copy),
        ];
        let c = check_files(&files, &rules(), &|_| PathKind::File);
        assert!(
            c.errors.iter().any(|e| e.contains("conflicts with")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn area_must_match_the_file_name() {
        let files = vec![("rts.jsonl".to_string(), line("0x006F0EF0", ""))];
        let c = check_files(&files, &rules(), &|_| PathKind::File);
        assert!(
            c.errors
                .iter()
                .any(|e| e.contains("does not match the file")),
            "{:?}",
            c.errors
        );
    }

    #[test]
    fn spec_headings_give_the_rule_ids() {
        let spec =
            "# X\n### FIG-JOB-15 - a rule\n### Round 4 (r42) - not a rule\n### AI-01-27a - x\n";
        let ids = spec_rule_ids(&[("FIG-JOB.md".to_string(), spec.to_string())]);
        assert!(ids.contains("FIG-JOB-15"));
        assert!(ids.contains("AI-01-27a"));
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn every_definition_form_gives_a_rule_id() {
        let spec = "## AI-01-01 — The objects\n\
                    #### RTS-01-T1: a table test\n\
                    **UI-01-66, round 2 (owner review).**\n\
                    - **MOD-02-1** A custom campaign\n\
                    * **CAMPAIGN-01-20-cloak** the cloak\n\
                    | RACE-01-18 | the race row | \n\
                    | **RACE-01-06** | bold cell |\n\
                    > **PLAY-01-04** quoted\n\
                    ## The row and its accessors (RACE-01-01)\n\
                    ### RTS-01-15 - Commands in the game (UI-01-45)\n";
        let ids = spec_rule_ids(&[("x.md".to_string(), spec.to_string())]);
        assert!(
            !ids.contains("UI-01-45"),
            "a cross-reference is not a definition: {ids:?}"
        );
        for id in [
            "AI-01-01",
            "RTS-01-T1",
            "UI-01-66",
            "MOD-02-1",
            "CAMPAIGN-01-20-cloak",
            "RACE-01-18",
            "RACE-01-06",
            "PLAY-01-04",
            "RACE-01-01",
            "RTS-01-15",
        ] {
            assert!(ids.contains(id), "{id} missing from {ids:?}");
        }
        assert_eq!(ids.len(), 10, "{ids:?}");
    }

    #[test]
    fn mid_line_citations_and_section_numbers_are_not_definitions() {
        let spec = "# AI-01 — the file title\n\
                    ## AI-01 section\n\
                    See RACE-01-18 and **UI-01-53** for the cited rule.\n\
                    Prose: FIG-JOB-15 states it.\n\
                    - T-001 a trace tag\n\
                    | PP-2a | slot |\n";
        let ids = spec_rule_ids(&[("x.md".to_string(), spec.to_string())]);
        assert!(ids.is_empty(), "{ids:?}");
    }

    #[test]
    fn a_spec_title_names_the_spec_only_when_it_is_the_file_name() {
        let title = "# FIG-JOB - the job system\n## What it is\n";
        let ids = spec_rule_ids(&[("FIG-JOB.md".to_string(), title.to_string())]);
        assert!(ids.contains("FIG-JOB"), "{ids:?}");
        let ids = spec_rule_ids(&[("OTHER.md".to_string(), title.to_string())]);
        assert!(ids.is_empty(), "{ids:?}");
    }
}
