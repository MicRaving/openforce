// SPDX-License-Identifier: GPL-3.0-or-later
//! The parser's accept/reject surface and the interpreter's semantics, both checked against
//! the reference binary built from the pinned `lua-4.0.tar.gz`.
//!
//! The `expected` strings are the reference's own outputs (or error messages), so a change in
//! this crate that alters behaviour shows up as a diff rather than a silent drift.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

/// Parse with a chunk name, as the host does.
fn parse(src: &str) -> Result<(), sf_lua::LuaError> {
    sf_lua::check("file `test.lua'", src.as_bytes())
}

/// Run a chunk and return what it printed.
fn printed(src: &str) -> Result<String, sf_lua::LuaError> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::run(&mut st, "file `test.lua'", src.as_bytes())?;
    Ok(String::from_utf8_lossy(&st.take_output()).into_owned())
}

fn assert_prints(src: &str, expected: &str) {
    match printed(src) {
        Ok(out) => assert_eq!(out, expected, "source: {src:?}"),
        Err(e) => panic!("source {src:?} errored: {e}"),
    }
}

fn assert_parse_error(src: &str, needle: &str) {
    match parse(src) {
        Ok(()) => panic!("expected a syntax error for {src:?}"),
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains(needle),
                "source {src:?} failed with {msg:?}, expected {needle:?}"
            );
        }
    }
}

// ------------------------------------------------------------------ accept/reject

#[test]
fn the_dialect_is_lua_40_not_5x() {
    // No `%` operator.
    assert_parse_error("print(7 % 3)", "`)' expected");
    // No `#` operator.
    assert_parse_error("print(#t)", "<expression> expected");
    // No `local function`.
    assert_parse_error("local function f() end", "<name> expected");
    // No `:` call syntax.
    assert_parse_error("print((1):x())", "expected");
    // varargs are a parameter marker, never an expression.
    assert_parse_error("return ...", "<expression> expected");
    // A constructor cannot mix list and field parts except across a `;`.
    assert_parse_error("local t = {1,2,x=3}", "`}' expected");
    // Nested functions cannot read an enclosing local directly.
    assert_parse_error(
        "function f() local x = 1 return function() return x end end",
        "cannot access a variable in outer scope",
    );
    // Upvalues only make sense inside a function.
    assert_parse_error(
        "local b = 1 print(%b)",
        "upvalue must be global or local to immediately outer scope",
    );
    assert_parse_error("print(%x)", "cannot access upvalue in main");
}

#[test]
fn accepted_forms_parse() {
    for src in [
        "local x = 1",
        "local a, b, c = 1, 2",
        "local t = {}",
        "local t = {1, 2; x=3}",
        "local t = {x=1; 2, 3}",
        "local t = {[f()] = g(y), x = 1, y = 3, [0] = b+c}",
        "local t = {} t[1] = 'a' t.x = 'b'",
        "if a then b() elseif c then d() else e() end",
        "while a do b() end",
        "repeat a() until b",
        "for i = 1, 10 do print(i) end",
        "for i = 10, 1, -1 do print(i) end",
        "for k, v in t do print(k, v) end",
        "function a.b.c.d() end",
        "function t:m(a, b) return a end",
        "f'string'",
        "f{1, 2}",
        "local functionless = function() return 1 end",
        "do do do end end end",
        "while true do break end",
        "local n = -0",
        "local a = 2^2^3",
        "local a = -2^2",
        "local a = not 1 + 1",
        "local a = 1 or 2 and 3",
        "local a = 'x' .. 'y' .. 'z'",
        "local a = 1 ~= 'x'",
        "local co = function(x) return function() return %x + 1 end end",
    ] {
        assert!(parse(src).is_ok(), "expected to parse: {src:?}");
    }
}

#[test]
fn error_messages_name_the_token_and_line() {
    let e = parse(
        "if x then
",
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("`end' expected"), "{e}");
    assert!(e.contains("at line 2"), "{e}");
    let e = parse("print(1,2").unwrap_err().to_string();
    assert!(e.contains("`)' expected"), "{e}");
    let e = parse("local = 5").unwrap_err().to_string();
    assert!(e.contains("<name> expected"), "{e}");
}

