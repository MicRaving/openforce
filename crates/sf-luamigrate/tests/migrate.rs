// SPDX-License-Identifier: GPL-3.0-or-later
//! The migration tool: unit cases run in both dialects (same output), and the corpus gate
//! over every shipped source (LUA-55-PLAN §6.2, test 1).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

fn run(src: &[u8]) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(5_000_000));
    if let Err(e) = sf_lua::run(&mut st, "t", src) {
        return format!("ERROR {}", e.message);
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

/// Output of the 4.0 source and of its migration; they must agree.
fn same(src: &str) -> String {
    let m = sf_luamigrate::migrate("t", src.as_bytes()).unwrap();
    let old = run(src.as_bytes());
    let new = run(m.text.as_bytes());
    assert_eq!(old, new, "source:\n{src}\nmigrated:\n{}", m.text);
    assert!(
        !old.starts_with("ERROR"),
        "{old}\nsource:\n{src}\nmigrated:\n{}",
        m.text
    );
    m.text
}

#[test]
fn plain_upvalue_becomes_a_plain_name() {
    let t = same("local a = 5 local f = function() return %a end print(f())");
    assert!(!t.contains('%') && !t.contains("(function(a)"), "{t}");
}

#[test]
fn a_reassigned_upvalue_keeps_its_frozen_value() {
    let t = same("local a = 1 local f = function() return %a end a = 2 print(f(), a)");
    assert!(t.contains("(function(a) return function"), "{t}");
}

#[test]
fn a_frozen_global_and_a_shadowed_name() {
    same("G = 7 local f = function() return %G end G = 8 print(f(), G)");
    same("local x = 1 local f = function() local x = 10 return x + %x end x = 5 print(f())");
}

#[test]
fn statement_functions_and_methods_with_captures() {
    same("local n = 3 function add(a) return a + %n end n = 100 print(add(1))");
    same("local n = 3 T = {} function T.get(a) return a + %n end function T:m(a) return self.k + a + %n end T.k = 1 n = 9 print(T.get(1), T:m(2))");
}

#[test]
fn table_for_arg_and_loop_variables() {
    same("local t = {x = 1, y = 2, z = 3} for k, v in t do print(k, v) end");
    same("function f(a, ...) return arg.n, arg[1] end print(f(1, 2, 3))");
    same("for i = 1, 3 do i = i * 2 print(i) end");
}

#[test]
fn and_or_keep_their_4_0_meaning() {
    // 4.0 parses `a or b and c` as `(a or b) and c`.
    same("print(1 or 2 and nil, nil or 2 and 3, 1 and 2 or 3)");
    same("local a, b = 1, 2 print((a == 1), (not a), (a == 2) == nil, 1 or 2 == 3) if a == 1 and b == 2 or nil then print(1) end if (not a) == nil then print(2) end");
}

#[test]
fn reserved_words_of_5_5_are_plain_names_in_4_0() {
    let t = same(
        "goto = 1 global = 2 true = 3 local t = {} t.goto = 4 print(goto, global, true, t.goto)",
    );
    assert!(!t.contains("goto ="), "{t}");
}

#[test]
fn strings_numbers_and_operators_round_trip() {
    same("print('a\\n\\\"b\\\\c\\200\\0001', 1e300, 0.1, 255, -2^2, 2^-1, 7 - (3 - 1), 'x' .. 1 .. 2)");
    same("local t = {1, 2, 'z'; n = 4} print(getn(t), t.n, t[3])");
    same("function id(...) return arg[1], arg[3] end print(id(1, nil, 3))");
}

fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
            out.push(p);
        }
    }
}

/// Every shipped source migrates, and the migrated text parses as Lua 5.5.
#[test]
fn every_shipped_script_migrates_and_reparses() {
    let Some(root) = corpus_root() else {
        eprintln!("no corpus; skipping");
        return;
    };
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let mut total = sf_luamigrate::Report::default();
    let mut bad: Vec<String> = Vec::new();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        // Only sources the 4.0 parser accepts are in scope (the corpus gate in sf-lua).
        if sf_lua::check("x", &bytes).is_err() {
            continue;
        }
        match sf_luamigrate::migrate(&f.display().to_string(), &bytes) {
            Err(e) => bad.push(format!("{}: migrate: {e}", f.display())),
            Ok(m) => {
                total.add(&m.report);
                if let Err(e) = sf_lua::parse55("m", m.text.as_bytes(), sf_lua::Dialect::Lua55) {
                    bad.push(format!("{}: reparse: {}", f.display(), e.message));
                }
            }
        }
    }
    eprintln!("{} files, report {total:?}", files.len());
    assert!(
        bad.is_empty(),
        "{} failures, first:\n{}",
        bad.len(),
        bad.iter().take(15).cloned().collect::<Vec<_>>().join("\n")
    );
}
