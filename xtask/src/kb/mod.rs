// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask kb`: the engine knowledge base's tooling (`docs/kb/README.md`).
//!
//! - validate every `docs/kb/*.jsonl` (schema, addresses, order, rules, paths, fingerprints);
//! - generate `INDEX.md` and `TODO.md` from them;
//! - generate `COVERAGE.md`: the spec's seed gap, and (when the decompiler cache exists) the
//!   game functions the roots reach, ranked by fan-in.
//!
//! `--check` only validates; it is the step `cargo xtask ci` runs.

pub mod coverage;
pub mod index;
pub mod schema;

use std::path::Path;

/// The files of a directory with one extension, as `(file name, text)`, sorted by name.
fn read_dir_files(dir: &Path, ext: &str) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = entries
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some(ext))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            std::fs::read_to_string(e.path()).ok().map(|t| (name, t))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The decompiler cache, when present: `target/decomp` (or `--decomp`) with `c/` and
/// `index/functions.tsv`.
struct Decomp {
    table: coverage::FuncTable,
    graph: coverage::Graph,
}

fn load_decomp(dir: &Path) -> Result<Option<Decomp>, String> {
    let cache = dir.join("c");
    let tsv = dir.join("index").join("functions.tsv");
    if !cache.is_dir() || !tsv.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&tsv).map_err(|e| format!("{}: {e}", tsv.display()))?;
    let table = coverage::parse_index(&text);
    let graph = coverage::load_graph(&cache, &table.names)
        .map_err(|e| format!("{}: {e}", cache.display()))?;
    Ok(Some(Decomp { table, graph }))
}

/// The kind of one error line (`file:line: message`): the message with every backquoted value
/// replaced by `_`, so that `` `area` `race-row` does not match `` and `` `area` `rts-plan` ``
/// count as one kind.
fn kind_of(error: &str) -> String {
    let message = error.splitn(3, ':').nth(2).unwrap_or(error).trim();
    let mut out = String::new();
    let mut inside = false;
    for c in message.chars() {
        if c == '`' {
            if !inside {
                out.push_str("`_`");
            }
            inside = !inside;
        } else if !inside {
            out.push(c);
        }
    }
    out
}

/// The errors counted by kind and by file, most frequent first, as printed lines.
fn summary_lines(errors: &[String]) -> Vec<String> {
    let mut kinds: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut files: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for e in errors {
        *kinds.entry(kind_of(e)).or_default() += 1;
        let file = e.split(':').next().unwrap_or("?").to_string();
        *files.entry(file).or_default() += 1;
    }
    let mut out = vec!["  by kind:".to_string()];
    let mut kind_rows: Vec<(String, usize)> = kinds.into_iter().collect();
    kind_rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.extend(kind_rows.iter().map(|(k, n)| format!("    {n:>5}  {k}")));
    out.push("  by file:".to_string());
    let mut file_rows: Vec<(String, usize)> = files.into_iter().collect();
    file_rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.extend(file_rows.iter().map(|(f, n)| format!("    {n:>5}  {f}")));
    out
}

/// Whether this tree carries the research documents (`docs/kb` or `docs/spec`). The public
/// snapshot does not: it is source plus user/modder documentation, so the knowledge-base tooling
/// skips there instead of validating an empty set.
fn research_present(root: &Path) -> bool {
    root.join("docs").join("kb").is_dir() || root.join("docs").join("spec").is_dir()
}

