// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.5 dialect (LUA-55-PLAN §6.1): one test per construct the plan lists.
//! Expected values follow the 5.5 reference manual; where this runtime deliberately differs
//! (number-to-text spelling) the test says so.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

fn out(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let text = format!("--!lua55\n{src}");
    if let Err(e) = sf_lua::run(&mut st, "test55", text.as_bytes()) {
        panic!("source {src:?} errored: {e}");
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

fn fails(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let text = format!("--!lua55\n{src}");
    match sf_lua::run(&mut st, "test55", text.as_bytes()) {
        Ok(_) => panic!("source {src:?} should fail"),
        Err(e) => e.message,
    }
}

#[test]
fn integer_and_float_subtypes() {
    assert_eq!(
        out("print(math.type(1), math.type(1.0), math.type(2^2), math.type(7//2))"),
        "integer\tfloat\tfloat\tinteger\n"
    );
    assert_eq!(
        out("print(1 == 1.0, 7 // 2, -7 // 2, 7 % 3, -7 % 3, 7 % -3, 7.5 // 2, 5.5 % 2)"),
        "true\t3\t-4\t1\t2\t-2\t3\t1.5\n"
    );
    assert_eq!(
        out("print(math.maxinteger + 1 == math.mininteger)"),
        "true\n"
    );
    // Ours (plan §6.1): a whole float prints without ".0", as in Lua 4.
    assert_eq!(out("print(4 / 2, 3 / 2, 10 // 4.0)"), "2\t1.5\t2\n");
}

#[test]
fn bitwise_operators_and_precedence() {
    assert_eq!(
        out("print(5 & 3, 5 | 3, 5 ~ 3, ~5, 1 << 4, 256 >> 4, 1 << 64, 3.0 & 1)"),
        "1\t7\t6\t-6\t16\t16\t0\t1\n"
    );
    assert_eq!(out("print(1 | 2 ~ 3 & 4, 1 + 2 << 1)"), "3\t6\n");
    assert!(fails("print(1.5 & 1)").contains("no integer representation"));
}

#[test]
fn and_or_have_separate_precedence() {
    // 4.0 reads `1 or 2 and 3` as `(1 or 2) and 3`; 5.5 as `1 or (2 and 3)`.
    assert_eq!(out("print(1 or 2 and 3, nil and 1 or 2)"), "1\t2\n");
}

#[test]
fn booleans_length_and_varargs() {
    assert_eq!(
        out("print(#{1,2,3}, #'abc', not nil, not 0, type(true))"),
        "3\t3\ttrue\tfalse\tboolean\n"
    );
    assert_eq!(
        out("local function f(...) return select('#', ...), ... end print(f(1, nil, 3))"),
        "3\t1\tnil\t3\n"
    );
    assert_eq!(
        out("local function f(...t) return t.n, t[2] end print(f(5, 6, 7))"),
        "3\t6\n"
    );
    assert_eq!(
        out("print((function(...) return {...} end)(1,2)[2])"),
        "2\n"
    );
}

#[test]
fn closures_capture_by_reference() {
    assert_eq!(
        out("local n = 0 local function inc() n = n + 1 return n end inc() inc() print(n)"),
        "2\n"
    );
    // Each turn of a loop has its own variable.
    assert_eq!(
        out("local fs = {} for i = 1, 3 do fs[i] = function() return i end end print(fs[1](), fs[2](), fs[3]())"),
        "1\t2\t3\n"
    );
}

#[test]
fn goto_and_labels() {
    assert_eq!(
        out("for i = 1, 4 do if i % 2 == 0 then goto continue end print(i) ::continue:: end"),
        "1\n3\n"
    );
    assert_eq!(
        out("local i = 0 ::top:: i = i + 1 if i < 3 then goto top end print(i)"),
        "3\n"
    );
    assert!(fails("goto nowhere").contains("no visible label"));
}

#[test]
fn const_close_and_global_declarations() {
    assert!(sf_lua::parse55("t", b"local x <const> = 1; x = 2", sf_lua::Dialect::Lua55).is_err());
    assert!(sf_lua::parse55("t", b"for i = 1, 2 do i = 5 end", sf_lua::Dialect::Lua55).is_err());
    assert_eq!(
        out("do local c <close> = setmetatable({}, {__close = function() print('closed') end}) print('body') end"),
        "body\nclosed\n"
    );
    assert_eq!(
        out("global x = 5 global function f() return x end print(f())"),
        "5\n"
    );
}

#[test]
fn numeric_for_follows_5_4_rules() {
    assert_eq!(
        out("for i = 3, 1, -1 do io = i end print(math.type(io))"),
        "integer\n"
    );
    assert_eq!(
        out("local n = 0 for i = math.maxinteger - 1, math.maxinteger do n = n + 1 end print(n)"),
        "2\n"
    );
    assert_eq!(out("for i = 1, 2, 0.5 do print(i) end"), "1\n1.5\n2\n");
    assert!(fails("for i = 1, 2, 0 do end").contains("step is zero"));
}

#[test]
fn metatables_and_metamethods() {
    let prelude = "local V = {} V.__index = V V.__add = function(a, b) return setmetatable({x = a.x + b.x}, V) end \
        V.__eq = function(a, b) return a.x == b.x end V.__lt = function(a, b) return a.x < b.x end \
        V.__len = function() return 42 end V.__tostring = function(a) return 'V' .. a.x end \
        V.__call = function(self, y) return self.x + y end V.__concat = function(a, b) return 'cat' end \
        function V.get(self) return self.x end ";
    let new = "local a, b = setmetatable({x = 1}, V), setmetatable({x = 2}, V) ";
    assert_eq!(
        out(&format!(
            "{prelude}{new} print(tostring(a + b), a == b, a < b, #a, a(10), a .. 'z', a:get())"
        )),
        "V3\tfalse\ttrue\t42\t11\tcat\t1\n"
    );
    assert_eq!(out("local t = setmetatable({}, {__newindex = function(t, k, v) rawset(t, k, v * 2) end}) t.a = 4 print(t.a)"), "8\n");
}

#[test]
fn string_methods_pcall_and_library_tables() {
    assert_eq!(out("print(('abc'):upper(), ('x'):rep(3), string.format('%d-%s', 7, true), ('hello'):sub(2, 3))"), "ABC\txxx\t7-true\tel\n");
    assert_eq!(
        out("print(pcall(function() error('boom') end))"),
        "false\tboom\n"
    );
    assert_eq!(out("local t = {3,1,2} table.sort(t) table.insert(t, 9) table.insert(t, 1, 0) print(table.concat(t, ','), table.unpack({1,2}))"), "0,1,2,3,9\t1\t2\n");
    assert_eq!(out("local r = {} for w in ('a b c'):gmatch('%a') do r[#r+1] = w end print(table.concat(r), ('key=v'):match('(%w+)=(%w+)'))"), "abc\tkey\tv\n");
    assert_eq!(
        out("print(table.unpack(table.move({1,2,3}, 1, 3, 2)))"),
        "1\t1\t2\t3\n"
    );
}

#[test]
fn pairs_order_is_insertion_order() {
    assert_eq!(
        out("local t = {} t.z = 1 t.a = 2 t.m = 3 local r = '' for k in pairs(t) do r = r .. k end print(r)"),
        "zam\n"
    );
    assert_eq!(
        out("for i, v in ipairs({'a','b',nil,'d'}) do print(i, v) end"),
        "1\ta\n2\tb\n"
    );
}

#[test]
fn host_functions_see_plain_numbers() {
    // The 4.0 `format` is not 5.5-aware: it must get 7.0, not an integer value.
    assert_eq!(
        out("print(format('%d', 7), getn({1, 2}), strsub('hello', 2, 3))"),
        "7\t2\tel\n"
    );
    assert_eq!(
        out("local t = {} tinsert(t, 5) tinsert(t, true) print(#t, t[1])"),
        "2\t5\n"
    );
}

#[test]
fn the_unmarked_dialect_is_still_lua_4() {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    // `%` is the upvalue sigil, `//` is a syntax error, comparisons give 1/nil.
    sf_lua::run(
        &mut st,
        "t4",
        b"local a = 5 f = function() return %a end print(f(), 1 == 1)",
    )
    .unwrap();
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "5\t1\n");
    assert!(sf_lua::run(&mut st, "t4", b"print(7 // 2)").is_err());
}