// --------------------------------------------------------------------- semantics

#[test]
fn arithmetic_and_coercion() {
    assert_prints("print(10/3*3)", "10\n");
    assert_prints("print('10'+5, '3.5'*2)", "15\t7\n");
    assert_prints("print(-2^2)", "-4\n");
    assert_prints("print(2^-2)", "0.25\n");
    assert_prints("print(2^2^3)", "256\n");
    assert_prints("print(1 .. 2 .. 3)", "123\n");
    assert_prints("print(1 + 2 == 3)", "1\n");
}

/// The reference folds unary minus over a numeric literal (so `-0` prints `0`, not
/// `-0`), accepts a further unary on that operand (`- -2` is `2`), and parses `- not 2`
/// rather than rejecting it — the `nil` then fails arithmetic at runtime.
#[test]
fn unary_minus_folds_and_recurses() {
    assert_prints("print(-2)", "-2\n");
    assert_prints("print(-0)", "0\n");
    assert_prints("local x = 0 print(-x)", "-0\n");
    assert_prints("print(- -2)", "2\n");
    assert_prints("print(- -0)", "0\n");
    assert_prints("print(2^-2)", "0.25\n");
    assert_prints("print(-2^-2)", "-0.25\n");
    let err = printed("print(- not 2)").unwrap_err().to_string();
    assert!(
        err.contains("attempt to perform arithmetic on a nil value"),
        "- not 2 must parse and fail at runtime, got: {err}"
    );
}

#[test]
fn and_or_share_one_precedence_level() {
    // Measured on the reference: `1 or 2 and 3` is `(1 or 2) and 3`.
    assert_prints("print(1 or 2 and 3)", "3\n");
    assert_prints("print(nil and 2 or 3)", "3\n");
    assert_prints("print(1 and 2 or 3)", "2\n");
    assert_prints("print(0 or 2 and 3)", "3\n");
}

#[test]
fn nil_is_the_only_false_value() {
    assert_prints("print(nil == false)", "1\n");
    assert_prints("print(1 == '1')", "nil\n");
    assert_prints("print(not nil, not 1)", "1\tnil\n");
    assert_prints("print(not not nil)", "nil\n");
    assert_prints("print(not 0, not '')", "nil\tnil\n");
}

#[test]
fn upvalues_freeze_at_instantiation() {
    // The 4.0 % mechanic: the value is copied when the closure is made.
    assert_prints(
        "function f() local b = 5 local g = function() return %b + 1 end return g() end print(f())",
        "6\n",
    );
    // The table behind a frozen reference is still reachable and mutable.
    assert_prints(
        "function f() local b = {x=1} local g = function() %b.x = 2 return %b.x end return g() end print(f())",
        "2\n",
    );
    // A global freezes too.
    assert_prints(
        "b = 7 function f() local g = function() return %b end return g() end print(f())",
        "7\n",
    );
}

#[test]
fn local_scoping_and_multi_assignment() {
    assert_prints("do local x = 1 end print(x)", "nil\n");
    assert_prints("local a, b = 1 print(a, b)", "1\tnil\n");
    // `local x = x` reads the *outer* x.
    assert_prints("local x = 5 local x = x + 1 print(x)", "6\n");
    // Multiple assignment evaluates every right-hand side first.
    assert_prints("local a, b = 1, 2 a, b = b, a print(a, b)", "2\t1\n");
}

#[test]
fn loops() {
    assert_prints("local s = 0 for i = 1, 3 do s = s + i end print(s)", "6\n");
    assert_prints(
        "local s = 0 for i = 3, 1, -1 do s = s + i end print(s)",
        "6\n",
    );
    assert_prints("local i = 0 repeat i = i + 1 until i >= 3 print(i)", "3\n");
    // A zero-iteration while is `while nil do end`, because only nil is false.
    assert_prints("while nil do end print('ok')", "ok\n");

    assert_prints(
        "local c = 0 for i=1,3 do for j=1,3 do c = c + 1 end end print(c)",
        "9\n",
    );
    // A numeric for with a zero step is refused.
    let e = printed("for i=1,2,0 do end").unwrap_err().to_string();
    assert!(e.contains("step is zero"), "{e}");
}