/// Run the knowledge-base tooling. `all` prints every error (default: the first 50 and the
/// summary). Returns the process code.
pub fn run(root: &Path, check: bool, decomp: Option<&Path>, all: bool) -> i32 {
    let kb_dir = root.join("docs").join("kb");
    if !research_present(root) {
        println!(
            "[kb] SKIPPED docs/kb and docs/spec are not in this tree (public snapshot): \
             the knowledge base is development-only"
        );
        return 0;
    }
    let files = read_dir_files(&kb_dir, "jsonl");
    // The SF2 specs cite `SpellForce2.exe` addresses, which live in `docs/kb/sf2/` and are checked by
    // `cargo xtask evidence`; SF1's seed-gap report must not count them as gaps.
    let specs: Vec<(String, String)> = read_dir_files(&root.join("docs").join("spec"), "md")
        .into_iter()
        .filter(|(name, _)| !name.starts_with("SF2-"))
        .collect();
    let rules = schema::spec_rule_ids(&specs);
    let path_kind = |p: &str| {
        let path = root.join(p);
        if path.is_file() {
            schema::PathKind::File
        } else if path.is_dir() {
            schema::PathKind::Dir
        } else {
            schema::PathKind::Missing
        }
    };
    let checked = schema::check_files(&files, &rules, &path_kind);

    let roots_text = std::fs::read_to_string(kb_dir.join("roots.txt")).unwrap_or_default();
    let (roots, root_errors) = coverage::parse_roots(&roots_text);
    let mut errors = checked.errors.clone();
    errors.extend(root_errors);

    let entries = &checked.entries;
    let by_status = |s: &str| entries.iter().filter(|e| e.status == s).count();
    let detail = format!(
        "{} entries ({} settled, {} draft, {} open) in {} files",
        entries.len(),
        by_status("settled"),
        by_status("draft"),
        by_status("open"),
        files.len()
    );
    crate::report(
        "kb",
        &format!("{} errors; {detail}", errors.len()),
        errors.is_empty(),
    );
    if !errors.is_empty() {
        for line in summary_lines(&errors) {
            println!("{line}");
        }
    }
    let shown = if all { errors.len() } else { 50 };
    for e in errors.iter().take(shown) {
        println!("    {e}");
    }
    if errors.len() > shown {
        println!(
            "    . and {} more (rerun with --all)",
            errors.len().saturating_sub(shown)
        );
    }
    if !errors.is_empty() {
        println!("[kb] FAIL: nothing generated; fix the entries above");
        return 1;
    }
    if check {
        return 0;
    }

    // Generated views.
    let out_dir = kb_dir;
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        println!("[kb] FAIL cannot create {}: {e}", out_dir.display());
        return 1;
    }
    let mut write_ok = true;
    let mut write = |name: &str, text: String| {
        let path = out_dir.join(name);
        match std::fs::write(&path, text) {
            Ok(()) => println!("[kb] wrote {}", path.display()),
            Err(e) => {
                println!("[kb] FAIL cannot write {}: {e}", path.display());
                write_ok = false;
            }
        }
    };
    for (name, text) in index::index_files(entries) {
        write(&name, text);
    }
    write("TODO.md", index::todo_md(entries));

    // Coverage.
    let kb_set: std::collections::BTreeSet<String> =
        entries.iter().map(|e| e.addr.clone()).collect();
    let kb_values: std::collections::HashSet<u32> = kb_set
        .iter()
        .filter_map(|a| coverage::addr_value(a))
        .collect();
    let gap = coverage::spec_gap(&specs, &kb_set);
    let cited_distinct = specs
        .iter()
        .flat_map(|(_, text)| coverage::cited_addrs(text))
        .collect::<std::collections::BTreeSet<String>>()
        .len();
    let decomp_dir = decomp.map_or_else(|| root.join("target").join("decomp"), Path::to_path_buf);
    let (reach_report, note) = match load_decomp(&decomp_dir) {
        Ok(Some(d)) => {
            let report = coverage::reach_report(&d.table, &d.graph, &roots, &kb_values);
            let note = format!(
                "- Decompiler cache: {} functions, {} call edges read from `{}`",
                d.table.size.len(),
                d.graph.callees.values().map(Vec::len).sum::<usize>(),
                decomp_dir.display()
            );
            (Some(report), note)
        }
        Ok(None) => (
            None,
            format!(
                "- Decompiler cache: not present at `{}`; reach part skipped",
                decomp_dir.display()
            ),
        ),
        Err(e) => {
            println!("[kb] FAIL reading the decompiler cache: {e}");
            return 1;
        }
    };
    let by_status_line = format!(
        "{} settled, {} draft, {} open",
        by_status("settled"),
        by_status("draft"),
        by_status("open")
    );
    let text = coverage::render(
        entries.len(),
        &by_status_line,
        cited_distinct,
        &gap,
        reach_report.as_ref(),
        &note,
    );
    write("COVERAGE.md", text);

    let uncited: usize = gap.iter().map(|g| g.missing.len()).sum();
    println!(
        "[kb] coverage: {} spec files, {} cited addresses without an entry{}",
        gap.len(),
        uncited,
        if reach_report.is_some() {
            ""
        } else {
            " (reach skipped: no decompiler cache)"
        }
    );
    if write_ok {
        0
    } else {
        1
    }
}

