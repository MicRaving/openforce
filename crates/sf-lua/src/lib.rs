// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-lua - the Lua 4.0 runtime the engine embeds (WP-06), plus the Lua 5.0 and Lua 5.5
//! front ends the second game's scripts need.
//!
//! Layer 3. The shipped scripts *are* the gameplay logic (10,523 official files under
//! `game_data/lua_sources`), so this is the largest single technical risk in the plan: the
//! differential harness against the pinned upstream Lua 4.0 is what turns "works" into a
//! measured statement (`docs/PLAN.md` WP-06, `docs/FORMATS.md` the script rows).
//!
//! Two more dialects live here for SpellForce 2: Lua 5.0 ([`Dialect::Lua50`], source and
//! precompiled chunks - its DLC campaigns ship only bytecode) and Lua 5.5
//! ([`Dialect::Lua55`], the migration target). The 4.0 rules below are the ones the first
//! game's scripts rely on.
//!
//! The dialect is **Lua 4.0, not 5.x**: no `%` operator, no `#` operator, no `local function`,
//! no `:` call syntax, no `pairs`/`ipairs`/`pcall`, no `string`/`math`/`table` *tables* — those
//! functions are globals — and upvalues are frozen through `%name` rather than captured
//! implicitly. All of that was measured against the reference binary built from the pinned
//! `lua-4.0.tar.gz` (see `evidence/`).

use std::rc::Rc;

pub mod ast;
pub mod ast55;
pub mod bc50;
pub mod bcexec;
pub mod bcexec50;
pub mod bytecode;
pub mod compile;
pub mod error;
pub mod interp;
pub mod interp55;
pub mod lex;
pub mod math;
pub mod num;
pub mod parse;
pub mod parse55;
pub mod pattern;
pub mod stdlib;
pub mod stdlib50;
pub mod stdlib55;
pub mod value;
pub mod vm;

pub use bc50::{undump50, Proto50};
pub use bcexec::BcClosure;
pub use bytecode::{undump, BcProto};
pub use compile::{compile, compile_chunk};
pub use error::{Frame, LuaError, LuaErrorKind, R};
pub use interp::{call_value, run_chunk, LuaClosure};
pub use lex::{lex, Lexed, Token};
pub use lex::{wants_lua50, wants_lua55, Dialect, LUA50_MARKER, LUA55_MARKER};
pub use num::{format_number, string_to_number};
pub use parse::parse;
pub use parse55::{parse50, parse55};
pub use stdlib::install;
pub use stdlib50::{set_file_reader, set_io_enabled};
pub use stdlib55::{set_module_loader, LoadedModule};
pub use value::{lstr, Event, LuaFn, LuaString, Table, Tag, UserData, Value};
pub use vm::State;

/// Parse a chunk and run it, returning its results.
///
/// `chunk_name` is the spelling the reference uses in error messages, e.g. `file `x.lua'` or
/// `string "print(1)"`. This is the entry point a host uses for a script file.
pub fn run(st: &mut State, chunk_name: &str, src: &[u8]) -> R<Vec<Value>> {
    if lex::wants_lua55(src) {
        return run55(st, chunk_name, src);
    }
    if lex::wants_lua50(src) {
        return run50(st, chunk_name, src);
    }
    let chunk = parse(chunk_name, src)?;
    run_chunk(st, &chunk)
}

/// Compile a chunk's bytes and run it: the form a host uses for a precompiled script.
///
/// This is the T6.6 load path (ledger WPF-7): retail ships bytecode, so the loader takes
/// bytecode; `run` stays the entry point for loose sources and mods.
pub fn run_bytecode(st: &mut State, chunk_name: &str, bytes: &[u8]) -> R<Vec<Value>> {
    let proto = undump(chunk_name, bytes)?;
    let closure = bytecode::chunk_value(proto);
    call_value(st, &closure, Vec::new())
}

/// Run a compiled `BcProto` through the bytecode executor.
pub fn run_proto(st: &mut State, _chunk_name: &str, proto: BcProto) -> R<Vec<Value>> {
    let closure = bytecode::chunk_value(proto);
    call_value(st, &closure, Vec::new())
}

/// Compile a Lua 4.0 source and run the result through the bytecode executor.
pub fn compile_and_run(st: &mut State, chunk_name: &str, src: &[u8]) -> R<Vec<Value>> {
    let proto = compile::compile(chunk_name, src)?;
    run_proto(st, chunk_name, proto)
}

/// Parse a chunk without running it - the form the corpus parse gate uses.
pub fn check(chunk_name: &str, src: &[u8]) -> R<()> {
    parse(chunk_name, src).map(|_| ())
}

/// Parse and run a chunk of Lua 5.5 source (`docs/spec/LUA-55-PLAN.md`). [`run`] sends here
/// every source that starts with the `--!lua55` marker.
pub fn run55(st: &mut State, chunk_name: &str, src: &[u8]) -> R<Vec<Value>> {
    let chunk = parse55(chunk_name, src, Dialect::Lua55)?;
    interp55::run_chunk55(st, &chunk)
}

/// Parse and run a chunk of Lua 5.0 source (`lua.org/manual/5.0`): the dialect SpellForce 2
/// embeds. [`run`] sends here every source that starts with the `--!lua50` marker; a host
/// that knows its scripts are 5.0 calls this directly, as the 5.0 dialect has no marker of
/// its own in shipped files.
///
/// A precompiled 5.0 chunk (`\x1bLuaP…`) is loaded with [`undump50`] instead of parsed, so
/// the retail addons - which ship only bytecode - run through the same entry point.
pub fn run50(st: &mut State, chunk_name: &str, src: &[u8]) -> R<Vec<Value>> {
    let chunk = load50(st, chunk_name, src)?;
    interp55::call(st, &chunk, Vec::new())
}

/// Load a Lua 5.0 chunk - source or precompiled - as a callable value (the `loadstring` /
/// `loadfile` / `dofile` form).
pub fn load50(st: &mut State, chunk_name: &str, src: &[u8]) -> R<Value> {
    if src.starts_with(&bc50::SIGNATURE) {
        let proto = bc50::undump50(chunk_name, src)?;
        if proto.nups != 0 {
            return Err(LuaError::runtime(format!(
                "`{chunk_name}' is not a main chunk: it captures {} upvalues",
                proto.nups
            )));
        }
        let ov = stdlib50::overlay50(st);
        Ok(bcexec50::chunk_value(Rc::new(proto), ov))
    } else {
        let chunk = parse50(chunk_name, src)?;
        Ok(interp55::chunk_function(st, &chunk, Dialect::Lua50))
    }
}

/// Parse a Lua 5.0 chunk without running it - the form a corpus parse gate uses. A
/// precompiled chunk is refused here: the bytecode arm's gate is [`undump50`].
pub fn check50(chunk_name: &str, src: &[u8]) -> R<()> {
    parse50(chunk_name, src).map(|_| ())
}