#[test]
fn foreach_and_foreachi_are_the_iterators() {
    assert_prints(
        "foreach({10,20}, function(i,v) print(i,v) end)",
        "1\t10\n2\t20\n",
    );
    assert_prints(
        "foreachi({10,20,30}, function(i,v) print(i,v) end)",
        "1\t10\n2\t20\n3\t30\n",
    );
    // foreach sees non-numeric keys too.
    assert_prints("foreach({a=1}, function(k,v) print(k,v) end)", "a\t1\n");
}

#[test]
fn tables_and_the_length() {
    assert_prints("local t = {1,2,3} print(getn(t))", "3\n");
    assert_prints("local t = {} t[1]=1 t[3]=3 print(getn(t))", "3\n");
    assert_prints(
        "local t = {1,2} tinsert(t, 1, 99) print(t[1],t[2],t[3],getn(t))",
        "99\t1\t2\t3\n",
    );
    assert_prints(
        "local t = {3,1,2} sort(t) print(t[1],t[2],t[3])",
        "1\t2\t3\n",
    );
    assert_prints(
        "local t = {3,1,2} sort(t, function(a,b) return a>b end) print(t[1],t[2],t[3])",
        "3\t2\t1\n",
    );
    assert_prints(
        "local t = {1,2,3} print(tremove(t), tremove(t,1), getn(t))",
        "3\t1\t1\n",
    );
    assert_prints("local t = {} print(next(t))", "nil\n");
}

/// Clearing a field during traversal is allowed by the Lua 4.0 manual: the walk must
/// resume after the cleared key instead of ending early, and a re-added key reuses its
/// cell rather than growing the table (audit 2026-12-12, value.rs raw_set/raw_next).
#[test]
fn clearing_a_field_during_traversal_does_not_stop_the_walk() {
    assert_prints(
        "t={a=1,b=2,c=3} for k in t do t[k]=nil end print(next(t))",
        "nil\n",
    );
    // Every key is still visited once when each visit clears its own key.
    assert_prints(
        "t={a=1,b=2,c=3} n=0 for k in t do n=n+1 t[k]=nil end print(n)",
        "3\n",
    );
    // next(t, k) after clearing k goes on to the following pair.
    assert_prints("t={a=1,b=2} k=next(t) t[k]=nil print(next(t,k))", "b\t2\n");
}

/// Churn is not growth: a re-added key reuses its cell, tombstones compact away, and a
/// live cursor still resumes when compaction moved its cell.
#[test]
fn table_churn_reuses_cells_and_compaction_keeps_cursors() {
    // 100,000 delete/re-add cycles on one key: one cell, not 100,000.
    let t = sf_lua::Table::shared();
    for i in 0..100_000 {
        t.borrow_mut()
            .raw_set(
                sf_lua::Value::Number(1.0),
                sf_lua::Value::Number(f64::from(i)),
            )
            .unwrap();
        t.borrow_mut()
            .raw_set(sf_lua::Value::Number(1.0), sf_lua::Value::Nil)
            .unwrap();
    }
    assert!(
        t.borrow().len() <= 2,
        "cells after churn: {}",
        t.borrow().len()
    );

    // Distinct keys churned through a table of bounded live size compact instead of
    // growing without bound.
    let t = sf_lua::Table::shared();
    for i in 0..100_000 {
        t.borrow_mut()
            .raw_set(
                sf_lua::Value::Number(f64::from(i)),
                sf_lua::Value::Number(1.0),
            )
            .unwrap();
        if i > 0 {
            t.borrow_mut()
                .raw_set(sf_lua::Value::Number(f64::from(i - 1)), sf_lua::Value::Nil)
                .unwrap();
        }
    }
    assert!(
        t.borrow().len() <= 8,
        "cells after distinct-key churn: {}",
        t.borrow().len()
    );

    // A live cursor still resumes after compaction moved its cell.
    let t = sf_lua::Table::shared();
    for k in ["a", "b", "c"] {
        t.borrow_mut()
            .raw_set(sf_lua::Value::str(k), sf_lua::Value::Number(1.0))
            .unwrap();
    }
    let cursor = sf_lua::Value::str("b");
    t.borrow_mut()
        .raw_set(sf_lua::Value::str("a"), sf_lua::Value::Nil)
        .unwrap();
    t.borrow_mut()
        .raw_set(sf_lua::Value::str("c"), sf_lua::Value::Nil)
        .unwrap();
    // Two tombstones in three cells: this insert compacts first (b moves to 0) and then
    // appends d, so a stale index would send the cursor past the end.
    t.borrow_mut()
        .raw_set(sf_lua::Value::str("d"), sf_lua::Value::Number(4.0))
        .unwrap();
    let (k, v) = t.borrow().raw_next(Some(&cursor)).unwrap().unwrap();
    assert!(
        sf_lua::value::values_equal(&k, &sf_lua::Value::str("d")),
        "{k:?}"
    );
    assert_eq!(v.as_number(), Some(4.0));
}

