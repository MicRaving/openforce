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

/// `lua.decompile`: `input` is a compiled 4.0 chunk (a `.lua`/`.luac` file) or a folder
/// (every file below it that starts with the Lua signature), `output` the file or folder to
/// write (never the input itself). Writes Lua 5.5 source with the `--!lua55` marker.
pub fn cmd_lua_decompile(_ctx: &Context, params: &Value) -> R<Value> {
    let get = |k: &str| params.get(k).and_then(Value::as_str).map(PathBuf::from);
    let input = get("input").ok_or_else(|| schema("lua.decompile needs params.input"))?;
    let output = get("output").ok_or_else(|| schema("lua.decompile needs params.output"))?;
    if input == output {
        return Err(schema("lua.decompile: output must differ from input"));
    }
    let directory_input = input.is_dir();
    let (files, base) = if directory_input {
        let mut v = Vec::new();
        collect(&input, &mut v)?;
        (v, Some(input.clone()))
    } else {
        (vec![input.clone()], None)
    };
    let mut done = 0usize;
    let mut functions = 0usize;
    let mut instructions = 0usize;
    let mut skipped_count = 0usize;
    let mut skipped_names = Vec::new();
    let mut failed = Vec::new();
    let mut issues = Vec::new();
    for f in &files {
        let name = f.display().to_string();
        let bytes = std::fs::read(f).map_err(|e| io(f, e))?;
        // Only compiled chunks are decompiled. A folder skips other .lua files and reports
        // how many (with up to 20 names); a single non-chunk input is an error.
        if bytes.get(..4) != Some(&sf_lua::bytecode::SIGNATURE[..]) {
            if !directory_input {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "lua.decompile: {name}: not a compiled Lua 4.0 chunk"
                )));
            }
            skipped_count += 1;
            if skipped_names.len() < 20 {
                skipped_names.push(name);
            }
            continue;
        }
        match sf_luamigrate::decomp::decompile(&name, &bytes) {
            Ok(d) => {
                let target = match &base {
                    Some(b) => output.join(f.strip_prefix(b).unwrap_or(f)),
                    None => output.clone(),
                };
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
                }
                std::fs::write(&target, d.text.as_bytes()).map_err(|e| io(&target, e))?;
                done += 1;
                functions += d.functions;
                instructions += d.instructions;
                for i in d.issues {
                    issues.push(json!({"file": name, "issue": i}));
                }
            }
            Err(e) => failed.push(json!({"file": name, "error": e.message})),
        }
    }
    Ok(json!({
        "files": files.len(),
        "decompiled": done,
        "skipped": { "count": skipped_count, "names": skipped_names },
        "failed": failed,
        "functions": functions,
        "instructions": instructions,
        "issues": issues,
    }))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::fs;

    fn dump_str(s: &Option<Vec<u8>>, out: &mut Vec<u8>) {
        match s {
            Some(b) => {
                out.extend_from_slice(&((b.len() + 1) as u32).to_le_bytes());
                out.extend_from_slice(b);
                out.push(0);
            }
            None => out.extend_from_slice(&0u32.to_le_bytes()),
        }
    }

    fn dump_proto(p: &sf_lua::BcProto, out: &mut Vec<u8>) {
        dump_str(&p.source, out);
        out.extend_from_slice(&p.line_defined.to_le_bytes());
        out.extend_from_slice(&p.num_params.to_le_bytes());
        out.push(u8::from(p.is_vararg));
        out.extend_from_slice(&p.max_stack.to_le_bytes());
        out.extend_from_slice(&(p.loc_vars.len() as u32).to_le_bytes());
        for lv in &p.loc_vars {
            dump_str(&lv.name, out);
            out.extend_from_slice(&lv.start_pc.to_le_bytes());
            out.extend_from_slice(&lv.end_pc.to_le_bytes());
        }
        out.extend_from_slice(&(p.line_info.len() as u32).to_le_bytes());
        for l in &p.line_info {
            out.extend_from_slice(&l.to_le_bytes());
        }
        out.extend_from_slice(&(p.kstr.len() as u32).to_le_bytes());
        for k in &p.kstr {
            dump_str(k, out);
        }
        out.extend_from_slice(&(p.knum.len() as u32).to_le_bytes());
        for n in &p.knum {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&(p.kproto.len() as u32).to_le_bytes());
        for k in &p.kproto {
            dump_proto(k, out);
        }
        out.extend_from_slice(&(p.code.len() as u32).to_le_bytes());
        for w in &p.code {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }

    fn compiled_chunk() -> Vec<u8> {
        let proto = sf_lua::compile("t", b"return 1").unwrap();
        let mut bytes = vec![0x1b, b'L', b'u', b'a', 0x40, 1, 4, 4, 4, 32, 6, 9, 8];
        bytes.extend_from_slice(&314_159_265.358_979_3_f64.to_le_bytes());
        dump_proto(&proto, &mut bytes);
        bytes
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfkit-lua-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lua_decompile_reports_skipped_folder_entries() {
        let root = temp_root("skipped");
        let input = root.join("in");
        fs::create_dir_all(&input).unwrap();
        fs::write(input.join("chunk.lua"), compiled_chunk()).unwrap();
        for i in 0..22 {
            fs::write(input.join(format!("plain_{i:02}.lua")), b"return 1\n").unwrap();
        }
        let output = root.join("out");
        let ctx = crate::commands::Context::new(&root);
        let v = cmd_lua_decompile(&ctx, &json!({"input": input, "output": output})).unwrap();
        assert_eq!(v.get("files").and_then(Value::as_u64), Some(23));
        assert_eq!(v.get("decompiled").and_then(Value::as_u64), Some(1));
        let skipped = v.get("skipped").unwrap();
        assert_eq!(skipped.get("count").and_then(Value::as_u64), Some(22));
        let names = skipped.get("names").and_then(Value::as_array).unwrap();
        assert_eq!(names.len(), 20);
        let written = fs::read_to_string(output.join("chunk.lua")).unwrap();
        assert!(written.starts_with("--!lua55"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lua_decompile_single_non_chunk_is_error() {
        let root = temp_root("single");
        let input = root.join("plain.lua");
        fs::write(&input, b"return 1\n").unwrap();
        let output = root.join("out.lua");
        let ctx = crate::commands::Context::new(&root);
        let err = cmd_lua_decompile(&ctx, &json!({"input": input, "output": output})).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("not a compiled Lua 4.0 chunk"), "{msg}");
        assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
        assert!(!output.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
