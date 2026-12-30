// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua 4.0 library semantics that the host used to patch around (M-A L3): bare `.` in patterns,
//! `^` / `$` away from the pattern ends, `foreach` / `foreachi` results, and `dostring` results.
//! Expected values follow the pinned reference's lbaselib.c / lstrlib.c.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

fn assert_prints(src: &str, expected: &str) {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    if let Err(e) = sf_lua::run(&mut st, "file `test.lua'", src.as_bytes()) {
        panic!("source {src:?} errored: {e}");
    }
    let out = String::from_utf8_lossy(&st.take_output()).into_owned();
    assert_eq!(out, expected, "source: {src:?}");
}

#[test]
fn a_bare_dot_matches_any_byte() {
    assert_prints("print(strfind('abc','.'))", "1\t1\n");
    assert_prints("print(strfind('abc','b.'))", "2\t3\n");
    assert_prints("print(strfind('abc','.*'))", "1\t3\n");
    assert_prints("print(strfind('abc','a.-c'))", "1\t3\n");
    assert_prints("print(strfind('abc','.?x'))", "nil\n");
    assert_prints("print(gsub('abc','.','x'))", "xxx\t3\n");
    assert_prints("print(gsub('a b','(.)','<%1>'))", "<a>< ><b>\t3\n");
}

#[test]
fn caret_and_dollar_are_ordinary_away_from_the_pattern_ends() {
    assert_prints("print(strfind('a^b','a^b'))", "1\t3\n");
    assert_prints("print(strfind('a$b','a$b'))", "1\t3\n");
    assert_prints("print(strfind('ab$','b$'))", "nil\n");
    assert_prints("print(strfind('ab','b$'))", "2\t2\n");
    assert_prints("print(strfind('ab','^a'))", "1\t1\n");
    assert_prints("print(strfind('ba','^a'))", "nil\n");
    assert_prints("print(gsub('a$b$','%$','!'))", "a!b!\t2\n");
    assert_prints("print(gsub('a$b','a$b','Z'))", "Z\t1\n");
    assert_prints("print(strfind('a^','a^'))", "1\t2\n");
}

#[test]
fn foreach_stops_at_the_first_non_nil_result_and_returns_it() {
    assert_prints(
        "t={10,20,30} n=0 r=foreach(t,function(k,v) n=n+1 if v==20 then return k end end) print(r,n)",
        "2\t2\n",
    );
    assert_prints(
        "t={10,20,30} n=0 r=foreachi(t,function(i,v) n=n+1 if v==20 then return v end end) print(r,n)",
        "20\t2\n",
    );
    assert_prints("print(foreach({1,2},function(k,v) end))", "\n");
    assert_prints("print(foreachi({1,2},function(k,v) end))", "\n");
}

#[test]
fn dostring_returns_values_or_a_marker_or_nil_and_the_error_class() {
    assert_prints("print(dostring('return 1,2'))", "1\t2\n");
    assert_prints("print(type(dostring('x=1')), x)", "userdata\t1\n");
    assert_prints("print(dostring('return nil'))", "nil\n");
    assert_prints(
        "print(dostring('error(\"boom\")'))",
        "nil\trun-time error\n",
    );
    assert_prints("print(dostring('x ='))", "nil\tsyntax error\n");
    assert_prints(
        "function _ERRORMESSAGE(m) print('got') end dostring('error(\"boom\")')",
        "got\n",
    );
}

/// The shipped chunks flush a table constructor's list part every 62 items (`LFIELDS_PER_FLUSH`
/// is `MAXSTACK/4` with `MAXSTACK` 250), so a second `SETLIST` block starts at index 62.
/// n5178.lua's 65-action list had a hole at 63..64 while the executor assumed 64.
#[test]
fn setlist_blocks_are_62_items_wide() {
    const MAXARG_S: u32 = (1 << 25) - 1;
    let pushint = |v: u32| 6 | ((v + MAXARG_S) << 6);
    let setlist = |a: u32, b: u32| 21 | (b << 6) | (a << 15);
    let mut code = vec![17 | (1 << 6)];
    code.extend((1..=62).map(pushint));
    code.push(setlist(0, 62));
    code.extend((63..=65).map(pushint));
    code.push(setlist(1, 3));
    code.push(19); // SETGLOBAL "t"
    let proto = sf_lua::BcProto {
        source: None,
        source_name: std::rc::Rc::from(""),
        line_defined: 0,
        num_params: 0,
        is_vararg: false,
        max_stack: 80,
        loc_vars: Vec::new(),
        line_info: Vec::new(),
        kstr: vec![Some(b"t".to_vec())],
        kvalues: Vec::new(),
        kglobals: Vec::new(),
        knum: Vec::new(),
        kproto: Vec::new(),
        code,
    };
    let closure = sf_lua::bytecode::chunk_value(proto);
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    sf_lua::call_value(&mut st, &closure, Vec::new()).unwrap();
    let sf_lua::Value::Table(t) = st.get_global("t") else {
        panic!("t is not a table");
    };
    for i in 1..=65u32 {
        let got = t.borrow().raw_get(&sf_lua::Value::num(f64::from(i)));
        assert_eq!(got.as_number(), Some(f64::from(i)), "t[{i}]");
    }
}

