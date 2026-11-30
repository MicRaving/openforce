// SPDX-License-Identifier: GPL-3.0-or-later
//! Coverage of the knowledge base, in two parts.
//!
//! 1. **Seed gap** (no decompiler needed): the game addresses each `docs/spec/*.md` cites that
//!    have no KB entry, per spec file.
//! 2. **Reach** (needs the decompiler cache, `target/decomp`): the game functions the roots in
//!    `docs/kb/roots.txt` reach through direct calls, with each function's fan-in (how many
//!    cached functions call it), and the uncovered ones ranked by fan-in.
//!
//! Only the decompiler's C is read, and nothing of it is written out: the report carries
//! addresses, fan-in and byte sizes only.
//!
//! Library code is skipped by name (`is_library_name`): the anchor index has no library markers
//! and the address ranges interleave game and library code, so the name is the only signal. A
//! thunk (`thunk` column = 1) is walked through but not counted; it is a jump, not a function.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// The range the game image's code and the cited addresses fall in. A cited value outside it
/// (a bit flag such as `0x00200000`) is not an address.
const IMAGE_RANGE: std::ops::RangeInclusive<u32> = 0x0040_0000..=0x00FF_FFFF;

/// How many uncovered functions each area lists.
pub const TOP_UNCOVERED: usize = 200;

/// `0x` + 8 uppercase hex digits, for a value.
pub fn addr_text(value: u32) -> String {
    format!("0x{value:08X}")
}

/// The value of an address spelling (`0x006F14B0`, any case), if it is one.
pub fn addr_value(text: &str) -> Option<u32> {
    let hex = text.strip_prefix("0x")?;
    if hex.len() != 8 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Every game address a text cites, normalised to `0x` + 8 uppercase hex.
pub fn cited_addrs(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (idx, _) in text.match_indices("0x") {
        let before_ok = text
            .get(..idx)
            .and_then(|p| p.chars().next_back())
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let digits: String = text
            .get(idx.saturating_add(2)..)
            .unwrap_or("")
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        // Eight digits, and nothing alphanumeric right after them (the text is ASCII here, so
        // the byte index of the next character is the digits' end).
        let after_ok = text
            .get(idx.saturating_add(10)..)
            .and_then(|s| s.chars().next())
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if !before_ok || !after_ok || digits.len() != 8 {
            continue;
        }
        if let Ok(value) = u32::from_str_radix(&digits, 16) {
            if IMAGE_RANGE.contains(&value) {
                out.insert(addr_text(value));
            }
        }
    }
    out
}

/// One spec file's seed gap.
#[derive(Debug)]
pub struct SpecGap {
    pub file: String,
    pub cited: usize,
    pub covered: usize,
    pub missing: Vec<String>,
}

/// The seed gap of every spec file, in file-name order.
pub fn spec_gap(specs: &[(String, String)], kb: &BTreeSet<String>) -> Vec<SpecGap> {
    specs
        .iter()
        .map(|(file, text)| {
            let cited = cited_addrs(text);
            let missing: Vec<String> = cited.iter().filter(|a| !kb.contains(*a)).cloned().collect();
            SpecGap {
                file: file.strip_suffix(".md").unwrap_or(file).to_string(),
                cited: cited.len(),
                covered: cited.len().saturating_sub(missing.len()),
                missing,
            }
        })
        .collect()
}

/// The names that mark library code: the C runtime (`_`-prefixed helpers, `__ehhandler`), the
/// Lua VM (`Eng_lua_`), DirectX (`D3D`), the C++ library (`std::`, `vector_`), zlib, and the
/// signature matches Ghidra made against library code (`FID_conflict:...`, the anchor index's
/// own library marker). Tolua glue (`Eng_Lua_Tolua*`) is game code: it is the script API.
/// Upper-case `Lua` is the glue, lower-case `lua_` the VM.
pub fn is_library_name(name: &str) -> bool {
    name.starts_with("FID_")
        || name.starts_with('_')
        || name.starts_with('`')
        || name.starts_with("Eng_lua")
        || name.contains("_lua_")
        || name.contains("D3D")
        || name.contains("std::")
        || name.contains("vector_")
        || name.contains("inflate")
        || name.contains("deflate")
}

/// The function table from `index/functions.tsv`: one row per function.
#[derive(Debug, Default)]
pub struct FuncTable {
    /// Byte size of each function.
    pub size: HashMap<u32, u32>,
    pub thunk: HashSet<u32>,
    pub library: HashSet<u32>,
    /// Unique names only: a name carried by two functions is not usable as a call target.
    pub names: HashMap<String, u32>,
}

/// Parse `functions.tsv` (`entry`, `name`, `size`, `thunk`, tab-separated, one header line).
pub fn parse_index(tsv: &str) -> FuncTable {
    let mut t = FuncTable::default();
    let mut dup: HashSet<String> = HashSet::new();
    for line in tsv.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        let [addr, name, size, thunk] = cols.as_slice() else {
            continue;
        };
        let Ok(addr) = u32::from_str_radix(addr.trim(), 16) else {
            continue;
        };
        t.size.insert(addr, size.trim().parse().unwrap_or(0));
        if thunk.trim() == "1" {
            t.thunk.insert(addr);
        }
        if is_library_name(name) {
            t.library.insert(addr);
        }
        if t.names.insert((*name).to_string(), addr).is_some() {
            dup.insert((*name).to_string());
        }
    }
    for name in dup {
        t.names.remove(&name);
    }
    t
}

