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
    // A label at the end of a block is outside its locals (§3.3.4), so `continue`
    // works even when locals are declared before it.
    assert_eq!(
        out("for i=1,3 do if i==2 then goto continue end local x = i print(x) ::continue:: end"),
        "1\n3\n"
    );
    // `;` and more labels are void statements: the label is still at the end.
    assert_eq!(
        out("do goto c local x = 1 ::c:: ; ::d:: end print('ok')"),
        "ok\n"
    );
    // ... but a `repeat` block does not end at `until`: its locals stay in scope.
    assert!(fails("repeat goto cont local x = 1 ::cont:: until true")
        .contains("jumps into the scope of local 'x'"));
    // A closure made before the jump keeps its own locals.
    assert_eq!(
        out("local f for i=1,1 do local x = 42 f = function() return x end goto done ::done:: end print(f())"),
        "42\n"
    );
    // A forward jump out of a nested block lands in the outer scope: the inner `x` is
    // gone, the outer one is not.
    assert_eq!(
        out("local x = 1 do local x = 2 goto out end ::out:: print(x)"),
        "1\n"
    );
    // A goto may leave a loop, and a block may jump to a label after it.
    assert_eq!(
        out("local i = 0 while true do i = i + 1 if i == 3 then goto done end end ::done:: print(i)"),
        "3\n"
    );
    assert_eq!(
        out("do goto skip end print('no') ::skip:: print('yes')"),
        "yes\n"
    );
    // The static rules of 5.5 (the parser refuses these).
    assert!(fails("do ::l:: end goto l").contains("no visible label"));
    assert!(
        fails("goto l local x = 1 ::l:: print(x)").contains("jumps into the scope of local 'x'")
    );
    // The same jump with the label at the block's end is legal (§3.3.4: the label is
    // outside x's scope), and x is simply left behind.
    assert_eq!(out("goto l local x = 1 ::l::"), "");
    assert!(fails("::l:: ::l::").contains("already defined"));
    assert!(fails("break").contains("break outside a loop"));
    // A label in an enclosing block is not visible inside a nested function.
    assert!(fails("::l:: local f = function() goto l end").contains("no visible label"));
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
        out("global print global x = 5 global function f() return x end print(f())"),
        "5\n"
    );
}