#[test]
fn patterns_match_the_reference() {
    assert_prints("print(strfind('hello world','o'))", "5\t5\n");
    assert_prints("print(strfind('hello world','o',6))", "8\t8\n");
    assert_prints("print(strfind('hello','l+'))", "3\t4\n");
    assert_prints("print(strfind('key=value','%w+'))", "1\t3\n");
    assert_prints("print(strfind('  x',' '))", "1\t1\n");
    assert_prints("print(strfind('hello','xyz'))", "nil\n");
    assert_prints("print(strfind('a.b.c','.',1,1))", "2\t2\n");
    assert_prints("print(gsub('hello','l','L'))", "heLLo\t2\n");
    assert_prints(
        "print(gsub('hello world','(%w+)','<%1>'))",
        "<hello> <world>\t2\n",
    );
    assert_prints("print(gsub('banana','a(n)','X%1'))", "bXnXna\t2\n");
    assert_prints(
        "print(gsub('hello','l',function(x) return 1 end))",
        "he11o\t2\n",
    );
}

#[test]
fn string_library() {
    assert_prints(
        "print(strsub('hello',2), strsub('hello',-3,-2))",
        "ello\tll\n",
    );
    assert_prints(
        "print(strsub('hello',2,1), strsub('hello',2,100))",
        "\tello\n",
    );
    assert_prints("print(strsub('hello',-100))", "hello\n");
    assert_prints("print(strlen(''), strlen('abc'))", "0\t3\n");
    assert_prints("print(strrep('ab',0), strrep('ab',2))", "\tabab\n");
    assert_prints("print(strbyte('A'), strchar(72,105))", "65\tHi\n");
    assert_prints("print(strbyte('AB',1,2))", "65\t66\n");
    assert_prints("print(strlower('aB'), strupper('aB'))", "ab\tAB\n");
    assert_prints(
        "print(format('%s|%d|%x|%c|%5.2f','s',-3,255,65,1.5))",
        "s|-3|ff|A| 1.50\n",
    );
    assert_prints(
        "print(format('%5.1f|%-5d|%05d',3.14159,7,42))",
        "  3.1|7    |00042\n",
    );
    assert_prints("print(format('%%'))", "%\n");
    assert_prints("print(format('%10s|','ab'))", "        ab|\n");
    assert_prints("print(format('%q','a\\nb'))", "\"a\\nb\"\n");
}

#[test]
fn numbers_format_like_c_percent_g() {
    assert_prints(
        "print(tostring(1/0), tostring(-1/0), tostring(0/0))",
        "inf\t-inf\tnan\n",
    );
    assert_prints(
        "print(tostring(0), tostring(-0), tostring(1e15))",
        "0\t0\t1000000000000000\n",
    );
    assert_prints(
        "print(tonumber('0x10'), tonumber('10'), tonumber('12x'), tonumber(' 12 '))",
        "16\t10\tnil\t12\n",
    );
}

#[test]
fn math_is_globals_not_a_table() {
    assert_prints(
        "print(floor(3.7), ceil(3.2), abs(-2), sqrt(16))",
        "3\t4\t2\t4\n",
    );
    assert_prints(
        "print(max(1,5,3), min(4,2), mod(7,3), mod(-7,3))",
        "5\t2\t1\t-1\n",
    );
    assert_prints("print(mod(7,-3))", "1\n");
    assert_prints("print(exp(0), log(8,2))", "1\t2.079441541679836\n");
    assert_prints("print(PI)", "3.141592653589793\n");
    // `math` does not exist as a table in Lua 4.0.
    let e = printed("print(math.floor)").unwrap_err().to_string();
    assert!(e.contains("index global `math'"), "{e}");
}