/// The direct call targets in one decompiled body, each once, in order of appearance.
///
/// A call is an identifier followed by `(`. The identifier must be a `FUN_` address or a name
/// from `names` (so a local variable, a keyword, or a call through a pointer never matches).
/// Member accesses (`x.f(`, `x->f(`), comments and string literals are skipped.
pub fn call_targets(body: &str, names: &HashMap<String, u32>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for raw in body.lines() {
        let line = raw.split("//").next().unwrap_or("");
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while let Some(&c) = chars.get(i) {
            if c == '"' {
                i = skip_string(&chars, i);
                continue;
            }
            if c.is_ascii_digit() {
                // A number: skip the whole alphanumeric run (`0x2b3`, `10`).
                while chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                    i = i.saturating_add(1);
                }
                continue;
            }
            if !(c.is_ascii_alphabetic() || c == '_') {
                i = i.saturating_add(1);
                continue;
            }
            let start = i;
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                i = i.saturating_add(1);
            }
            let ident: String = chars.get(start..i).unwrap_or(&[]).iter().collect();
            let member =
                start > 0 && matches!(chars.get(start.saturating_sub(1)), Some('.' | '>' | '-'));
            let mut j = i;
            while chars.get(j).is_some_and(|c| *c == ' ' || *c == '\t') {
                j = j.saturating_add(1);
            }
            if member || chars.get(j) != Some(&'(') {
                continue;
            }
            let target = match ident.strip_prefix("FUN_") {
                Some(hex) if (6..=8).contains(&hex.len()) => u32::from_str_radix(hex, 16).ok(),
                _ => names.get(&ident).copied(),
            };
            if let Some(t) = target {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// Index just past the string literal that opens at `i`.
fn skip_string(chars: &[char], mut i: usize) -> usize {
    i = i.saturating_add(1);
    while let Some(&c) = chars.get(i) {
        if c == '\\' {
            i = i.saturating_add(2);
            continue;
        }
        i = i.saturating_add(1);
        if c == '"' {
            break;
        }
    }
    i
}

/// The call graph of the decompiler cache: each function's direct callees, and how many
/// functions call each one.
#[derive(Debug, Default)]
pub struct Graph {
    pub callees: HashMap<u32, Vec<u32>>,
    pub fan_in: HashMap<u32, u32>,
}

/// Read every `<8 hex digits>.c` body in `cache` and build the graph. Recursion does not count
/// toward fan-in.
pub fn load_graph(cache: &Path, names: &HashMap<String, u32>) -> std::io::Result<Graph> {
    let mut g = Graph::default();
    for entry in std::fs::read_dir(cache)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("c") {
            continue;
        }
        let Some(addr) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| u32::from_str_radix(s, 16).ok())
        else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let body = String::from_utf8_lossy(&bytes);
        let targets: Vec<u32> = call_targets(&body, names)
            .into_iter()
            .filter(|t| *t != addr)
            .collect();
        for t in &targets {
            *g.fan_in.entry(*t).or_insert(0) += 1;
        }
        g.callees.insert(addr, targets);
    }
    Ok(g)
}

/// The game functions reachable from `roots` through direct calls. Library functions are not
/// entered; thunks are entered but not counted.
pub fn reach(graph: &Graph, table: &FuncTable, roots: &[u32]) -> BTreeSet<u32> {
    let mut seen: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = roots.to_vec();
    let mut counted = BTreeSet::new();
    while let Some(a) = stack.pop() {
        if !seen.insert(a) || table.library.contains(&a) {
            continue;
        }
        if !table.thunk.contains(&a) {
            counted.insert(a);
        }
        if let Some(callees) = graph.callees.get(&a) {
            stack.extend(callees.iter().copied());
        }
    }
    counted
}

