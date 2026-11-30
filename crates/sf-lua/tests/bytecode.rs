// SPDX-License-Identifier: GPL-3.0-or-later
//! The bytecode arm's differential suite: the reference binary is the oracle.
//!
//! Every program below is (a) run by the reference `lua.exe`, (b) compiled by the reference
//! `luac` and run by our bytecode executor, and (c) run by our own tree-walker. All three
//! outputs must agree, so a divergence names its engine.
//!
//! Skips when the pinned reference build is absent: it is a dev-machine artefact under
//! `%TEMP%\opencode\lua40ref\bin` or wherever `SF_LUA40_BIN` points.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the pinned reference build lives, if this machine has it.
fn reference_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SF_LUA40_BIN") {
        let p = PathBuf::from(dir);
        if p.join("lua.exe").is_file() && p.join("luac.exe").is_file() {
            return Some(p);
        }
    }
    let pinned =
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Temp\opencode\lua40ref\bin");
    if pinned.join("lua.exe").is_file() && pinned.join("luac.exe").is_file() {
        return Some(pinned);
    }
    None
}

/// What the reference `lua.exe` prints for a program.
fn reference_output(dir: &Path, src: &str) -> String {
    let file = scratch("ref.lua");
    std::fs::write(&file, src).unwrap_or_else(|e| panic!("write {file:?}: {e}"));
    let out = Command::new(dir.join("lua.exe"))
        .arg(&file)
        .output()
        .unwrap_or_else(|e| panic!("run reference lua: {e}"));
    let _ = std::fs::remove_file(&file);
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The reference `luac -s` dump of a program (the shape the retail PAKs carry).
fn reference_bytecode(dir: &Path, src: &str) -> Vec<u8> {
    let source = scratch("chunk.lua");
    let dump = scratch("chunk.luac");
    std::fs::write(&source, src).unwrap_or_else(|e| panic!("write {source:?}: {e}"));
    let out = Command::new(dir.join("luac.exe"))
        .arg("-s")
        .arg("-o")
        .arg(&dump)
        .arg(&source)
        .output()
        .unwrap_or_else(|e| panic!("run reference luac: {e}"));
    if !out.status.success() {
        panic!(
            "luac failed for {src:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let bytes = std::fs::read(&dump).unwrap_or_else(|e| panic!("read {dump:?}: {e}"));
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(&dump);
    bytes
}

/// A scratch path under the OS temp directory: unique per call, so tests running in
/// parallel never share a file.
fn scratch(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("sf-lua-bytecode");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{}-{}-{}", std::process::id(), n, name))
}

/// The reference prints through Windows' text mode, so its captured stdout has CRLF while
/// our `print` sink holds LF. The bytes the script produced are the same; the line
/// separator is the host's, so the harness normalises it on both sides.
fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Run a compiled chunk through our executor and return what it printed.
fn our_bytecode_output(bytes: &[u8]) -> Result<String, sf_lua::LuaError> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::run_bytecode(&mut st, "file `chunk.luac'", bytes)?;
    Ok(String::from_utf8_lossy(&st.take_output()).into_owned())
}

/// Run a compiled chunk through our executor with opcode tallying on, returning what it
/// printed and the per-opcode execution counts. The differential suite's coverage arm.
fn our_bytecode_coverage(bytes: &[u8]) -> Result<([u64; 64], String), sf_lua::LuaError> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.enable_op_counts();
    sf_lua::run_bytecode(&mut st, "file `chunk.luac'", bytes)?;
    let counts = *st.op_counts();
    Ok((
        counts,
        String::from_utf8_lossy(&st.take_output()).into_owned(),
    ))
}

/// Run the source through our tree-walker and return what it printed.
fn our_source_output(src: &str) -> Result<String, sf_lua::LuaError> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::run(&mut st, "file `chunk.lua'", src.as_bytes())?;
    Ok(String::from_utf8_lossy(&st.take_output()).into_owned())
}