#[test]
fn global_declarations_are_strict_where_declared() {
    // A declared global is read and written freely, inside its block and outside.
    assert_eq!(out("global print, x do x = 1 end print(x)"), "1\n");
    // Inside the scope of a declaration, an undeclared name is refused (both ways).
    assert!(fails("global x y = 1").contains("variable 'y' not declared"));
    assert!(fails("global x, print print(y)").contains("variable 'y' not declared"));
    // ... but only inside it: the declaration ends with its block.
    assert_eq!(out("do global z end print('ok')"), "ok\n");
    // `global *` re-opens every name; `global<const> *` makes the undeclared ones
    // read-only.
    assert_eq!(out("global a global * b = 2 print(b)"), "2\n");
    assert!(fails("global<const> * y = 1").contains("attempt to assign to const variable 'y'"));
    assert_eq!(out("global<const> * print(math.pi > 3)"), "true\n");
    // The initialiser of a global declaration refuses a non-nil variable.
    assert!(fails("global q = 1 global q = 2").contains("already defined"));
    // A function body inside a strict block follows the same rule.
    assert!(fails("global a local f = function() return b end").contains("not declared"));
    // A declared name stays writable through a later declaration of another name.
    assert_eq!(out("global x, y, print x = 1 y = 2 print(x + y)"), "3\n");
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
        out("print(pcall(function() error('boom', 0) end))"),
        "false\tboom\n"
    );
    assert_eq!(
        out("print(pcall(function() error('boom') end))"),
        "false\tline 2: boom\n"
    );
    assert_eq!(
        out("local t = {code = 7} local ok, e = pcall(function() error(t) end) print(ok, type(e), e.code)"),
        "false\ttable\t7\n"
    );
    assert_eq!(out("print(pcall(function() error(42) end))"), "false\t42\n");
    assert_eq!(
        out("print(xpcall(function() error({code = 3}) end, function(e) return 'handled ' .. e.code end))"),
        "false\thandled 3\n"
    );
    assert_eq!(
        out("print(pcall(function() assert(false, 'nope') end))"),
        "false\tnope\n"
    );
    assert_eq!(out("print(pcall(assert, true, 'x'))"), "true\ttrue\tx\n");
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
fn utf8_library() {
    // char encodes up to 0x7FFFFFFF (the original six-byte form); the round trip with
    // lax decoding proves it.
    assert_eq!(out("print(utf8.char(72, 105, 0x20AC))"), "Hi\u{20AC}\n");
    assert_eq!(out("print(#utf8.charpattern)"), "14\n");
    assert_eq!(
        out("print(utf8.char(0x7FFFFFFF) == '\\xFD\\xBF\\xBF\\xBF\\xBF\\xBF')"),
        "true\n"
    );
    assert_eq!(
        out("print(utf8.len('h\u{E9}llo'), utf8.len('h\u{E9}llo', 2, 3))"),
        "5\t1\n"
    );
    // An invalid sequence: len gives fail plus its position, codepoint raises.
    assert_eq!(out("print(utf8.len('a\\xFFb'))"), "nil\t2\n");
    assert!(fails("print(utf8.codepoint('a\\xFFb', 2))").contains("invalid UTF-8 code"));
    // A stray continuation byte ends the walk with an error, not silently.
    assert!(
        fails("for p, c in utf8.codes('a\\x80') do print(p, c) end").contains("invalid UTF-8 code")
    );
    assert_eq!(
        out("print(utf8.codepoint('h\u{E9}llo', 1, -1))"),
        "104\t233\t108\t108\t111\n"
    );
    // Surrogates and values above 0x10FFFF need lax.
    assert_eq!(out("print(utf8.len('\\xED\\xA0\\x80'))"), "nil\t1\n");
    assert_eq!(
        out("print(utf8.len('\\xED\\xA0\\x80', 1, -1, true))"),
        "1\n"
    );
    assert_eq!(
        out("print(utf8.codepoint('\\xED\\xA0\\x80', 1, 1, true))"),
        "55296\n"
    );
    // Overlong is refused even lax.
    assert_eq!(
        out("print(utf8.len('\\xC0\\x80', 1, -1, true))"),
        "nil\t1\n"
    );
    // codes walks characters with their byte positions.
    assert_eq!(
        out("local r = '' for p, c in utf8.codes('h\u{E9}') do r = r .. p .. ':' .. c .. ' ' end print(r)"),
        "1:104 2:233 \n"
    );
    // offset returns the start and end of the n-th character ('héllo' is 6 bytes).
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', 2))"), "2\t3\n");
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', -1))"), "6\t6\n");
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', 6))"), "7\t7\n");
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', 7))"), "nil\n");
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', 8))"), "nil\n");
    assert_eq!(out("print(utf8.offset('h\u{E9}llo', 0, 3))"), "2\t3\n");
}