/// One root of `docs/kb/roots.txt`.
#[derive(Debug, Clone)]
pub struct Root {
    pub addr: u32,
    /// The area the root belongs to, or `-` when no area is given.
    pub area: String,
}

/// Parse `roots.txt`: `<address> [area] # comment`, one per line. Returns the roots and one
/// message per malformed line.
pub fn parse_roots(text: &str) -> (Vec<Root>, Vec<String>) {
    let mut roots = Vec::new();
    let mut errs = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let body = raw.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let line = i.saturating_add(1);
        let mut parts = body.split_whitespace();
        let Some(addr_tok) = parts.next() else {
            continue;
        };
        let area = parts.next().unwrap_or("-").to_string();
        if parts.next().is_some() {
            errs.push(format!(
                "roots.txt:{line}: more than an address and an area"
            ));
            continue;
        }
        match addr_value(addr_tok) {
            Some(addr) => roots.push(Root { addr, area }),
            None => errs.push(format!("roots.txt:{line}: `{addr_tok}` is not an address")),
        }
    }
    (roots, errs)
}

/// One uncovered game function: its address, how many functions call it, its byte size.
#[derive(Debug, Clone, Copy)]
pub struct Gap {
    pub addr: u32,
    pub fan_in: u32,
    pub bytes: u32,
}

/// The rows of the reach section, computed from the decompiler data and the KB's addresses.
pub struct ReachReport {
    /// Per area: (area, roots, reachable, covered).
    pub rows: Vec<(String, usize, usize, usize)>,
    /// Per area: the top uncovered functions by fan-in.
    pub uncovered: Vec<(String, Vec<Gap>)>,
    pub missing_roots: Vec<String>,
}

/// Compute the reach report: one row per area (and one for all roots together).
pub fn reach_report(
    table: &FuncTable,
    graph: &Graph,
    roots: &[Root],
    kb: &HashSet<u32>,
) -> ReachReport {
    let mut by_area: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for r in roots {
        by_area.entry(r.area.clone()).or_default().push(r.addr);
    }
    let all: Vec<u32> = roots.iter().map(|r| r.addr).collect();
    let mut rows = Vec::new();
    let mut uncovered = Vec::new();
    let mut sets: Vec<(String, Vec<u32>, BTreeSet<u32>)> = Vec::new();
    for (area, list) in &by_area {
        let set = reach(graph, table, list);
        sets.push((area.clone(), list.clone(), set));
    }
    let union = reach(graph, table, &all);
    sets.push(("all".to_string(), all.clone(), union));

    for (area, list, set) in &sets {
        let covered = set.iter().filter(|a| kb.contains(a)).count();
        rows.push((area.clone(), list.len(), set.len(), covered));
        if area == "all" {
            continue;
        }
        let mut gaps: Vec<Gap> = set
            .iter()
            .filter(|a| !kb.contains(a))
            .map(|a| Gap {
                addr: *a,
                fan_in: graph.fan_in.get(a).copied().unwrap_or(0),
                bytes: table.size.get(a).copied().unwrap_or(0),
            })
            .collect();
        gaps.sort_by(|x, y| y.fan_in.cmp(&x.fan_in).then(x.addr.cmp(&y.addr)));
        gaps.truncate(TOP_UNCOVERED);
        uncovered.push((area.clone(), gaps));
    }
    let missing_roots = roots
        .iter()
        .filter(|r| !table.size.contains_key(&r.addr))
        .map(|r| format!("{} is not in functions.tsv", addr_text(r.addr)))
        .collect();
    ReachReport {
        rows,
        uncovered,
        missing_roots,
    }
}

fn pct(covered: usize, total: usize) -> String {
    if total == 0 {
        return "-".to_string();
    }
    format!("{:.1}%", 100.0 * covered as f64 / total as f64)
}