#[test]
fn tonumber_reads_a_base_the_scripts_data_is_registered_under() {
    // The register's `kGdObjMonumentHuman = tonumber("303", 16)` is 0x303, not 303. Lua 4.0
    // reads plain digits only: a letter is no digit in any base, and a number argument
    // coerces to its string first.
    assert_prints(
        "print(tonumber('303', 16), tonumber('10', 2), tonumber('z', 36), tonumber(' 3', 16))",
        "771\t2\tnil\tnil\n",
    );
    assert_prints("print(tonumber('303'), tonumber(303, 16))", "303\t771\n");
}

#[test]
fn date_never_reads_the_wall_clock() {
    // A state the host never gave a clock reads the epoch, in every run; the host's clock wins
    // once set (MP-01: the VM is a pure function of its inputs).
    std::env::remove_var("OPENFORCE_LUA_FIXED_TIME");
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let src = b"print(date('%Y %H:%M:%S'))";
    sf_lua::run(&mut st, "file `a.lua'", src).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    sf_lua::run(&mut st, "file `b.lua'", src).unwrap();
    st.set_clock(3661.0);
    sf_lua::run(&mut st, "file `c.lua'", src).unwrap();
    let out = String::from_utf8_lossy(&st.take_output()).into_owned();
    assert_eq!(out, "1970 00:00:00\n1970 00:00:00\n1970 01:01:01\n");
}

/// `t.n` is script-writable, so every consumer that casts it, reserves for it or loops to it
/// validates it first and charges the allocation; `getn` alone keeps reporting the raw field.
#[test]
fn a_script_written_n_is_bounded_before_a_consumer_uses_it() {
    const MIB: u64 = 1 << 20;
    let budgeted = || {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(1_000_000));
        st.set_alloc_budget(Some(MIB));
        st
    };
    // n < 0 used to reach Vec::with_capacity(usize::MAX) in sort/call (a host panic) and to
    // run tinsert/tremove/foreachi on a negative count.
    for src in [
        "t={} t.n=-1 sort(t)",
        "t={} t.n=-1 call(function() end, t)",
        "t={} t.n=-1 tinsert(t, 5)",
        "t={} t.n=-1 tremove(t)",
        "t={} t.n=-1 foreachi(t, function() end)",
    ] {
        let mut st = budgeted();
        match sf_lua::run(&mut st, "file `n.lua'", src.as_bytes()) {
            Err(e) => assert_eq!(e.kind, sf_lua::LuaErrorKind::Runtime, "{src}: {e}"),
            Ok(_) => panic!("{src}: no error"),
        }
        assert!(
            st.allocated() <= 48,
            "{src}: only the `t.n' write was charged, {} bytes",
            st.allocated()
        );
    }
    // Beyond the cell bound: refused before any cast, reserve or loop.
    for src in [
        "t={} t.n=1e9 sort(t)",
        "t={} t.n=1e9 call(function() end, t)",
        "t={} t.n=1e9 tinsert(t, 5)",
        "t={} t.n=1e9 tremove(t)",
    ] {
        let mut st = budgeted();
        match sf_lua::run(&mut st, "file `n.lua'", src.as_bytes()) {
            Err(e) => assert_eq!(e.kind, sf_lua::LuaErrorKind::Runtime, "{src}: {e}"),
            Ok(_) => panic!("{src}: no error"),
        }
        assert!(
            st.allocated() <= 48,
            "{src}: only the `t.n' write was charged, {} bytes",
            st.allocated()
        );
    }
    // Within the bound but over the budget: the slice is charged before it exists.
    let mut st = budgeted();
    let err = sf_lua::run(&mut st, "file `n.lua'", b"t={} t.n=1000000 sort(t)").unwrap_err();
    assert_eq!(err.kind, sf_lua::LuaErrorKind::Limit, "{err}");
    assert!(st.allocated() <= MIB, "charged {}", st.allocated());
    // getn keeps the raw field for compatibility.
    assert_prints("t={} t.n=-1 print(getn(t))", "-1\n");
}

/// The huge positive `n` on its own: `sort`/`call` used to iterate it without a bound (the
/// run never returned), so this is the case a shell timeout, not an assertion, catches on the
/// old code.
#[test]
fn a_huge_script_written_n_is_refused_before_it_loops() {
    const MIB: u64 = 1 << 20;
    for src in [
        "t={} t.n=1e9 sort(t)",
        "t={} t.n=1e9 call(function() end, t)",
    ] {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(1_000_000));
        st.set_alloc_budget(Some(MIB));
        let err = sf_lua::run(&mut st, "file `n.lua'", src.as_bytes()).unwrap_err();
        assert_eq!(err.kind, sf_lua::LuaErrorKind::Runtime, "{src}: {err}");
        assert!(
            st.allocated() <= 48,
            "{src}: only the `t.n' write was charged, {} bytes",
            st.allocated()
        );
    }
}