#[test]
fn string_pack_and_unpack() {
    // Little endian by default; `>` switches the items after it.
    assert_eq!(
        out("print(string.pack('i4', 0x12345678) == '\\x78\\x56\\x34\\x12')"),
        "true\n"
    );
    assert_eq!(
        out("print(string.pack('>i4', 1) == '\\0\\0\\0\\1')"),
        "true\n"
    );
    assert_eq!(
        out("print(string.unpack('i4', '\\x78\\x56\\x34\\x12'))"),
        "305419896\t5\n"
    );
    assert_eq!(
        out("print(string.unpack('<i2', string.pack('<i2', -2)))"),
        "-2\t3\n"
    );
    // An unsigned option reads Lua integers as unsigned.
    assert_eq!(
        out("print(string.unpack('I1', '\\xFF'), string.unpack('i1', '\\xFF'))"),
        "255\t-1\t2\n"
    );
    // Alignment: `!4` pads i1 before i4 to a 4-byte boundary; X aligns without data.
    assert_eq!(
        out("print(string.packsize('i1i4'), string.packsize('!4i1i4'), string.packsize('!4i1Xi4i4'), string.packsize('hHjJT'), string.packsize('!4i1Xh'))"),
        "5\t8\t8\t28\t2\n"
    );
    // Strings: z is zero-terminated, s1 has a one-byte length, c3 is padded.
    assert_eq!(
        out("print(#string.pack('z', 'abc'), string.unpack('z', 'abc\\0rest'))"),
        "4\tabc\t5\n"
    );
    assert_eq!(out("print(string.unpack('s1', '\\3abc'))"), "abc\t5\n");
    assert_eq!(out("print(string.unpack('c3', 'ab\\0'))"), "ab\u{0}\t4\n");
    // Floats are IEEE, in the format's byte order.
    assert_eq!(
        out("print(string.unpack('f', string.pack('f', 0.5)))"),
        "0.5\t5\n"
    );
    assert_eq!(
        out("print(string.unpack('>d', string.pack('>d', -2.25)))"),
        "-2.25\t9\n"
    );
    assert_eq!(
        out("print(string.pack('d', 1.0) == string.pack('j', 4607182418800017408))"),
        "true\n"
    );
    // The refusals.
    assert!(fails("print(string.pack('i1', 200))").contains("overflow"));
    assert!(fails("print(string.pack('c2', 'abc'))").contains("longer"));
    assert!(fails("print(string.unpack('i4', 'ab'))").contains("too short"));
    assert!(fails("print(string.packsize('z'))").contains("variable-length"));
    // Padding and alignment are reads too: they must lie inside the data.
    assert!(fails("print(string.unpack('xxx', 'a'))").contains("too short"));
    assert!(fails("print(string.unpack('!4i4', 'ab'))").contains("too short"));
    // An alignment must be a power of 2 when one applies ...
    assert!(fails("print(string.packsize('!4i3'))").contains("power of 2"));
    assert_eq!(out("print(string.packsize('i3'))"), "3\n");
    // ... and X takes a sized option only.
    assert!(fails("print(string.packsize('Xz'))").contains("invalid next option"));
    assert!(fails("print(string.packsize('Xc4'))").contains("invalid next option"));
    // A format promising more than the reference's limit is refused.
    assert!(fails("print(string.packsize(string.rep('c16777216', 128)))").contains("too large"));
    assert!(fails("print(string.pack('z', 'a\\0b'))").contains("zeros"));
    assert!(fails("print(string.pack('w', 1))").contains("invalid next option"));
    // An offset: unpack reports where the next read starts.
    assert_eq!(
        out("print(string.unpack('i2', '\\1\\0\\2\\0', 3))"),
        "2\t5\n"
    );
}

#[test]
fn load_and_sandboxed_require() {
    // load runs a chunk, with an optional environment.
    assert_eq!(out("local f = load('return 1 + 2') print(f())"), "3\n");
    assert_eq!(
        out("local f = load('x = x + 1 return x', 'c', 't', {x = 10}) print(f(), f())"),
        "11\t12\n"
    );
    // A syntax error is fail plus the message; bytecode cannot be loaded.
    assert_eq!(
        out("local f, e = load('return )') print(f, e ~= nil)"),
        "nil\ttrue\n"
    );
    assert_eq!(out("local f = load('\\27Lua') print(f)"), "nil\n");
    // The reader-function form.
    assert_eq!(
        out("local parts = {'return ', '40 + 2'} local i = 0 local f = load(function() i = i + 1 return parts[i] end) print(f())"),
        "42\n"
    );
    // The env reaches every nested closure, method and global function.
    assert_eq!(
        out("local e = {} load('function g() leaked = 1 end g()', 'c', 't', e)() print(leaked, e.leaked)"),
        "nil\t1\n"
    );
    assert_eq!(
        out("local e = {v = 7} print(load('return (function() return v end)()', 'c', 't', e)())"),
        "7\n"
    );
    // A metatable on the env is honoured: __index for reads, __newindex for writes.
    assert_eq!(
        out("local e = setmetatable({}, {__index = {math = math}}) print(load('return math.pi > 3', 'c', 't', e)())"),
        "true\n"
    );
    assert_eq!(
        out("local e = setmetatable({}, {__newindex = function(t, k, v) rawset(t, k, v * 2) end}) load('w = 5', 'c', 't', e)() print(e.w)"),
        "10\n"
    );
    // A `global` declaration inside the env goes to it.
    assert_eq!(
        out("local e = {} print(load('global x = 2 return x', 'c', 't', e)(), e.x)"),
        "2\t2\n"
    );
    // A non-table env is kept as given, so it raises instead of using the real globals.
    assert_eq!(
        out("local ok, err = pcall(load('x = 1', 'c', 't', 42)) print(ok, x)"),
        "false\tnil\n"
    );
    // require reads only what the host's loader gives it.
    assert_eq!(
        with_loader("local m = require('greet') print(m.hi(), require('greet') == m)"),
        "hello\ttrue\n"
    );
    assert_eq!(
        with_loader("print(require('counter'), require('counter'))"),
        "1\t1\n"
    );
    assert!(with_loader_fails("require('nope')").contains("not found"));
}