#[test]
fn runtime_errors_match_the_reference() {
    let cases = [
        (
            "print({} + 1)",
            "attempt to perform arithmetic on a table value",
        ),
        (
            "print('a' + 1)",
            "attempt to perform arithmetic on a string value",
        ),
        ("print(1 .. nil)", "attempt to concat a nil value"),
        ("print(1 < '2')", "attempt to compare number with string"),
        ("print(nil < nil)", "attempt to compare two nil values"),
        ("print({} < {})", "attempt to compare two table values"),
        ("error('boom')", "boom"),
        ("assert(nil)", "assertion failed!"),
        ("print(undefined_global.x)", "attempt to index"),
        ("local t = {} t[nil] = 1", "table index is nil"),
    ];
    for (src, needle) in cases {
        let msg = match printed(src) {
            Err(e) => e.to_string(),
            Ok(out) => panic!("expected {src:?} to fail, printed {out:?}"),
        };
        assert!(
            msg.contains(needle),
            "source {src:?} gave {msg:?}, want {needle:?}"
        );
    }
}

#[test]
fn return_propagates_through_calls() {
    assert_prints("function f() return 1, 2 end print(f())", "1\t2\n");
    assert_prints("function f() return end print(f())", "\n");
    assert_prints(
        "local t = {} function f() return 1 end tinsert(t, f()) print(getn(t))",
        "1\n",
    );
    // A nested call's returns are truncated by its context.
    assert_prints("function f() return 1, 2 end print(f(), 3)", "1\t3\n");
    // A call with no results in the last argument slot contributes no argument at all,
    // which the reference reports as a missing argument rather than a nil.
    let msg = printed("function f() return end tinsert({}, f())")
        .unwrap_err()
        .to_string();
    assert!(msg.contains("number expected"), "{msg}");
}

#[test]
fn the_depth_guard_trips() {
    // Each Lua frame costs several native frames, so the bound is tighter than the
    // reference's 2000 and must trip as an error, not a crash.
    let src = "function f() return f() end f()";
    let msg = printed(src).unwrap_err().to_string();
    assert!(msg.contains("overflow"), "{msg}");
}

#[test]
fn ten_thousand_source_mutations_never_panic() {
    let src = b"local t={} for i=1,10 do t[i]=i*2 end function f(a) return %a end print(#t, f(1))";
    let mut state: u64 = 2026_1001;
    let mut parsed = 0usize;
    let mut refused = 0usize;
    for _ in 0..10_000 {
        let mut v = src.to_vec();
        for _ in 0..(1 + (next(&mut state) % 4)) {
            let idx = (next(&mut state) as usize) % v.len();
            if let Some(byte) = v.get_mut(idx) {
                *byte ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if next(&mut state).is_multiple_of(3) {
            let cut = (next(&mut state) as usize) % v.len();
            v.truncate(cut);
        }
        match sf_lua::check("file `fuzz.lua'", &v) {
            Ok(()) => parsed += 1,
            Err(_) => refused += 1,
        }
    }
    assert!(parsed > 0 && refused > 0, "both paths must be exercised");
    println!("parser fuzz: {parsed} parsed, {refused} refused, no panic");
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let s = *state;
    s.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// The step budget bounds the SOURCE arm too. `while 1 do end` has an EMPTY body, so a
/// per-statement charge alone would never fire - the loops charge per ITERATION. The control is
/// the teeth: the same budget lets a terminating loop finish. (The bytecode arm had this bound
/// first; a mod loads source, not bytecode, so this arm needed it more.)
#[test]
fn the_step_budget_stops_a_runaway_source_chunk() {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(10_000));
    let err = sf_lua::run(&mut st, "file `loop.lua'", b"while 1 do end").unwrap_err();
    assert!(err.to_string().contains("step budget"), "{err}");
    assert_eq!(st.steps(), 10_000, "the budget is the exact bound");

    // Control: the same budget is not so small that a real program is refused.
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(10_000));
    sf_lua::run(
        &mut st,
        "file `ok.lua'",
        b"local s=0 for i=1,10 do s=s+i end",
    )
    .unwrap();
    assert!(
        st.steps() < 10_000,
        "the control must finish inside the budget"
    );
}

// --------------------------------------------------------------- the memory budget

/// A state with both budgets set, which is what a host that refuses runaways configures.
fn budgeted(steps: u64, bytes: u64) -> sf_lua::State {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(steps));
    st.set_alloc_budget(Some(bytes));
    st
}