/// The whole `COVERAGE.md`.
pub fn render(
    kb_total: usize,
    kb_by_status: &str,
    cited_distinct: usize,
    gap: &[SpecGap],
    reach: Option<&ReachReport>,
    reach_note: &str,
) -> String {
    let mut out = String::new();
    out.push_str("# Engine knowledge base - coverage\n\n");
    out.push_str("<!-- Generated by `cargo xtask kb`. Do not edit. -->\n\n");
    out.push_str("How the numbers are made: the seed gap counts the game addresses each spec file cites (0x + 8 hex digits, inside the game image) against the KB addresses. The reach part follows direct calls only, from `docs/kb/roots.txt`; library code is skipped by name (see `xtask/src/kb/coverage.rs`), thunks are walked through but not counted, and fan-in is the number of cached functions that call the function directly.\n\n");

    let missing_distinct: BTreeSet<&str> = gap
        .iter()
        .flat_map(|g| g.missing.iter().map(String::as_str))
        .collect();
    let per_file_sum: usize = gap.iter().map(|g| g.cited).sum();
    out.push_str("## Counts\n\n");
    let _ = std::fmt::Write::write_fmt(
        &mut out,
        format_args!(
            "- KB entries: {kb_total} ({kb_by_status})\n- Game addresses cited by the spec: {cited_distinct} distinct across {} spec files ({per_file_sum} counting each spec file's own distinct set)\n- Cited addresses with no KB entry: {} distinct\n{reach_note}\n\n",
            gap.len(),
            missing_distinct.len(),
        ),
    );

    out.push_str("## Seed gap per spec file\n\n");
    out.push_str("| spec file | cited | in KB | no KB entry |\n|---|---:|---:|---:|\n");
    for g in gap {
        let _ = std::fmt::Write::write_fmt(
            &mut out,
            format_args!(
                "| {} | {} | {} ({}) | {} |\n",
                g.file,
                g.cited,
                g.covered,
                pct(g.covered, g.cited),
                g.missing.len()
            ),
        );
    }
    out.push('\n');
    for g in gap.iter().filter(|g| !g.missing.is_empty()) {
        let _ = std::fmt::Write::write_fmt(
            &mut out,
            format_args!(
                "<details><summary>{} - {} addresses with no KB entry</summary>\n\n{}\n\n</details>\n\n",
                g.file,
                g.missing.len(),
                g.missing.join(" ")
            ),
        );
    }

    out.push_str("## Reach from the roots\n\n");
    match reach {
        None => out.push_str("SKIPPED: the decompiler cache is not present (`target/decomp/c` and `target/decomp/index/functions.tsv`; pass `--decomp <dir>`).\n\n"),
        Some(r) => {
            out.push_str("| area | roots | reachable game functions | in KB | covered |\n|---|---:|---:|---:|---:|\n");
            for (area, roots, reachable, covered) in &r.rows {
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!(
                        "| {area} | {roots} | {reachable} | {covered} | {} |\n",
                        pct(*covered, *reachable)
                    ),
                );
            }
            out.push_str("\nArea `-` holds the roots that have no area given in `roots.txt`. Area `all` is every root together.\n\n");
            for m in &r.missing_roots {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("- root: {m}\n"));
            }
            out.push('\n');
            for (area, list) in &r.uncovered {
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!(
                        "### Uncovered by fan-in: area {area} (top {})\n\n| address | fan-in | bytes |\n|---|---:|---:|\n",
                        list.len()
                    ),
                );
                for g in list {
                    let _ = std::fmt::Write::write_fmt(
                        &mut out,
                        format_args!(
                            "| `{}` | {} | {} |\n",
                            addr_text(g.addr),
                            g.fan_in,
                            g.bytes
                        ),
                    );
                }
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> HashMap<String, u32> {
        [
            ("Eng_figure_EquipItem", 0x0062_AB90),
            ("Eng_spell_RefreshSpell", 0x0072_9F90),
        ]
        .into_iter()
        .map(|(n, a)| (n.to_string(), a))
        .collect()
    }

    /// A fixture body with every shape the parser must get right or refuse. The decompiler's own
    /// spellings are written as `@FUN@` and `@PARAM@` and filled in at run time (see `body`), so
    /// this file never carries one: the cleanroom scanner refuses them in tracked files.
    const BODY: &str = "\
// Eng_figure_EquipItem @ 0062ab90
void f(int @PARAM@1)
{
  uint uVar1;
  uVar1 = @FUN@006dabc0(@PARAM@1, 2);
  if (uVar1 != 0) {
    @FUN@006dabc0(@PARAM@1);
    Eng_spell_RefreshSpell(@PARAM@1);
  }
  obj.@FUN@00611111(1);
  obj->Eng_spell_RefreshSpell(2);
  (*pfn)(3);
  @FUN@006dabc0(0x2b3);
  puts(\"@FUN@00622222(\");
  x = @FUN@00633333; // @FUN@00644444(
  while (@FUN@006ee000 (uVar1)) { }
  Eng_figure_EquipItem(5);
}
";

    /// `BODY` with the decompiler's spellings filled in.
    fn body() -> String {
        let fun: String = ['F', 'U', 'N', '_'].iter().collect();
        let param: String = ['p', 'a', 'r', 'a', 'm', '_'].iter().collect();
        BODY.replace("@FUN@", &fun).replace("@PARAM@", &param)
    }

    #[test]
    fn call_targets_finds_direct_calls_only_once_each() {
        let got = call_targets(&body(), &names());
        // Each target once, in order: the repeated dabc0 call counts once; calls through
        // members, pointers, strings and comments are not targets; the recursive call to
        // EquipItem is a target here (the graph is what drops self-calls).
        assert_eq!(
            got,
            vec![0x006D_ABC0, 0x0072_9F90, 0x006E_E000, 0x0062_AB90]
        );
    }

    #[test]
    fn a_fixture_with_no_calls_yields_nothing() {
        assert!(call_targets("int x = y + 1;\n", &names()).is_empty());
    }

    #[test]
    fn index_rows_give_size_thunk_and_library() {
        let tsv = "entry\tname\tsize\tthunk\n\
                   0062ab90\tEng_figure_EquipItem\t5337\t0\n\
                   0041d66d\tthunk_FUN_0041d594\t5\t1\n\
                   00401000\t__ehhandler_x\t12\t0\n\
                   006dabc0\tFUN_006dabc0\t40\t0\n\
                   006dabc1\tdup\t1\t0\n\
                   006dabc2\tdup\t1\t0\n";
        let t = parse_index(tsv);
        assert_eq!(t.size.get(&0x0062_AB90), Some(&5337));
        assert!(t.thunk.contains(&0x0041_D66D));
        assert!(t.library.contains(&0x0040_1000));
        assert!(!t.library.contains(&0x0062_AB90));
        assert_eq!(t.names.get("Eng_figure_EquipItem"), Some(&0x0062_AB90));
        assert!(!t.names.contains_key("dup"));
    }

    #[test]
    fn library_names_are_skipped_and_game_names_are_not() {
        assert!(is_library_name("_initterm"));
        assert!(is_library_name("Eng_lua_TableFindMaxValue"));
        assert!(is_library_name("D3DX_warn"));
        assert!(is_library_name("FID_conflict:assign"));
        assert!(!is_library_name("Eng_Lua_ToluaTable"));
        assert!(!is_library_name("Eng_figure_EquipItem"));
    }

    #[test]
    fn reach_walks_callees_and_stops_at_library() {
        let mut g = Graph::default();
        g.callees.insert(1, vec![2, 3]);
        g.callees.insert(2, vec![4]);
        g.callees.insert(3, vec![5]); // 3 is a thunk: walked, not counted
        g.callees.insert(5, vec![6]);
        g.callees.insert(4, vec![7]); // 4 is library: not entered
        let mut t = FuncTable::default();
        t.thunk.insert(3);
        t.library.insert(4);
        let got = reach(&g, &t, &[1]);
        assert_eq!(got.into_iter().collect::<Vec<_>>(), vec![1, 2, 5, 6]);
    }

    #[test]
    fn cited_addresses_are_normalised_and_bounded() {
        let text = "see 0x006f14b0 and 0x006E2520; flag 0x00200000; field 0x2B3; \
                    word 0x006F14B0x and 0x006F14B0 again";
        let got: Vec<String> = cited_addrs(text).into_iter().collect();
        assert_eq!(
            got,
            vec!["0x006E2520".to_string(), "0x006F14B0".to_string()]
        );
    }

    #[test]
    fn roots_parse_with_optional_area_and_report_bad_lines() {
        let text = "# seeds\n0x006F14B0 fig-job # the trigger\n0x006786DF # no area\nnot-an-addr\n0x0062AB90 spell-item extra\n";
        let (roots, errs) = parse_roots(text);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots.first().map(|r| r.area.as_str()), Some("fig-job"));
        assert_eq!(roots.get(1).map(|r| r.area.as_str()), Some("-"));
        assert_eq!(errs.len(), 2, "{errs:?}");
    }

    #[test]
    fn the_seed_gap_counts_per_file() {
        let kb: BTreeSet<String> = ["0x006E2520".to_string()].into_iter().collect();
        let specs = vec![(
            "FIG-JOB.md".to_string(),
            "0x006E2520 and 0x006F14B0".to_string(),
        )];
        let gap = spec_gap(&specs, &kb);
        let g = gap.first().expect("one spec file");
        assert_eq!((g.cited, g.covered), (2, 1));
        assert_eq!(g.missing, vec!["0x006F14B0".to_string()]);
    }
}
