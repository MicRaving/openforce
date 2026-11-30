// SPDX-License-Identifier: GPL-3.0-or-later
//! `lua.migrate` (LUA-55): rewrite Lua 4.0 sources - custom maps, campaigns, SFSF-style mods -
//! as Lua 5.5 source with the `--!lua55` marker (`sf-luamigrate`).

use crate::commands::Context;
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::path::{Path, PathBuf};

fn schema(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::new(ErrorKind::Io).context(format!("{}: {e}", path.display()))
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> R<()> {
    for e in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let p = e.map_err(|e| io(dir, e))?.path();
        if p.is_dir() {
            collect(&p, out)?;
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
            out.push(p);
        }
    }
    out.sort();
    Ok(())
}

/// `lua.migrate`: `input` is a `.lua` file or a folder (every `.lua` below it), `output` the
/// file or folder to write (never the input itself).
pub fn cmd_lua_migrate(_ctx: &Context, params: &Value) -> R<Value> {
    let get = |k: &str| params.get(k).and_then(Value::as_str).map(PathBuf::from);
    let input = get("input").ok_or_else(|| schema("lua.migrate needs params.input"))?;
    let output = get("output").ok_or_else(|| schema("lua.migrate needs params.output"))?;
    if input == output {
        return Err(schema("lua.migrate: output must differ from input"));
    }
    let opts = sf_luamigrate::Options {
        freeze_globals: params
            .get("freeze_globals")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    let (files, base) = if input.is_dir() {
        let mut v = Vec::new();
        collect(&input, &mut v)?;
        (v, Some(input.clone()))
    } else {
        (vec![input.clone()], None)
    };
    let mut total = sf_luamigrate::Report::default();
    let mut failed = Vec::new();
    let mut done = 0usize;
    for f in &files {
        let target = match &base {
            Some(b) => output.join(f.strip_prefix(b).unwrap_or(f)),
            None => output.clone(),
        };
        let bytes = std::fs::read(f).map_err(|e| io(f, e))?;
        match sf_luamigrate::migrate_with(&f.display().to_string(), &bytes, opts) {
            Ok(m) => {
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
                }
                std::fs::write(&target, m.text.as_bytes()).map_err(|e| io(&target, e))?;
                total.add(&m.report);
                done += 1;
            }
            Err(e) => failed.push(json!({"file": f.display().to_string(), "error": e.message})),
        }
    }
    Ok(json!({
        "files": files.len(),
        "migrated": done,
        "failed": failed,
        "report": {
            "functions": total.functions,
            "upvalues_plain": total.upvalues_plain,
            "upvalues_wrapped_assigned": total.upvalues_wrapped_assigned,
            "upvalues_wrapped_global": total.upvalues_wrapped_global,
            "upvalues_wrapped_shadow": total.upvalues_wrapped_shadow,
            "legacy_for": total.legacy_for,
            "arg_locals": total.arg_locals,
            "loop_var_copies": total.loop_var_copies,
            "renamed_keywords": total.renamed_keywords,
        },
    }))
}