/// The programs: each exercises at least one opcode family, and every one is run by all
/// three engines.
const PROGRAMS: &[(&str, &str)] = &[
    ("arith", "print(1+2*3, 7-2, 8/2, 3*4, -5, 2^10)"),
    ("locals", "local x=1 local y=2 print(x+y, x-y, -x, x*3)"),
    ("unary", "print(not nil, not 1, not not nil)"),
    ("concat", "print('a'..'b'..'c', 1 .. 2)"),
    ("compare", "print(1<2, 2<1, 3<=3, 4>2, 2>=5, 'a'<'b')"),
    ("tables", "local t={10,20,30} print(t[1], t[2], t[3])"),
    ("tablefields", "local t={a=1,b=2} print(t.a, t.b)"),
    ("indexed", "local i=2 local t={5,6,7} print(t[i])"),
    ("setlocal", "local a,b = 1,2 a=b print(a,b)"),
    ("globals", "g = 42 print(g)"),
    ("forloop", "local s=0 for i=1,5 do s=s+i end print(s)"),
    (
        "forloopstep",
        "local s=0 for i=1,10,3 do s=s+i end print(s)",
    ),
    (
        "forloopdown",
        "local s=0 for i=3,1,-1 do s=s+1 end print(s)",
    ),
    (
        "forloopfloat",
        "local s='' for i=1,2,0.5 do s=s..i end print(s)",
    ),
    ("whileloop", "local i=0 while i<3 do i=i+1 end print(i)"),
    ("repeatloop", "local i=0 repeat i=i+1 until i==3 print(i)"),
    (
        "breakloop",
        "local s=0 for i=1,10 do if i>3 then break end s=s+i end print(s)",
    ),
    ("iffalse", "if nil then print('t') else print('f') end"),
    ("andor", "print(1 and 2 or 3, nil or 4, 5 and nil or 6)"),
    (
        "nestedif",
        "local x=5 if x>3 then if x>4 then print('big') end end",
    ),
    (
        "closure",
        "local f = function(a,b) return a+b end print(f(2,3))",
    ),
    (
        "upvalue",
        "local t = {v=3} local get = function() return %t.v end print(get())",
    ),
    (
        "funcmulti",
        "function f() return 1,2,3 end local a,b,c = f() print(a,b,c)",
    ),
    ("funcnoret", "function f() end print(f())"),
    (
        "methoddef",
        "local t={} t.v=3 t.get = function() return %t.v end print(t.get())",
    ),
    (
        "methodcall",
        "local t={} t.v=3 function t:f() return self.v end print(t:f())",
    ),
    (
        "vararg",
        "local f = function(a, ...) return arg.n, arg[1] end print(f(7,8,9))",
    ),
    (
        "tail",
        "function f(n) if n==0 then return 'done' end return f(n-1) end print(f(50))",
    ),
    (
        "recursion",
        "function f(n) if n<=1 then return n end return n*f(n-1) end print(f(10))",
    ),
    (
        "strings",
        "print(strlen('hello'), strsub('hello',2,3), strrep('ab',3))",
    ),
    ("formatted", "print(format('%d-%s', 3, 'x'))"),
    ("nils", "print(nil, 1, nil)"),
    ("multiassign", "local a,b = 1,2 a,b = b,a print(a,b)"),
    (
        "loopcall",
        "function f(x) return x*2 end local s=0 for i=1,3 do s=s+f(i) end print(s)",
    ),
    (
        "tablefor",
        "local t={a=1,b=2,c=3} local n=0 for k,v in t do n=n+v end print(n)",
    ),
    (
        "setlistflush",
        "local t={} for i=1,70 do t[i]=i end print(t[1], t[64], t[70])",
    ),
    ("getn", "local t={1,2,3} print(getn(t))"),
    ("nestedtable", "local t={a={b={c=7}}} print(t.a.b.c)"),
    ("stringcoerce", "print('10'+5, '3.5'*2)"),
    ("boolnum", "print(1 and 2, nil and 3)"),
    // Opcode-coverage closers: each was the sole emitter of an opcode the rest of the suite
    // left unexercised (see `differential_suite_covers_every_opcode`).
    ("negnumconst", "print(-2.5)"),
    (
        "notequal",
        "local a=1 local b=1 if a ~= b then print('ne') else print('eq') end",
    ),
    (
        "ortruth",
        "local a=nil local b=1 if a or b then print('t') end",
    ),
    (
        "ifthenvar",
        "local x=1 if x then print('t') else print('f') end",
    ),
    ("andvalue", "local x=nil local r = x and 5 print(r)"),
];

