// SPDX-License-Identifier: GPL-3.0-or-later
//! What a **successful** Lua call costs (scripts-r70 review, should-fix 1 and 2).
//!
//! The report's data (a frame's chunk, function and line) is only ever read when an error is
//! reported, so a call that succeeds must not allocate and must not touch the chunk's line table.
//! Two checks: a counting allocator proves the call itself allocates nothing, and a timing loop
//! prints ns/call for one million calls (no assertion: `--nocapture` shows the number).
//!
//! `cargo test -p sf-lua --test call_cost -- --nocapture`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use sf_lua::{BcProto, State, Value};

thread_local! {
    /// Whether this thread is counting, and what it has counted: per thread, so the tests the
    /// harness runs beside this one are not in the number.
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

/// A counting pass-through allocator: counts only while the current thread armed it.
struct Counting;

fn count_one() {
    if ARMED.try_with(Cell::get).unwrap_or(false) {
        let _ = ALLOCS.try_with(|c| c.set(c.get().saturating_add(1)));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_one();
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count_one();
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Count the allocations `f` makes on this thread.
fn allocations_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let _ = ALLOCS.try_with(|c| c.set(0));
    let _ = ARMED.try_with(|c| c.set(true));
    let out = f();
    let _ = ARMED.try_with(|c| c.set(false));
    let n = ALLOCS.try_with(Cell::get).unwrap_or(0);
    (out, n)
}

/// A state with one empty Lua 4.0 function, and the value to call.
fn empty_function() -> (State, Value) {
    let mut st = State::new();
    sf_lua::install(&mut st);
    sf_lua::run(
        &mut st,
        "file `cost.lua'",
        b"function nothing()\n  return 1\nend\n",
    )
    .unwrap();
    let f = st.get_global("nothing");
    (st, f)
}

/// A hand-built bytecode chunk that only returns: the retail shape (a `BcProto` and `OP_END`).
fn empty_bytecode() -> (State, Value) {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let proto = BcProto {
        source: Some(b"cost.lua".to_vec()),
        source_name: Rc::from("cost.lua"),
        line_defined: 1,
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
        code: vec![sf_lua::bcexec::OP_END],
    };
    let f = sf_lua::bytecode::chunk_value(proto);
    (st, f)
}

#[test]
fn a_call_frame_allocates_nothing() {
    // The contract of should-fix 1: a frame push/pop is a shared-pointer clone and a drop. The
    // stack itself is warmed first (its `Vec` grows once, on the first frames of the session).
    let mut st = State::new();
    let source: Rc<str> = Rc::from("file `cost.lua'");
    let name: Rc<str> = Rc::from("nothing");
    for _ in 0..16 {
        st.push_frame(Rc::clone(&source), Some(Rc::clone(&name)), 1);
        st.pop_frame();
    }
    let (_, allocs) = allocations_of(|| {
        for _ in 0..10_000 {
            st.push_frame(Rc::clone(&source), Some(Rc::clone(&name)), 1);
            st.pop_frame();
        }
    });
    assert_eq!(allocs, 0, "ten thousand frames, no allocation");
}

#[test]
fn a_successful_call_reports_its_allocations() {
    // The whole call still allocates what the machines always did (the returned values' `Vec`,
    // the frame's slots): the number is printed, and the traceback must not add to it - the same
    // count before and after the frames became shared pointers, minus the two/four strings the
    // review found. `a_call_frame_allocates_nothing` is the exact assertion.
    let (mut st, f) = empty_function();
    for _ in 0..16 {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let (_, allocs) = allocations_of(|| {
        for _ in 0..1000 {
            sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
        }
    });
    println!("cost: {allocs} allocations per 1000 successful source calls");
    assert!(
        allocs <= 8000,
        "the machine's own allocations only ({allocs} per 1000 calls)"
    );

    let (mut st, f) = empty_bytecode();
    for _ in 0..16 {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let (_, allocs) = allocations_of(|| {
        for _ in 0..1000 {
            sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
        }
    });
    println!("cost: {allocs} allocations per 1000 successful bytecode calls");
    assert!(
        allocs <= 8000,
        "the machine's own allocations only ({allocs} per 1000 calls)"
    );
}

#[test]
fn a_successful_call_costs_nanoseconds() {
    const CALLS: usize = 1_000_000;
    let (mut st, f) = empty_function();
    // Warm the allocator and the caches the first call fills, then time the same work.
    for _ in 0..1000 {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let began = Instant::now();
    for _ in 0..CALLS {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let each = began.elapsed().as_secs_f64() * 1e9 / CALLS as f64;
    println!("cost: {each:.1} ns per successful source call ({CALLS} calls)");

    let (mut st, f) = empty_bytecode();
    for _ in 0..1000 {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let began = Instant::now();
    for _ in 0..CALLS {
        sf_lua::call_value(&mut st, &f, Vec::new()).unwrap();
    }
    let each = began.elapsed().as_secs_f64() * 1e9 / CALLS as f64;
    println!("cost: {each:.1} ns per successful bytecode call ({CALLS} calls)");
}
