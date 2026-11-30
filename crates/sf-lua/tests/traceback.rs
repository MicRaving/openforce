// SPDX-License-Identifier: GPL-3.0-or-later
//! The traceback a failed call carries (scripts-r70).
//!
//! The owner wants a failed Lua call to say *where* it failed in the console, not only that it
//! did: the chunk, the line, the function and a few frames. The engine's own line names the NPC
//! and a Lua code (`0x008D0750`, SCRIPT-01-04); these tests pin the host's richer report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_lua::{State, Value};

/// Run `src` as the chunk `file `test.lua'' and answer the error it raised.
fn run_err(src: &str) -> sf_lua::LuaError {
    let mut st = State::new();
    sf_lua::install(&mut st);
    match sf_lua::run(&mut st, "file `test.lua'", src.as_bytes()) {
        Ok(_) => panic!("the chunk was expected to raise"),
        Err(e) => e,
    }
}

#[test]
fn an_error_in_a_callback_names_file_line_function_and_frames() {
    let e = run_err(
        "function outer()\n  inner()\nend\nfunction inner()\n  local t = nil\n  return t.field\nend\nouter()\n",
    );
    // The message is the reference's, unwrapped.
    assert!(
        e.message.contains("attempt to index"),
        "the error text is the reference's: {}",
        e.message
    );
    // The innermost frame is the failing function, on the statement that failed.
    let (file, line) = e.location().expect("the error carries a location");
    assert_eq!(
        file, "test.lua",
        "the chunk name, without the `file` wrapper"
    );
    assert_eq!(line, 6, "the `return t.field` statement's line");
    let trace = e.traceback(3);
    assert!(
        trace.contains("inner"),
        "the failing function is named: {trace}"
    );
    assert!(
        trace.contains("outer"),
        "the caller is in the traceback: {trace}"
    );
    assert!(
        trace.contains("test.lua:2"),
        "the caller's line is the call it made: {trace}"
    );
    assert!(
        trace.contains("test.lua:6"),
        "the failing line is in the traceback: {trace}"
    );
}

#[test]
fn the_messages_own_line_wins_over_a_stale_frame() {
    // The 5.5 front end writes `line N:` into the message; a frame's line is only the last one
    // the machine noted, which can be an earlier statement (scripts-r70 review).
    let mut e = sf_lua::LuaError::runtime("line 7: attempt to index a nil value");
    e.frames = vec![sf_lua::Frame {
        source: "mod.lua".to_string(),
        line: 2,
        function: "handler".to_string(),
    }];
    assert_eq!(e.location(), Some(("mod.lua".to_string(), 7)));
    // A message with a `source:line:` of its own wins as well.
    let mut e = sf_lua::LuaError::runtime("script/x.lua:9: boom");
    e.frames = vec![sf_lua::Frame {
        source: "other.lua".to_string(),
        line: 3,
        function: "f".to_string(),
    }];
    assert_eq!(e.location(), Some(("script/x.lua".to_string(), 9)));
}

#[test]
fn a_host_function_that_raises_is_named_as_the_called_function() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    st.set_global(
        "Refuse",
        Value::Function(alloc_rc(Refusing { name: "Refuse" })),
    );
    let e = match sf_lua::run(&mut st, "file `mod.lua'", b"local x = 1\nRefuse(x)\n") {
        Ok(_) => panic!("the call was expected to raise"),
        Err(e) => e,
    };
    assert_eq!(e.called.as_deref(), Some("Refuse"));
    let (file, line) = e.location().expect("the call site is known");
    assert_eq!(file, "mod.lua");
    assert_eq!(line, 2);
}

/// A function that always raises, named `name` (the shape a host binding has).
struct Refusing {
    name: &'static str,
}

fn alloc_rc(f: Refusing) -> std::rc::Rc<dyn sf_lua::LuaFn> {
    std::rc::Rc::new(f)
}

impl sf_lua::LuaFn for Refusing {
    fn call(&self, _st: &mut State, _args: &[Value]) -> Result<Vec<Value>, sf_lua::LuaError> {
        let mut e = sf_lua::LuaError::runtime("bad argument #1 to `Refuse' (number expected)");
        e.called = Some(self.name.to_string());
        Err(e)
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}