#[test]
fn bytecode_matches_the_reference() {
    let Some(dir) = reference_dir() else {
        println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
        return;
    };
    let mut failures: Vec<String> = Vec::new();
    for (name, src) in PROGRAMS {
        let expected = normalize(&reference_output(&dir, src));
        let bytes = reference_bytecode(&dir, src);
        match our_bytecode_output(&bytes) {
            Ok(got) if normalize(&got) == expected => {}
            Ok(got) => failures.push(format!(
                "{name}: bytecode output {got:?} but reference {expected:?}"
            )),
            Err(e) => failures.push(format!("{name}: bytecode errored: {e}")),
        }
        match our_source_output(src) {
            Ok(got) if normalize(&got) == expected => {}
            Ok(got) => failures.push(format!(
                "{name}: tree-walker output {got:?} but reference {expected:?}"
            )),
            Err(e) => failures.push(format!("{name}: tree-walker errored: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} programs diverged:\n{}",
        failures.len(),
        PROGRAMS.len(),
        failures.join("\n")
    );
}

/// Opcode coverage with teeth: the differential suite must execute every opcode Lua 4.0
/// defines. A program that stops exercising one (a rewrite of the suite, a compiler change)
/// makes this fail and names the opcode, so coverage cannot silently regress.
#[test]
fn differential_suite_covers_every_opcode() {
    let Some(dir) = reference_dir() else {
        println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
        return;
    };
    let mut seen = [0u64; 64];
    for (name, src) in PROGRAMS {
        let bytes = reference_bytecode(&dir, src);
        match our_bytecode_coverage(&bytes) {
            Ok((counts, _out)) => {
                for (i, c) in counts.iter().enumerate() {
                    if let Some(slot) = seen.get_mut(i) {
                        *slot = slot.saturating_add(*c);
                    }
                }
            }
            Err(e) => panic!("{name}: coverage run failed: {e}"),
        }
    }
    let missing: Vec<&str> = (0..sf_lua::bcexec::NUM_OPCODES)
        .filter(|i| seen.get(*i).copied().unwrap_or(0) == 0)
        .map(|i| sf_lua::bcexec::OPCODE_NAMES.get(i).copied().unwrap_or("?"))
        .collect();
    println!(
        "opcode coverage: {} / {} opcodes exercised by {} programs",
        sf_lua::bcexec::NUM_OPCODES - missing.len(),
        sf_lua::bcexec::NUM_OPCODES,
        PROGRAMS.len()
    );
    if !missing.is_empty() {
        println!("unexercised opcodes: {missing:?}");
    }
    assert!(
        missing.is_empty(),
        "the differential suite does not exercise these opcodes: {missing:?}"
    );
}

/// A chunk that cannot load is refused *before any instruction runs* - the executor is never
/// handed a partial chunk.
#[test]
fn executor_refuses_a_malformed_chunk_before_running_it() {
    let Some(dir) = reference_dir() else {
        println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
        return;
    };
    let good = reference_bytecode(&dir, "print(1)");
    let short = &good[..good.len().saturating_sub(1)];
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let err = sf_lua::run_bytecode(&mut st, "file `bad.luac'", short).unwrap_err();
    assert!(err.to_string().contains("unexpected end of file"), "{err}");
    assert_eq!(
        st.steps(),
        0,
        "a refused chunk must not have executed an instruction"
    );
}

/// An opcode the machine does not know is a named error, never a panic or a silent skip.
#[test]
fn executor_refuses_an_unknown_opcode() {
    let proto = sf_lua::BcProto {
        source: None,
        source_name: std::rc::Rc::from(""),
        line_defined: 0,
        num_params: 0,
        is_vararg: false,
        max_stack: 2,
        loc_vars: Vec::new(),
        line_info: Vec::new(),
        kstr: Vec::new(),
        kvalues: Vec::new(),
        kglobals: Vec::new(),
        knum: Vec::new(),
        kproto: Vec::new(),
        // Opcode 63 is outside the 49 Lua 4.0 defines.
        code: vec![63],
    };
    let closure = sf_lua::bytecode::chunk_value(proto);
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let err = sf_lua::call_value(&mut st, &closure, Vec::new()).unwrap_err();
    assert!(err.to_string().contains("invalid opcode 63"), "{err}");
}

/// The step budget is what stops a runaway chunk: the loop refuses at exactly the budget, and
/// the same budget lets a terminating chunk finish. A budget that never trips would be no
/// bound at all, so the control is the teeth.
#[test]
fn step_budget_stops_a_runaway() {
    let Some(dir) = reference_dir() else {
        println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
        return;
    };
    // `while 1 do ... end` compiles to an unconditional jump loop: without a budget it never
    // returns, which is exactly the input an executor must refuse rather than hang on.
    let runaway = reference_bytecode(&dir, "local i=0 while 1 do i=i+1 end");
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(10_000));
    let err = sf_lua::run_bytecode(&mut st, "file `loop.luac'", &runaway).unwrap_err();
    assert!(err.to_string().contains("step budget"), "{err}");
    assert_eq!(st.steps(), 10_000, "the budget is the exact bound");

    // Control: the same budget is not so small that a real program is refused.
    let ok = reference_bytecode(&dir, "local s=0 for i=1,10 do s=s+i end print(s)");
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(10_000));
    sf_lua::run_bytecode(&mut st, "file `ok.luac'", &ok).expect("a terminating chunk finishes");
    assert!(st.steps() > 0 && st.steps() < 10_000, "{}", st.steps());
}

/// The memory budget bounds the bytecode arm too: through the charge points it *shares* with
/// the tree-walker (`index_set` for `SETTABLE`, `binary` for `CONCAT`, the stdlib's `strrep`)
/// and through the two constructor ops only bytecode has (`SETLIST`, `SETMAP`). A chunk is
/// compiled by the pinned reference `luac`; without that build the test skips, like its
/// siblings.
#[test]
fn the_memory_budget_bounds_the_bytecode_arm() {
    let Some(dir) = reference_dir() else {
        println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
        return;
    };
    let run = |bytes: &[u8], bytes_budget: Option<u64>, steps: u64| {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(steps));
        st.set_alloc_budget(bytes_budget);
        let out = sf_lua::run_bytecode(&mut st, "file `budget.luac'", bytes);
        (out, st.allocated())
    };

    // `SETLIST`: the constructor's cells are charged before they are written, so a budget of
    // zero refuses the table itself and charges nothing.
    let chunk = reference_bytecode(&dir, "local t={1,2,3,4} print(t[1])");
    let (out, charged) = run(&chunk, Some(0), 1_000);
    let err = out.unwrap_err();
    assert!(err.to_string().contains("memory budget"), "{err}");
    assert_eq!(charged, 0, "refused before a cell was written");
    // Control: four cells exactly fit.
    let (out, charged) = run(&chunk, Some(4 * 48), 1_000);
    out.expect("four cells fit in four cells' budget");
    assert_eq!(charged, 4 * 48);

    // `SETTABLE` in a loop: a million cells under 1 MiB is a named refusal, and the step
    // budget (20M) is nowhere near spent - the same teeth the source arm's test has.
    let chunk = reference_bytecode(&dir, "local t={} for i=1,1000000 do t[i]=i end");
    let (out, charged) = run(&chunk, Some(1 << 20), 20_000_000);
    let err = out.unwrap_err();
    assert!(err.to_string().contains("memory budget"), "{err}");
    assert!(charged <= 1 << 20, "charged {charged}");

    // `CONCAT` doubling: refused by name under 1 MiB, run to the end (16 MiB) when lifted.
    let doubling = reference_bytecode(
        &dir,
        "local s='x' for i=1,24 do s=s..s end print(strlen(s))",
    );
    let (out, _) = run(&doubling, Some(1 << 20), 1_000_000);
    let err = out.unwrap_err();
    assert!(err.to_string().contains("memory budget"), "{err}");
    let (out, charged) = run(&doubling, None, 1_000_000);
    out.expect("the default budget never refuses");
    assert_eq!(charged, (1 << 25) - 2, "2 + 4 + ... + 2^24");
}

