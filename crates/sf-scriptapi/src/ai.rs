// SPDX-License-Identifier: GPL-3.0-or-later
//! The platform's `Ai.lua` for the strategy AI (AI-01-04).
//!
//! The engine evaluates `script/p<platform>/Ai.lua` in a Lua state of its own: the standard
//! library, the version string, `script/tool_lua.lua` (which defines `tcopy`), and a `dofile`
//! (0x007886B0, 0x0076A530). It then reads the global tables `Clan_<id>`. A script error leaves
//! the tables made before it.

use std::path::Path;
use std::rc::Rc;

use sf_game::ai::{AiScript, AiTable, AiValue};
use sf_lua::{State, Value};

use crate::files::ScriptFiles;
use crate::runtime::native;

/// The deepest sub-table the reader follows (the shipped files nest two levels).
const MAX_DEPTH: usize = 6;

fn run(st: &mut State, files: &ScriptFiles, name: &str) -> Option<Vec<Value>> {
    let Some(bytes) = files.read(name) else {
        if std::env::var_os("SFSA_TRACE").is_some() {
            eprintln!("Ai.lua: {name}: missing");
        }
        return None;
    };
    let chunk = format!("file `{name}'");
    let out = if bytes.first() == Some(&0x1B) {
        sf_lua::run_bytecode(st, &chunk, &bytes)
    } else {
        sf_lua::run(st, &chunk, &bytes)
    };
    if let Err(e) = &out {
        if std::env::var_os("SFSA_TRACE").is_some() {
            eprintln!("Ai.lua: {name}: {}", e.message);
        }
    }
    out.ok()
}

fn key_text(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(crate::runtime::lua_text(s)),
        Value::Number(n) => Some(sf_lua::format_number(*n)),
        Value::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

fn convert(v: &Value, depth: usize) -> Option<AiValue> {
    match v {
        Value::Number(n) => Some(AiValue::Number(*n)),
        Value::Int(i) => Some(AiValue::Number(*i as f64)),
        Value::Str(s) => Some(AiValue::Text(crate::runtime::lua_text(s))),
        Value::Table(t) if depth < MAX_DEPTH => {
            let mut out = AiTable::new();
            for (k, v) in t.borrow().pairs() {
                if let (Some(k), Some(v)) = (key_text(&k), convert(&v, depth + 1)) {
                    out.insert(k, v);
                }
            }
            Some(AiValue::Table(out))
        }
        _ => None,
    }
}

/// Evaluate the platform's `Ai.lua` from the install's paks and read its clan tables.
/// Empty when the file is missing ("No Ai.lua file for this platform").
pub fn read_ai_script(install: &Path, platform: u32) -> AiScript {
    let Ok(files) = ScriptFiles::open(install) else {
        return AiScript::default();
    };
    read_with(Rc::new(files), platform)
}

/// [`read_ai_script`] with the mod set's script sources mounted over the install's paks (the
/// later mount wins): a mod's `script/AiFreeGame.lua` is the one the free game's raid constants
/// read (AI-04, `InitByScript` 0x00775D70), exactly as a mod's `script/p<id>/Ai.lua` is.
pub fn read_ai_script_mounted(
    install: &Path,
    mods: &dyn Fn(&mut sf_io::vfs::Vfs),
    platform: u32,
) -> AiScript {
    let Ok(files) = ScriptFiles::open_mounted(install, mods, None) else {
        return AiScript::default();
    };
    read_with(Rc::new(files), platform)
}

/// The engine's Lua state for an AI script file: the library, the version string, `globals`,
/// `tool_lua.lua` and the registered `dofile`.
fn ai_state(files: &Rc<ScriptFiles>) -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    st.set_global("_VERSION", Value::str("Lua_Ingame 4.01"));
    // The engine's state has the Lua 4 base library, `globals` included; `tool_lua.lua` runs
    // first and the engine registers `dofile` after it (0x007886B0).
    let table = st.globals();
    st.set_global(
        "globals",
        native("globals", move |_, _| {
            Ok(vec![Value::Table(Rc::clone(&table))])
        }),
    );
    run(&mut st, files, "script/tool_lua.lua");
    let f = Rc::clone(files);
    st.set_global(
        "dofile",
        native("dofile", move |st, args| {
            let name = args.first().and_then(key_text).unwrap_or_default();
            Ok(match run(st, &f, &name) {
                Some(v) if v.is_empty() => vec![Value::num(1.0)],
                Some(v) => v,
                None => vec![Value::Nil],
            })
        }),
    );
    st
}

pub(crate) fn read_with(files: Rc<ScriptFiles>, platform: u32) -> AiScript {
    let mut st = ai_state(&files);
    run(&mut st, &files, &format!("script/p{platform}/Ai.lua"));
    let mut script = AiScript::default();
    // The multiplayer goals' own table file (AI-01-36): the engine evaluates it in a state of its
    // own when a goal 7 / 8 is made (0x00775D70), and reads the globals `Agressive` / `Defensive`.
    // The platform's file never names it, so it is read here, once, with the platform's tables.
    let mut free = ai_state(&files);
    run(&mut free, &files, "script/AiFreeGame.lua");
    for (name, slot) in [
        ("Agressive", &mut script.free_agressive),
        ("Defensive", &mut script.free_defensive),
    ] {
        if let Some(AiValue::Table(t)) = convert(&free.get_global(name), 0) {
            *slot = Some(t);
        }
    }
    let global = |st: &State, name: &str| st.get_global(name).as_number().map_or(0, |n| n as i32);
    script.random = global(&st, "Random");
    script.random_seed = global(&st, "RandomSeed");
    for clan in 0..=sf_game::ai::MAX_AI_CLAN {
        let v = st.get_global(&format!("Clan_{clan}"));
        if let Some(AiValue::Table(t)) = convert(&v, 0) {
            script.clans.insert(clan, t);
        }
    }
    script
}