/// Table storage: the step budget charges one statement per `t[i]=i`, so it bounds CELLS, not
/// BYTES - a 5M-step budget permits 2.5M cells (about 120 MB at 48 B/cell), and every table in
/// the chunk gets that allowance. The memory budget is what makes it a refusal.
#[test]
fn the_memory_budget_stops_a_runaway_table() {
    const MIB: u64 = 1 << 20;
    let mut st = budgeted(5_000_000, MIB);
    let err = sf_lua::run(
        &mut st,
        "file `table.lua'",
        b"local t={} for i=1,1000000 do t[i]=i end",
    )
    .unwrap_err();
    assert_eq!(err.kind, sf_lua::LuaErrorKind::Limit, "{err}");
    assert!(err.to_string().contains("memory budget"), "{err}");
    // The teeth: the refusal came from memory while the step budget was barely touched, so
    // the step budget alone would have let this run.
    assert!(
        st.steps() < 100_000,
        "refusal must come from memory, not steps: {} steps",
        st.steps()
    );
    // The charge never overshoots: it refuses before adding.
    assert!(st.allocated() <= MIB, "charged {}", st.allocated());
    assert!(
        MIB - st.allocated() < 48,
        "the budget should be filled, charged {}",
        st.allocated()
    );

    // Control: a table a real program builds finishes inside the same budget, and the charge
    // is exactly its cells (48 B each, no guessing).
    let mut st = budgeted(5_000_000, MIB);
    sf_lua::run(
        &mut st,
        "file `ok.lua'",
        b"local t={} for i=1,1000 do t[i]=i end",
    )
    .unwrap();
    assert_eq!(st.allocated(), 1000 * 48);
    assert!(st.steps() < 5_000_000);

    // Negative control: lift the budget and the same shape runs (no other bound was hiding it).
    let mut st = budgeted(5_000_000, u64::MAX);
    sf_lua::run(
        &mut st,
        "file `big.lua'",
        b"local t={} for i=1,100000 do t[i]=i end",
    )
    .unwrap();
    assert_eq!(st.allocated(), 100_000 * 48);
}