/// The reader's negative controls: each malformed header must be refused, with the
/// reference's own wording where the reference has one.
#[test]
fn reader_rejects_malformed_chunks() {
    let good = {
        let Some(dir) = reference_dir() else {
            println!("skip: the reference Lua 4.0 build is absent (set SF_LUA40_BIN)");
            return;
        };
        reference_bytecode(&dir, "print(1)")
    };

    // Bad signature.
    let mut bad = good.clone();
    bad[0] = 0x00;
    let err = sf_lua::undump("file `x.luac'", &bad)
        .unwrap_err()
        .to_string();
    assert!(err.contains("bad signature"), "{err}");

    // A version from the future.
    let mut bad = good.clone();
    bad[4] = 0x50;
    let err = sf_lua::undump("file `x.luac'", &bad)
        .unwrap_err()
        .to_string();
    assert!(err.contains("too new"), "{err}");

    // A 64-bit dump: `size_t` recorded as 8, which is exactly what the retail files are
    // not and what an x64 `luac` would produce.
    let mut bad = good.clone();
    bad[7] = 8;
    let err = sf_lua::undump("file `x.luac'", &bad)
        .unwrap_err()
        .to_string();
    assert!(err.contains("size_t") && err.contains("8"), "{err}");

    // Truncation anywhere is an end-of-file error, never a panic.
    for cut in [3usize, 8, 12, 20, 21, good.len().saturating_sub(1)] {
        let short = &good[..cut.min(good.len())];
        let err = sf_lua::undump("file `x.luac'", short)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unexpected end of file") || err.contains("bad"),
            "cut {cut}: {err}"
        );
    }

    // Trailing bytes are "more than one chunk".
    let mut extra = good.clone();
    extra.push(0);
    let err = sf_lua::undump("file `x.luac'", &extra)
        .unwrap_err()
        .to_string();
    assert!(err.contains("more than one chunk"), "{err}");

    // And the honest one: the good bytes load.
    assert!(sf_lua::undump("file `x.luac'", &good).is_ok());
}