/// Run with a module loader over an in-memory mod: no filesystem is involved.
fn with_loader(src: &str) -> String {
    run_with_loader(src)
}
fn with_loader_fails(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::set_module_loader(&mut st, mod_files);
    let text = format!("--!lua55\n{src}");
    match sf_lua::run(&mut st, "test55", text.as_bytes()) {
        Ok(_) => panic!("source {src:?} should fail"),
        Err(e) => {
            let _ = st.take_output();
            e.message
        }
    }
}

fn run_with_loader(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::set_module_loader(&mut st, mod_files);
    let text = format!("--!lua55\n{src}");
    if let Err(e) = sf_lua::run(&mut st, "test55", text.as_bytes()) {
        panic!("source {src:?} errored: {e}");
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

/// The mod's files: a module name to a module, nothing else.
fn mod_files(_asking: &str, name: &str) -> Option<sf_lua::LoadedModule> {
    let (key, source): (&str, &[u8]) = match name {
        "greet" => (
            "script/mod/greet.lua",
            b"--!lua55\nreturn {hi = function() return 'hello' end}",
        ),
        // Unmarked: it runs with the caller's dialect (5.5).
        "counter" => (
            "script/mod/counter.lua",
            b"count = (count or 0) + 1 return count",
        ),
        _ => return None,
    };
    Some(sf_lua::LoadedModule {
        key: key.to_string(),
        source: source.to_vec(),
    })
}

#[test]
fn a_runaway_load_reader_stops_at_the_step_budget() {
    // A native reader that always returns a piece: only the loop's own step charge
    // stops it (a Lua reader charges through its body anyway).
    for reader in ["tostring", "function() return 'x' end"] {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(10_000));
        let src = format!("--!lua55\nload({reader})");
        let r = sf_lua::run(&mut st, "t", src.as_bytes());
        match r {
            Err(e) => assert_eq!(e.kind, sf_lua::LuaErrorKind::Limit, "{}", e.message),
            Ok(_) => panic!("an endless reader must not finish ({reader})"),
        }
    }
}

#[test]
fn assert_and_error_objects() {
    // assert adds no position, and its message is the error object as given.
    assert_eq!(out("print(pcall(assert, false, 'msg'))"), "false\tmsg\n");
    assert_eq!(
        out("print(pcall(assert, false))"),
        "false\tassertion failed!\n"
    );
    assert_eq!(out("print(pcall(assert, false, 12))"), "false\t12\n");
    assert_eq!(out("print(pcall(assert, false, nil))"), "false\tnil\n");
    // error(nil) has no position prefix either; level 0 never adds one.
    assert_eq!(out("print(pcall(error, nil))"), "false\tnil\n");
    assert_eq!(out("print(pcall(error, 'x', 0))"), "false\tx\n");
    // A truthy assert returns all its arguments.
    assert_eq!(out("print(assert(1, 'a', 'b'))"), "1\ta\tb\n");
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