/// One statement, an arbitrary number of bytes: `strrep` and a `format` width are read from the
/// script, so no step count bounds them. Charged before the allocation exists, so the refusal
/// costs nothing.
#[test]
fn the_memory_budget_stops_a_single_statement_allocation() {
    const MIB: u64 = 1 << 20;
    for src in [
        "return strlen(strrep('x', 16777216))",
        "return strlen(format('%16777216d', 1))",
        "return strlen(format('%.16777216f', 1))",
    ] {
        let mut st = budgeted(10, MIB);
        let err = sf_lua::run(&mut st, "file `amplify.lua'", src.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("memory budget"), "{src}: {err}");
        assert_eq!(st.steps(), 1, "{src} is a single statement");
        assert_eq!(st.allocated(), 0, "{src}: refused before allocating");
    }

    // Controls: the same functions, small, inside the same budget.
    let mut st = budgeted(10, MIB);
    let out = sf_lua::run(
        &mut st,
        "file `ok.lua'",
        b"return strlen(strrep('x', 1024))",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[1024]");
    assert_eq!(st.allocated(), 1024);

    let mut st = budgeted(10, MIB);
    let out = sf_lua::run(
        &mut st,
        "file `ok.lua'",
        b"return strlen(format('%16d', 1))",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[16]");
    assert_eq!(st.allocated(), 16);

    // Negative control: the default budget does not refuse the very program that just failed.
    let mut st = budgeted(10, u64::MAX);
    let out = sf_lua::run(
        &mut st,
        "file `big.lua'",
        b"return strlen(strrep('x', 16777216))",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[16777216]");
    assert_eq!(st.allocated(), 16_777_216);
}

/// `s = s..s` doubles the string in ONE charged statement, so a step budget can be almost
/// untouched while the allocation runs away: 42 steps produced 1 MiB and would have gone on to
/// 2^k. The charge is per produced string, so the budget trips at the doubling that crosses it.
#[test]
fn the_memory_budget_stops_exponential_concat() {
    const MIB: u64 = 1 << 20;
    let mut st = budgeted(10_000, MIB);
    let err = sf_lua::run(
        &mut st,
        "file `double.lua'",
        b"local s='x' for i=1,100 do s=s..s end return strlen(s)",
    )
    .unwrap_err();
    assert!(err.to_string().contains("memory budget"), "{err}");
    // Measured 42: refused long before the 10,000-step budget could have noticed.
    assert!(
        st.steps() < 100,
        "the step budget did not cause this: {} steps",
        st.steps()
    );
    // 2 + 4 + ... + 2^19.
    assert_eq!(st.allocated(), (1 << 20) - 2);

    // Control: ten doublings are 2,046 bytes, inside the same budget.
    let mut st = budgeted(10_000, MIB);
    let out = sf_lua::run(
        &mut st,
        "file `ok.lua'",
        b"local s='x' for i=1,10 do s=s..s end return strlen(s)",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[1024]");
    assert_eq!(st.allocated(), 2046);

    // Negative control: lift the memory budget and the same doubling runs - 24 doublings are
    // 16 MiB live (32 MiB charged cumulatively), which is what the budget refused above. The
    // 100-doubling form is NOT run without a budget: that is precisely the OOM this instrument
    // exists to replace.
    let mut st = budgeted(10_000, u64::MAX);
    let out = sf_lua::run(
        &mut st,
        "file `big.lua'",
        b"local s='x' for i=1,24 do s=s..s end return strlen(s)",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[16777216]");
    assert_eq!(st.allocated(), (1 << 25) - 2);
    assert!(st.steps() < 10_000, "and the step budget was not the bound");
}

/// The budget is exact, not approximate: zero admits a program that allocates nothing and
/// refuses the first cell, and setting it resets the counter.
#[test]
fn the_memory_budget_is_exact_and_resettable() {
    let mut st = budgeted(10, 0);
    sf_lua::run(&mut st, "file `none.lua'", b"local x = 1 return x").unwrap();
    assert_eq!(st.allocated(), 0);

    let err = sf_lua::run(&mut st, "file `cell.lua'", b"local t={} t[1]=1").unwrap_err();
    assert!(
        err.to_string().contains("memory budget of 0 bytes"),
        "{err}"
    );
    assert_eq!(err.kind, sf_lua::LuaErrorKind::Limit);

    // Re-setting clears what was charged, like the step counter.
    let mut st = budgeted(10, 1024);
    sf_lua::run(
        &mut st,
        "file `one.lua'",
        b"return strlen(strrep('x', 1024))",
    )
    .unwrap();
    assert_eq!(st.allocated(), 1024);
    st.set_alloc_budget(Some(2048));
    assert_eq!(st.allocated(), 0);
}

/// The default is `u64::MAX`: it refuses nothing, so no existing chunk changes behaviour, but
/// the charge still runs and is readable - the instrument cannot be quietly absent.
#[test]
fn the_default_memory_budget_changes_nothing() {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    assert_eq!(st.alloc_budget(), u64::MAX);
    assert_eq!(st.allocated(), 0, "host installation is not billed");
    st.set_step_budget(Some(5_000_000));
    let out = sf_lua::run(
        &mut st,
        "file `big.lua'",
        b"local t={} for i=1,100000 do t[i]=i end return strlen(strrep('x', 1048576)) + getn(t)",
    )
    .unwrap();
    assert_eq!(format!("{out:?}"), "[1148576]");
    assert_eq!(st.allocated(), 100_000 * 48 + 1_048_576);
    assert_eq!(st.alloc_budget(), u64::MAX);
}