/// The corpus arm: every compiled `.lua` in the retail PAKs must load. Skips when the
/// install root is absent; the count is reported with its semantics.
#[test]
fn retail_pak_chunks_undump() {
    let Some(install) = install_root() else {
        println!("skip: SPELLFORCE_INSTALL is absent");
        return;
    };
    let mut paks: Vec<PathBuf> = Vec::new();
    let mut stack = vec![install.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("pak"))
                .unwrap_or(false)
            {
                paks.push(path);
            }
        }
    }
    paks.sort();
    if paks.is_empty() {
        println!("skip: no PAK archives under {}", install.display());
        return;
    }

    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut compiled = 0usize;
    let mut source_entries = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                failures.push(format!("{key}: unreadable entry"));
                continue;
            };
            if data.len() >= 5 && data[..5] == [0x1b, 0x4c, 0x75, 0x61, 0x40] {
                match sf_lua::undump(&format!("pak `{key}'"), data) {
                    Ok(_) => compiled += 1,
                    Err(e) => failures.push(format!("{key}: {e}")),
                }
            } else {
                source_entries += 1;
            }
        }
    }
    println!(
        "retail PAK chunks: {} distinct stored paths, {compiled} compiled and loaded, {source_entries} source entries",
        seen.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} compiled chunks failed to load; first: {:?}",
        failures.len(),
        compiled + failures.len(),
        failures.first()
    );
}

fn install_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_INSTALL") {
        let p = PathBuf::from(dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    let pinned = PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    pinned.is_dir().then_some(pinned)
}
