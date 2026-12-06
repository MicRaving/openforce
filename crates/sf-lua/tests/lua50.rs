// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.0 dialect (`lua.org/manual/5.0`): one test per rule the manual states and the
//! 5.1 release notes changed. Expected values follow the 5.0 manual; where this runtime
//! deviates on purpose the test says so.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

fn state() -> sf_lua::State {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st
}

fn out(src: &str) -> String {
    let mut st = state();
    if let Err(e) = sf_lua::run50(&mut st, "test50", src.as_bytes()) {
        panic!("source {src:?} errored: {e}");
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

fn fails(src: &str) -> String {
    let mut st = state();
    match sf_lua::run50(&mut st, "test50", src.as_bytes()) {
        Ok(_) => panic!("source {src:?} should fail"),
        Err(e) => e.message,
    }
}

fn parses(src: &str) -> bool {
    sf_lua::check50("test50", src.as_bytes()).is_ok()
}

#[test]
fn frexp_and_ldexp_are_exact_inverses() {
    // Lua 5.0 manual §5.5: `math.frexp(x)` returns `m, e` with `x = m * 2^e`, `0.5 <= |m| < 1`
    // (`m = 0` for zero); `math.ldexp(m, e)` is `m * 2^e`. Both are computed from the double's
    // bits, so the answers are exact, including a subnormal input.
    let s = out("local m, e = math.frexp(8) print(m, e)\n\
         m, e = math.frexp(-3) print(m, e)\n\
         m, e = math.frexp(0.1) print(math.ldexp(m, e) == 0.1, e)\n\
         m, e = math.frexp(4.9406564584124654e-324) print(m, e, math.ldexp(m, e) > 0)\n\
         print(math.ldexp(1, 1024) == math.ldexp(1, 1023) * 2, math.ldexp(1, -1074) > 0)\n\
         print(math.frexp(0))");
    assert_eq!(
        s,
        "0.5\t4\n-0.75\t2\ntrue\t-3\n0.5\t-1073\ttrue\ntrue\ttrue\n0\t0\n"
    );
}

#[test]
fn varargs_fill_the_implicit_arg_table() {
    // §2.5.8: `arg` holds the extra arguments and `arg.n` counts them; the named
    // parameters are not part of it.
    assert_eq!(
        out("function f(a, b, ...) print(a, b, arg.n, arg[1], arg[2]) end f(1, 2, 3, 4)"),
        "1\t2\t2\t3\t4\n"
    );
    assert_eq!(
        out("function f(...) print(arg.n, tostring(arg)) end f()"),
        "0\ttable\n"
    );
    // A vararg function may name its own `arg`; the implicit one is only there when `...`
    // is in the parameter list, and the implicit table shadows an outer `arg`.
    assert_eq!(
        out("arg = 'outer' function f() print(arg) end f() function g(...) print(arg.n) end g(7)"),
        "outer\n1\n"
    );
    // 5.0 has no `...` expression at all: and, unlike 4.0, `arg` is an ordinary local.
    assert!(!parses("function f(...) return ... end"));
    assert!(fails("function f(...) return ... end").contains("<name> or '(' expected"));
    // The main chunk is vararg too, so `arg.n` is 0 when the host passes nothing.
    assert_eq!(out("print(arg.n, arg[1])"), "0\tnil\n");
}

#[test]
fn numbers_are_doubles_and_print_with_14_digits() {
    // §2.2: number is a double. There is no integer subtype, so 1/2 is 0.5 and 2^53 is a
    // float; `LUAI_NUMFMT` is `%.14g`.
    assert_eq!(
        out("print(1 / 3, 2 / 3, 1e14 + 0.5, 1e13 + 0.5)"),
        "0.33333333333333\t0.66666666666667\t1e+14\t10000000000000\n"
    );
    assert_eq!(out("print(10 / 4, tostring(0.1), 1.5)"), "2.5\t0.1\t1.5\n");
    assert_eq!(out("print(100000000000000 * 10)"), "1e+15\n");
    // Hex numerals arrive in 5.1: `0x10` is `0` followed by the name `x10`, a syntax error.
    assert!(!parses("x = 0x10"));
    assert!(!parses("x = 0X10"));
    // String-to-number still goes through strtod, which accepts the hex form.
    assert_eq!(
        out("print(tonumber('0x10'), tonumber(' 2.5 '), tonumber('1e2x'))"),
        "16\t2.5\tnil\n"
    );
}

#[test]
fn the_language_has_no_later_operators_or_keywords() {
    // No `#`, no `%`, no `//`, no bitwise operators, no labels or `goto`, no attributes
    // (§2.1's token list, §2.5.5's precedence table).
    for src in [
        "print(#'abc')",
        "print(7 % 3)",
        "print(7 // 2)",
        "print(5 & 3)",
        "print(5 | 3)",
        "print(1 << 2)",
        "print(~5)",
        "goto done ::done::",
        "local x <const> = 1",
        "local y <close> = nil",
        "global x = 1",
    ] {
        assert!(!parses(src), "{src} must not parse as Lua 5.0");
    }
    // `true`/`false` are keywords; `goto` and `global` are ordinary names.
    assert_eq!(
        out("print(type(true), type(false), not nil, not 0)"),
        "boolean\tboolean\ttrue\tfalse\n"
    );
    assert_eq!(out("goto, global = 5, 6 print(goto + global)"), "11\n");
}

#[test]
fn and_binds_tighter_than_or_as_in_every_5x() {
    assert_eq!(
        out("print(1 or 2 and 3, nil and 1 or 2, nil or false and 9)"),
        "1\t2\tfalse\n"
    );
    // `..` sits between the comparisons and `+` (§2.5.5), and is right associative.
    assert_eq!(out("print(1 .. 2 .. 3, 1 + 2 .. 3)"), "123\t33\n");
    assert_eq!(out("print(not true == false, -2 ^ 2)"), "true\t-4\n");
}

#[test]
fn long_strings_and_comments_nest_and_have_no_levels() {
    // §2.1: "may contain nested [[ · · · ]] pairs"; `[=[` is not a 5.0 delimiter.
    assert_eq!(out("print([[a[[b]]c]])"), "a[[b]]c\n");
    assert_eq!(out("print([[]])"), "\n");
    assert_eq!(out("print([[line1\nline2]])"), "line1\nline2\n");
    // A newline right after `[[` is skipped.
    assert_eq!(out("print([[x]])"), "x\n");
    assert!(!parses("x = [=[hi]=]"));
    // Nested long comments, and `--[=[` is a short comment (the rest of the line only).
    assert_eq!(out("--[[ a --[[ b ]] c ]] print('after')"), "after\n");
    assert_eq!(
        out("--[=[ not a long comment ]]]]\nprint('after')"),
        "after\n"
    );
    // The 5.0 backslash escapes for brackets.
    assert_eq!(out(r#"print("\a\[\]")"#), "\u{7}[]\n");
}

#[test]
fn a_hash_bang_first_line_is_skipped() {
    assert_eq!(out("#!/usr/bin/lua\nprint(7)"), "7\n");
}

#[test]
fn a_table_for_still_works_in_5_0() {
    // §2.4.5's generic `for` takes an expression list, and 5.0's `OP_TFORPREP` keeps the
    // old compatibility form: a table in the iterator position is iterated with `next`.
    assert_eq!(
        out("local t = {a = 1, b = 2} local s = '' for k, v in t do s = s .. k .. v end print(s)"),
        "a1b2\n"
    );
    // The iterator form works too, and is unaffected.
    assert_eq!(
        out("local t = {a = 1, b = 2} for k, v in pairs(t) do print(k, v) end"),
        "a\t1\nb\t2\n"
    );
    // A non-table in the iterator position is called, so a number is an error at run time.
    assert!(fails("for k, v in 5 do print(k) end").contains("attempt to call"));
}

#[test]
fn the_5_0_standard_library_is_there() {
    assert_eq!(
        out("print(_VERSION, type(string), type(table), type(math), type(os), type(io))"),
        "Lua 5.0\ttable\ttable\ttable\ttable\ttable\n"
    );
    assert_eq!(
        out("local t = {1,2,3} print(table.getn(t), getn(t)) table.setn(t, 2) print(t.n)"),
        "3\t3\n2\n"
    );
    assert_eq!(
        out("local t = {3,1,2} table.sort(t) table.insert(t, 9) table.insert(t, 1, 0) print(table.concat(t, ','), table.remove(t), table.concat(t, ','))"),
        "0,1,2,3,9\t9\t0,1,2,3\n"
    );
    assert_eq!(
        out("local s = '' table.foreachi({'a','b'}, function(i, v) s = s .. i .. v end) print(s)"),
        "1a2b\n"
    );
    assert_eq!(
        out("local s = '' table.foreach({x = 1}, function(k, v) s = s .. k .. v end) print(s)"),
        "x1\n"
    );
    // `gfind`, not `gmatch`.
    assert_eq!(
        out("local r = '' for w in string.gfind('a1b2', '%a') do r = r .. w end print(r)"),
        "ab\n"
    );
    assert_eq!(
        out("print(string.find('hello', 'l+')) print(string.gsub('a.b', '%.', '/')) print(string.format('%d|%s', 7, 'x'))"),
        "3\t4\na/b\t1\n7|x\n"
    );
    assert_eq!(
        out("print(string.len('abc'), string.sub('hello', 2, 3), string.rep('x', 2), string.byte('A'), string.char(66), string.lower('A'), string.upper('a'))"),
        "3\tel\txx\t65\tB\ta\tA\n"
    );
    // math.mod is the modulo; there is no `%` operator.
    assert_eq!(
        out("print(math.mod(7, 3), math.mod(-7, 3), math.floor(2.5), math.ceil(2.5))"),
        "1\t-1\t2\t3\n"
    );
    assert_eq!(
        out("print(math.pow(2, 10), math.log10(1000), math.deg(math.pi), math.rad(180))"),
        "1024\t3\t180\t3.1415926535898\n"
    );
    assert_eq!(
        out("local m, e = math.frexp(8) print(m, e, math.ldexp(0.5, 4))"),
        "0.5\t4\t8\n"
    );
    assert_eq!(
        out("print(math.atan2(1, 1) * 4, math.abs(-2), math.max(1, 5, 3), math.min(1, 5, 3))"),
        "3.1415926535898\t2\t5\t1\n"
    );
    // unpack/getn are globals; construction and unpacking round-trip.
    assert_eq!(
        out("local a, b, c = unpack({7, 8, 9}) print(a, b, c)"),
        "7\t8\t9\n"
    );
    // pcall/error/assert/type/tostring/tonumber/rawget/rawset/next/ipairs/pairs, locally.
    assert_eq!(
        out("print(pcall(function() error('boom') end))"),
        "false\tboom\n"
    );
    assert_eq!(
        out("print(pcall(function() return 1, 2 end))"),
        "true\t1\t2\n"
    );
    assert_eq!(
        out("print(assert(5), type(nil), tostring(true), tonumber('10'))"),
        "5\tnil\ttrue\t10\n"
    );
    assert_eq!(
        out("local t = {} rawset(t, 'k', 1) print(rawget(t, 'k'), rawequal(t, t), next(t))"),
        "1\ttrue\tk\t1\n"
    );
    assert_eq!(
        out("local r = '' for i, v in ipairs({'a', 'b'}) do r = r .. i .. v end print(r)"),
        "1a2b\n"
    );
    // The engine's `dostring` compiles with the 5.0 parser, not the 4.0 one.
    assert_eq!(
        out("print(dostring('return 1 + 1')) print(dostring('x = 0x10'))"),
        "2\nnil\tsyntax error\n"
    );
    // os.* is present; the file-changing ones refuse rather than touch the machine.
    assert_eq!(
        out("print(type(os.time()), type(os.clock()), type(os.date()))"),
        "number\tnumber\tstring\n"
    );
    assert!(fails("os.remove('x')").contains("not available"));
    assert!(fails("os.exit(0)").contains("not available"));
}

#[test]
fn io_is_off_unless_the_host_enables_it() {
    assert!(fails("io.open('x.txt', 'r')").contains("disabled by the host"));
    // Writing is always the state's output sink, which needs no file access.
    assert_eq!(
        out("io.write('a') io.stdout:write('b') io.stderr:write('c') print('d')"),
        "abcd\n"
    );
    let mut st = state();
    sf_lua::set_file_reader(&mut st, |path| {
        (path.eq_ignore_ascii_case("x.txt")).then(|| b"line1\nline2\n".to_vec())
    });
    sf_lua::set_io_enabled(&mut st, true);
    sf_lua::run50(
        &mut st,
        "t",
        b"local f = io.open('x.txt', 'r') print(io.type(f), f:read('*l')) print(f:read('*a')) f:close() print(io.type(f))",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&st.take_output()),
        "file\tline1\nline2\n\nclosed file\n"
    );
}

#[test]
fn dofile_and_loadstring_go_through_the_host_reader() {
    let mut st = state();
    sf_lua::set_file_reader(&mut st, |path| match path {
        "base/script/a.lua" => Some(b"return 1 + 1, 'x'".to_vec()),
        _ => None,
    });
    sf_lua::run50(
        &mut st,
        "t",
        b"local a, b = dofile('base/script/a.lua') print(a, b) print(pcall(dofile, 'missing.lua')) local g = loadstring('return 2 + 3') print(g()) print(loadstring('x ='))",
    )
    .unwrap();
    let text = String::from_utf8_lossy(&st.take_output()).into_owned();
    assert!(
        text.starts_with("2\tx\nfalse\tdofile: cannot open missing.lua\n5\nnil\t"),
        "{text}"
    );
}

#[test]
fn setfenv_getfenv_see_the_global_environment() {
    assert_eq!(out("getfenv().x = 1 print(x)"), "1\n");
    assert_eq!(
        out("function f() return 1 end print(setfenv(f, getfenv()) == f)"),
        "true\n"
    );
    assert!(fails("setfenv(1, {})").contains("only the global environment"));
}

#[test]
fn the_dialect_markers_route_and_defaults_stay() {
    // `--!lua50` selects this dialect through `run`.
    let mut st = state();
    sf_lua::run(&mut st, "m", b"--!lua50\nprint(_VERSION)").unwrap();
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "Lua 5.0\n");
    // An unmarked source is still Lua 4.0, `--!lua55` still 5.5.
    let mut st = state();
    sf_lua::run(&mut st, "m", b"print(1 == 1)").unwrap();
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "1\n");
    let mut st = state();
    sf_lua::run(&mut st, "m", b"--!lua55\nprint(math.type(1), 1 // 2)").unwrap();
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "integer\t0\n");
    // 5.0 has no `math.type` at all (no integer subtype), and `1 // 2` does not parse.
    let mut st = state();
    sf_lua::run(&mut st, "m", b"--!lua50\nprint(math.type)").unwrap();
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "nil\n");
}

#[test]
fn assignment_to_a_loop_variable_is_allowed_in_5_0() {
    // §2.4.5 calls it undefined, not a syntax error (5.4 made it an error).
    assert_eq!(
        out("local s = '' for i = 1, 3 do s = s .. i i = 99 end print(s)"),
        "123\n"
    );
    assert_eq!(
        out("local s = '' for k, v in ipairs({'a','b'}) do s = s .. k k = 9 end print(s)"),
        "12\n"
    );
}

#[test]
fn parser_refuses_what_the_reference_refuses_but_still_parses_the_corpus_style() {
    // A call with a table constructor on the next line is the shipped GDS style.
    assert!(parses(
        "DefineAction -- comment\n{\n\tsName = 'PlayerActivate',\n\tsFunction = 'F',\n}"
    ));
    // `local function`, method definitions and `;` separators.
    assert!(parses(
        "function t.a:b(x) local function f() return x end return f end"
    ));
    // A trailing separator in a constructor, and `[k] = v`.
    assert!(parses("t = {1, 2, [3] = 4, x = 5,}"));
    // `return` ends the block.
    assert!(parses("function f() return 1 end"));
}