/// The `ci` step: validation only.
pub fn check(root: &Path) -> bool {
    run(root, true, None, false) == 0
}

/// The self-test: the validator must refuse seeded bad input and accept a good entry.
pub fn self_test() -> Vec<(String, bool)> {
    let good = "{\"addr\":\"0x006F0EF0\",\"name\":\"figure_job_dispatch\",\"area\":\"fig-job\",\
                \"role\":\"decides the next job\",\"reads\":[],\"writes\":[],\"calls\":[],\
                \"called_by\":[],\"rule\":null,\"status\":\"open\",\"source\":\"decomp\",\
                \"impl\":\"n/a\"}";
    let fingerprint: String = ['F', 'U', 'N', '_', '0', '0', '6', 'F', '0', 'E', 'F']
        .iter()
        .collect();
    let planted = good.replace("decides the next job", &fingerprint);
    let rules = std::collections::BTreeSet::new();
    let exists = |_: &str| schema::PathKind::File;
    let check_one = |text: &str| {
        let files = vec![("fig-job.jsonl".to_string(), text.to_string())];
        schema::check_files(&files, &rules, &exists)
    };
    let planted_result = check_one(&planted);
    let good_result = check_one(good);
    let bad_rule = good.replace("\"rule\":null", "\"rule\":\"NOPE-99\"");
    let self_ref = good.replace("\"calls\":[]", "\"calls\":[\"0x006F0EF0\"]");
    let dir_impl = good
        .replace("\"impl\":\"n/a\"", "\"impl\":\"yes\"")
        .replacen('}', ",\"impl_at\":\"crates/sf-ui\"}", 1);
    let dir_check = |text: &str| {
        let files = vec![("fig-job.jsonl".to_string(), text.to_string())];
        schema::check_files(&files, &rules, &|_| schema::PathKind::Dir)
    };
    vec![
        (
            "kb validator refuses a planted decompiler fingerprint".into(),
            planted_result.entries.is_empty() && !planted_result.errors.is_empty(),
        ),
        (
            "kb validator accepts a well-formed entry".into(),
            good_result.errors.is_empty() && good_result.entries.len() == 1,
        ),
        (
            "kb validator refuses a rule absent from docs/spec".into(),
            !check_one(&bad_rule).errors.is_empty(),
        ),
        (
            "kb validator refuses an entry's own address in calls".into(),
            !check_one(&self_ref).errors.is_empty(),
        ),
        (
            "kb validator refuses a directory impl_at".into(),
            !dir_check(&dir_impl).errors.is_empty(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The public snapshot has neither `docs/kb` nor `docs/spec`, and the tooling must skip
    /// there; a half tree (one of the two) is a development tree and must not skip.
    #[test]
    fn only_a_tree_without_the_research_documents_skips() {
        let base = std::env::temp_dir().join(format!("sf-kb-presence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(!research_present(&base));
        std::fs::create_dir_all(base.join("docs").join("spec")).ok();
        assert!(research_present(&base));
        let _ = std::fs::remove_dir_all(&base);
    }
}
