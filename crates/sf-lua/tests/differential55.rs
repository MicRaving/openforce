// SPDX-License-Identifier: GPL-3.0-or-later
//! A differential rig for the Lua 5.5 dialect (LUA-55-PLAN §7, open question 3): the same
//! test vectors run through this runtime and, when one is configured, through a reference
//! `lua` binary.
//!
//! The vectors are ours - each one a small program whose result the 5.5 reference manual
//! states - so nothing is downloaded and the rig works offline. Set `SF_LUA55_BIN` to a
//! directory holding a Lua 5.5 `lua.exe` to also check the vectors against the reference;
//! without it that leg skips (the same shape as the 4.0 reference tests).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

/// `(source, expected stdout)` pairs, each following from the 5.5 reference manual.
/// Number-to-text vectors are left out on purpose: this runtime keeps the 4.0 spelling
/// (`2.0` prints `2`, LUA-55-PLAN §6.1 "ours"), so they would differ from the reference by
/// design.
pub const VECTORS: &[(&str, &str)] = &[
    // 3.4.3 - arithmetic converts between the subtypes.
    (
        "print(1 == 1.0, math.type(1), math.type(1.0), math.type(1 + 1.0))",
        "true\tinteger\tfloat\tfloat\n",
    ),
    // 3.4.1 - floor division and modulo round towards negative infinity.
    ("print(7 // 2, -7 // 2, 7 % -3, -7 % 3)", "3\t-4\t-2\t2\n"),
    // 3.4.8 - `and` binds tighter than `or`.
    ("print(1 or 2 and 3, nil and 1 or 2)", "1\t2\n"),
    // 3.4.7 - `#` on a string is its byte length.
    ("print(#'abc', #'h\\xC3\\xA9')", "3\t3\n"),
    // 3.3.7 - a const local is readable.
    ("local a <const> = 5 print(a)", "5\n"),
    // 3.3.4 - goto skips the rest of the block.
    (
        "for i = 1, 4 do if i % 2 == 0 then goto c end print(i) ::c:: end",
        "1\n3\n",
    ),
    // 6.5 - string library basics.
    (
        "print(('x'):rep(3), ('abc'):sub(2), ('abc'):byte(2))",
        "xxx\tbc\t98\n",
    ),
    // 6.4 - table library basics.
    (
        "local t = {3, 1, 2} table.sort(t) print(table.concat(t, ','), #table.move(t, 1, 3, 2))",
        "1,2,3\t4\n",
    ),
    // 6.7 - math keeps the integer subtype when the result is whole.
    (
        "print(math.floor(3.7), math.type(math.floor(3.7)), math.max(1, 2.5))",
        "3\tinteger\t2.5\n",
    ),
    // 6.1 - select counts every argument, nil included.
    (
        "print(select('#', 1, nil, 3), select(2, 'a', 'b', 'c'))",
        "3\tb\tc\n",
    ),
    // 6.3 - tonumber with a base.
    (
        "print(tonumber('0x10'), tonumber('10', 2), tonumber('10', 8))",
        "16\t2\t8\n",
    ),
    // 6.1 - tostring of the basic values.
    (
        "print(tostring(nil), tostring(true), tostring(12))",
        "nil\ttrue\t12\n",
    ),
    // 6.5 - pack writes the platform's byte order (little here, `>` forces big).
    (
        "print(string.pack('>i4', 1) == '\\0\\0\\0\\1', string.unpack('>i2', '\\1\\2'))",
        "true\t258\t3\n",
    ),
    // 6.6 - utf8 walks a two-byte character.
    (
        "print(utf8.len('h\\xC3\\xA9llo'), utf8.codepoint('\\xC3\\xA9'))",
        "5\t233\n",
    ),
    // 2.4 - __index as a function.
    (
        "local t = setmetatable({}, {__index = function(_, k) return k .. '!' end}) print(t.x)",
        "x!\n",
    ),
    // 2.3 - a pcall catches an error object of any type.
    (
        "local ok, e = pcall(error, {code = 1}) print(ok, type(e), e.code)",
        "false\ttable\t1\n",
    ),
    // 3.3.4 - a label at the end of a block is outside its locals, so `continue` works
    // even with a local declared before it.
    (
        "for i=1,3 do if i==2 then goto continue end local x = i print(x) ::continue:: end",
        "1\n3\n",
    ),
    // 6.1 - assert adds no position to its message.
    ("print(pcall(assert, false, 'msg'))", "false\tmsg\n"),
    // 6.1 - load with an environment: its nested functions use it too.
    (
        "local e = {} load('function g() leaked = 1 end g()', 'c', 't', e)() print(leaked, e.leaked)",
        "nil\t1\n",
    ),
    ("print(load('return 1 + 1')())", "2\n"),
    // 6.5.2 - alignment padding, with and without a maximum alignment.
    ("print(string.packsize('i1i4'), string.packsize('!4i1Xh'))", "5\t2\n"),
    // 6.6 - offset gives the start and end of a character.
    ("print(utf8.offset('h\\xC3\\xA9llo', 2))", "2\t3\n"),
    // 6.2 - unpack expands to several results.
    ("print(select('#', table.unpack({1, 2, 3})))", "3\n"),
];

/// This runtime's output for one vector.
fn ours(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let text = format!("--!lua55\n{src}");
    if let Err(e) = sf_lua::run(&mut st, "vector", text.as_bytes()) {
        panic!("vector {src:?} errored: {e}");
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

#[test]
fn every_vector_runs_as_the_manual_says() {
    for (src, want) in VECTORS {
        assert_eq!(&ours(src), want, "vector: {src}");
    }
}

/// Where the reference 5.5 build lives, if this machine has one (`SF_LUA55_BIN`).
fn reference_lua() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("SF_LUA55_BIN")?);
    for name in ["lua.exe", "lua", "lua55.exe", "lua5.5"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// The same vectors against the reference binary, when one is configured. Skips (with a
/// note) otherwise - the vectors are still checked by the test above.
#[test]
fn the_vectors_match_the_reference_binary() {
    let Some(lua) = reference_lua() else {
        println!("skip: no reference Lua 5.5 binary (set SF_LUA55_BIN)");
        return;
    };
    for (i, (src, want)) in VECTORS.iter().enumerate() {
        let file =
            std::env::temp_dir().join(format!("sf-lua-vector-{}-{i}.lua", std::process::id()));
        std::fs::write(&file, src).unwrap();
        let out = std::process::Command::new(&lua)
            .arg(&file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(&text, want, "reference disagrees with the vector: {src}");
        // And this runtime against the reference, directly.
        assert_eq!(
            ours(src),
            text,
            "this runtime differs from the reference: {src}"
        );
    }
}
