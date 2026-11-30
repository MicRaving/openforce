// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-16 on the `sfkit` front: `mods.list`, `mods.mount`, `mods.inspect`.
//!
//! Three registry commands over `sf-mod` (layer 4), reachable from the CLI, the JSON control
//! channel and the MCP server through the one command table (`docs/ARCHITECTURE.md` section 5,
//! `docs/AGENT_SURFACE.md` §3). Every write goes under the run directory via
//! [`crate::session::RunDir`]; the installation is read-only.

use crate::commands::{default_path, env_path};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_mod::{
    apply, discover, discover_candidates, overlay_database, plan_mounts, run_scripts, MountOrder,
    PlanOptions, DEFAULT_BASE_SCRIPT,
};
use std::path::PathBuf;

/// The install root a mod walk uses when the caller names none.
fn install_root(params: &Value) -> PathBuf {
    default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    )
}

/// An explicit caller mod list (`mod_paths`), when present.
fn mod_paths(params: &Value) -> Vec<PathBuf> {
    params
        .get("mod_paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn order_of(params: &Value) -> R<MountOrder> {
    match params.get("order").and_then(Value::as_str) {
        None => Ok(MountOrder::Recorded),
        Some(name) => MountOrder::parse(name).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "unknown mount order '{name}'; the orders are 'recorded' (the default) and 'inverted'"
            ))
        }),
    }
}

fn bool_param(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn string_array(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Write the report under the run directory and return the path written.
///
/// A report is written **only when the caller names an `out` path**: these are observation
/// commands, and a default that litters the working directory is the failure mode this project
/// already fixed once in the perf harness (the retired roadmap, Wave J). The installation is never
/// written to.
fn write_report(
    ctx: &crate::commands::Context,
    params: &Value,
    out: &str,
    report: &Value,
) -> R<String> {
    let text = serde_json::to_string_pretty(report).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise the mods report")
            .context(e.to_string())
    })?;
    let run = crate::commands::run_dir_for(ctx, params, "mods")?;
    let path = run.write(out, text.as_bytes())?;
    Ok(path.to_string_lossy().into_owned())
}

/// The `out` parameter, when the caller named one.
fn out_param(params: &Value) -> Option<&str> {
    params.get("out").and_then(Value::as_str)
}

/// Attach a written report's path to the reply.
fn attach(report: &mut Value, path: &str) {
    if let Some(object) = report.as_object_mut() {
        object.insert("report".to_string(), json!(path));
    }
}

/// The `(bytes, files, hash)` row for one mount entry, bounded and never fatal.
fn source_row(path: &std::path::Path, hash: bool) -> Value {
    let mut size = None;
    let mut files = None;
    let mut digest = None;
    if hash {
        // The hash walks the whole source, so it also yields the size and the file count.
        if let Ok((bytes, file_count, hash)) = sf_mod::source_hash(path) {
            size = Some(bytes);
            files = file_count;
            digest = Some(hash);
        }
    } else if path.is_dir() {
        // The size and the file count alone: a stat per file, never a read. `hash_dir` reads
        // every byte, which made a parameterless `mods.list` read the whole install (27 s).
        if let Ok((bytes, count)) = sf_mod::measure_dir(path) {
            size = Some(bytes);
            files = Some(count);
        }
    } else if let Ok(meta) = std::fs::metadata(path) {
        size = Some(meta.len());
    }
    json!({ "size": size, "files": files, "hash": digest })
}

/// `mods.list`: discover the mods an installation declares and build the mount list in the
/// recorded order, with each source's size (and, on request, its hash).
///
/// The base tree is the install root itself, and its size is a stat of every file under it - 23
/// thousand files, 9 GiB here, 12 s. A parameterless call is a reach, not a job (`crate::probe`),
/// so the size of a source that large is reported as `null` with a note, and `measure_base: true`
/// asks for it.
pub fn cmd_mods_list(ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let root = install_root(params);
    let require = bool_param(params, "require", false);
    let hash_base = bool_param(params, "hash_base", false);
    // A parameterless probe is a reach, not a job (`crate::probe`): an install root that is not
    // there is a stated skip, whether or not the caller asked for `require`. The previous shape
    // walked the tree root's `game_data/gamefiles_shard` instead, which on a machine with the
    // corpus is a multi-gigabyte walk in a parameterless call.
    if !root.is_dir() {
        if require {
            return Err(Error::new(ErrorKind::Io).context(format!(
                "mods.list --require: the install root {} is not present",
                root.display()
            )));
        }
        return Ok(json!({
            "status": "skipped",
            "reason": format!("{} is not present", root.display()),
        }));
    }

    let candidates = mod_paths(params);
    let discovery = if candidates.is_empty() {
        discover(&root)?
    } else {
        discover_candidates(&root, &candidates)?
    };
    let plan = plan_mounts(
        &root,
        &discovery,
        PlanOptions {
            order: order_of(params)?,
            base_tree: bool_param(params, "base_tree", true),
            loose_trees: bool_param(params, "loose_trees", true),
            hash_base,
        },
    );

    // The base tree is the install root: its size is a stat of every file under it. Without
    // `measure_base` (or `hash_base`, which reads them all anyway) it is reported as `null`.
    let measure_base = bool_param(params, "measure_base", false) || hash_base;
    let entries: Vec<Value> = plan
        .entries
        .iter()
        .map(|e| {
            let base_tree = e.kind == sf_mod::MountKind::BaseTree;
            if base_tree && !measure_base {
                return json!({
                    "order": e.order,
                    "kind": e.kind.as_str(),
                    "attested": e.attested,
                    "label": e.label,
                    "path": e.path.to_string_lossy(),
                    "size": Value::Null,
                    "files": Value::Null,
                    "hash": Value::Null,
                });
            }
            let row = source_row(&e.path, hash_base || e.kind != sf_mod::MountKind::BasePak);
            json!({
                "order": e.order,
                "kind": e.kind.as_str(),
                "attested": e.attested,
                "label": e.label,
                "path": e.path.to_string_lossy(),
                "size": row.get("size"),
                "files": row.get("files"),
                "hash": row.get("hash"),
            })
        })
        .collect();
    let mods: Vec<Value> = discovery
        .mods()
        .iter()
        .map(|m| {
            json!({
                "ordinal": m.ordinal,
                "declared_id": m.declared_id,
                "name": m.name,
                "location": m.location,
                "directory": m.directory.to_string_lossy(),
                "present": m.present,
                "assets_pak": m.assets_pak.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "database": m.database.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "loose_root": m.loose_root.as_ref().map(|p| p.to_string_lossy().into_owned()),
            })
        })
        .collect();

    let mut report = json!({
        "read_semantics": "one walk of <install>/mod/config.des and one stat/hash per planned mount source; \
    the base tree's own size is a stat of every file under the install, so it is null unless measure_base \
    or hash_base is set; a hash is FNV-1a 64 (the sf-core recurrence) over the file's bytes, or over a \
    directory's sorted `relative-path NUL size`-then-bytes manifest",
        "status": "ok",
        "install": root.to_string_lossy(),
        "mount_order": plan.order.as_str(),
        "mount_order_evidence": "imported [RW]: SpellForce.exe 0x00577B20 (read by the sfreslo rewrite); \
    not re-measured against the golden binary by this project",
        "mount_order_is_default": plan.order == sf_mod::MOUNT_ORDER_RECORDED,
        "mod_list_source": discovery.source.as_str(),
        "config_path": discovery.config_path.to_string_lossy(),
        "config_present": discovery.config_present,
        "declared_available": discovery.declared_available,
        "declared_installed": discovery.declared_installed,
        "unresolved_installed": discovery.unresolved,
        "mod_count": plan.mod_count,
        "base_pak_count": plan.base_pak_count,
        "entry_count": plan.entries.len(),
        "entries": entries,
        "mods": mods,
        "notes": discovery.notes,
    });
    let out = out_param(params);
    if let Some(out) = out {
        let path = write_report(ctx, params, out, &report)?;
        attach(&mut report, &path);
    }
    Ok(report)
}

/// `mods.mount`: build the mount list through `sf-io`'s VFS and report what each mount
/// contributed, what a later mount shadows, and — when asked — read one key back.
pub fn cmd_mods_mount(ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let root = install_root(params);
    let require = bool_param(params, "require", false);
    if !root.is_dir() {
        if require {
            return Err(Error::new(ErrorKind::Io).context(format!(
                "mods.mount --require: the install root {} is not present",
                root.display()
            )));
        }
        return Ok(json!({
            "status": "skipped",
            "reason": format!("{} is not present", root.display()),
        }));
    }

    let candidates = mod_paths(params);
    let discovery = if candidates.is_empty() {
        discover(&root)?
    } else {
        discover_candidates(&root, &candidates)?
    };
    let plan = plan_mounts(
        &root,
        &discovery,
        PlanOptions {
            order: order_of(params)?,
            base_tree: bool_param(params, "base_tree", true),
            loose_trees: bool_param(params, "loose_trees", true),
            hash_base: false,
        },
    );

    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &plan)?;

    let entries: Vec<Value> = report
        .entries
        .iter()
        .map(|e| {
            json!({
                "order": e.order,
                "kind": e.kind.as_str(),
                "attested": e.attested,
                "label": e.label,
                "path": e.path.to_string_lossy(),
                "mount_id": e.mount_id,
                "keys": e.keys,
                "error": e.error,
            })
        })
        .collect();
    let shadowed: Vec<Value> = report
        .shadowed_sample
        .iter()
        .map(|s| json!({ "key": s.key, "contributor": s.contributor, "winner": s.winner }))
        .collect();

    let mut probe_row = Value::Null;
    if let Some(key) = params.get("probe").and_then(Value::as_str) {
        let winner = report.winner_of(&vfs, key);
        let (read, bytes, error) = match vfs.read_virtual(key) {
            Ok(b) => (true, Some(b.len()), None),
            Err(e) => (false, None, Some(e.to_string())),
        };
        probe_row = json!({
            "key": key,
            "served_by": winner,
            "read": read,
            "bytes": bytes,
            "error": error,
        });
    }

    let mut report_json = json!({
        "read_semantics": "sf-io::vfs mounts the plan in order (later mount wins); keys counted per mount \
    include keys a later mount shadows; shadowed_total counts contributed keys whose final serving mount is another",
        "status": if report.failures.is_empty() { "ok" } else { "FAIL" },
        "install": root.to_string_lossy(),
        "mount_order": report.order.as_str(),
        "entry_count": report.entries.len(),
        "total_keys": report.total_keys,
        "shadowed_total": report.shadowed_total,
        "entries": entries,
        "shadowed_sample": shadowed,
        "probe": probe_row,
        "failure_count": report.failures.len(),
        "failures": report.failures,
    });
    let out = out_param(params);
    if let Some(out) = out {
        let path = write_report(ctx, params, out, &report_json)?;
        attach(&mut report_json, &path);
    }
    Ok(report_json)
}

/// `mods.inspect`: measure what a mod contributes to the merged database and to the merged
/// script state.
pub fn cmd_mods_inspect(ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let root = install_root(params);
    let require = bool_param(params, "require", false);
    let candidates = mod_paths(params);

    // A parameterless probe is a reach, not a job (`crate::probe`): an install root that is not
    // there is a stated skip, whether or not the caller asked for `require` (`mods.list` and
    // `mods.mount` say the same). The base database is looked for under that root only.
    if !root.is_dir() {
        if require {
            return Err(Error::new(ErrorKind::Io).context(format!(
                "mods.inspect --require: the install root {} is not present",
                root.display()
            )));
        }
        return Ok(json!({
            "status": "skipped",
            "reason": format!("{} is not present", root.display()),
        }));
    }

    // The base database: an explicit path, else the shard copy, else the install's own.
    let base_path = params
        .get("base")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| {
            let shard = root.join("shard0").join("data").join("GameData.cff");
            if shard.is_file() {
                Some(shard)
            } else {
                let direct = root.join("data").join("GameData.cff");
                direct.is_file().then_some(direct)
            }
        });
    if base_path.is_none() || !base_path.as_deref().map(|p| p.is_file()).unwrap_or(false) {
        if require {
            return Err(Error::new(ErrorKind::Io)
                .context("mods.inspect --require: no base GameData.cff was found; pass --base"));
        }
        return Ok(json!({
            "status": "skipped",
            "reason": format!("no base GameData.cff under {}", root.display()),
        }));
    }
    let base_path = match base_path {
        Some(p) => p,
        None => return Ok(json!({ "status": "skipped", "reason": "no base database" })),
    };

    // The mod databases: an explicit `database` path, else each discovered mod's data.cff.
    let mut notes: Vec<String> = Vec::new();
    let mut sources: Vec<PathBuf> = Vec::new();
    if let Some(path) = params.get("database").and_then(Value::as_str) {
        sources.push(PathBuf::from(path));
    } else {
        let discovery = if candidates.is_empty() {
            discover(&root)?
        } else {
            discover_candidates(&root, &candidates)?
        };
        notes.extend(discovery.notes.clone());
        for source in discovery.mods() {
            match &source.database {
                Some(path) => sources.push(path.clone()),
                None => notes.push(format!(
                    "mod '{}' has no data.cff; pass --database to name its database",
                    source.name
                )),
            }
        }
    }

    let mut overlay = Value::Null;
    if !sources.is_empty() {
        let base = sf_data::Database::load(&base_path)?;
        let mut mods = Vec::with_capacity(sources.len());
        for path in &sources {
            match sf_data::Database::load(path) {
                Ok(database) => {
                    let (bytes, hash) = sf_mod::hash_file(path)?;
                    mods.push(sf_mod::ModDatabase {
                        label: path.to_string_lossy().into_owned(),
                        database,
                        bytes,
                        hash,
                    });
                }
                Err(e) => notes.push(format!("{}: {e}", path.display())),
            }
        }
        if mods.is_empty() {
            notes.push("no mod database loaded".to_string());
        } else {
            let report = overlay_database(&base, &base_path.to_string_lossy(), &mods);
            overlay = json!({
                "rule": report.rule,
                "base": {
                    "path": report.base_label,
                    "chunks": report.base_chunks,
                    "records": report.base_records,
                },
                "mods": report.mods.iter().map(|m| json!({
                    "label": m.label,
                    "chunks": m.chunks,
                    "tables": m.tables,
                    "records": m.records,
                    "undecoded": m.undecoded,
                    "bytes": m.bytes,
                    "hash": m.hash,
                    "ignored_chunks": m.ignored_chunks,
                    "ignored_records": m.ignored_records,
                })).collect::<Vec<Value>>(),
                "merged": {
                    "chunks": report.merged_chunks,
                    "records": report.merged_records,
                    "hash": report.merged_hash,
                },
                "deltas": {
                    "replaced_records": report.replaced_records,
                    "appended_records": report.appended_records,
                    "appended_chunks": report.appended_chunks,
                    "list_valued_chunks": report.list_valued_chunks,
                },
                // A mod chunk the engine's loader does not open is IGNORED and reported, not
                // composed: the chunk set is measured from `Eng_DbLocal_LoadModDatabase`
                // (`crates/sf-mod/src/loader.rs`), so a mod cannot inject a table the game would
                // never read.
                "ignored": report.ignored.iter().map(|i| json!({
                    "id": i.id,
                    "version": i.version,
                    "flags": i.flags,
                    "records": i.records,
                    "reason": i.reason.as_str(),
                })).collect::<Vec<Value>>(),
                "touched": report.touched.iter().map(|d| json!({
                    "id": d.id,
                    "name": d.name,
                    "record_size": d.record_size,
                    "identity": d.identity,
                    "base_records": d.base_records,
                    "mod_records": d.mod_records,
                    "replaced": d.replaced,
                    "appended": d.appended,
                    "appended_chunk": d.appended_chunk,
                    "base_keys_unique": d.base_keys_unique,
                    "version_disagreement": d.version_disagreement,
                })).collect::<Vec<Value>>(),
            });
        }
    } else {
        notes.push(
            "no mod database was named or discovered; the script half still runs".to_string(),
        );
    }

    // The script half: mount the plan (a plan is needed to tell base from mod) and run the
    // requested base keys plus each mod mount's own scripts.
    let mut scripts = Value::Null;
    if root.is_dir() {
        let discovery = if candidates.is_empty() {
            discover(&root)?
        } else {
            discover_candidates(&root, &candidates)?
        };
        let plan = plan_mounts(
            &root,
            &discovery,
            PlanOptions {
                order: order_of(params)?,
                base_tree: bool_param(params, "base_tree", true),
                loose_trees: bool_param(params, "loose_trees", true),
                hash_base: false,
            },
        );
        let mut vfs = sf_io::vfs::Vfs::new();
        let mount_report = apply(&mut vfs, &plan)?;
        let mut base_keys = string_array(params, "scripts");
        if base_keys.is_empty() {
            base_keys.push(DEFAULT_BASE_SCRIPT.to_string());
        }
        let reads = string_array(params, "reads");
        let mut state = sf_mod::new_script_state();
        let report = run_scripts(
            &vfs,
            &mount_report,
            &base_keys,
            bool_param(params, "mod_scripts", true),
            &reads,
            &mut state,
        )?;
        let globals: Vec<Value> = report
            .globals
            .iter()
            .take(500)
            .map(|g| {
                json!({ "name": g.name, "type": g.type_name, "value": g.value, "from_mod": g.from_mod })
            })
            .collect();
        scripts = json!({
            "read_semantics": "the base keys the caller named plus each mod mount's own script/*.lua, \
        resolved through the VFS (the later mount wins) and run through sf-lua; `new_globals` is the set of \
        global names the run created or replaced, and `mod_globals` unions those from mod-served runs",
            "mount_order": report.mount_order,
            "base_keys": base_keys,
            "runs": report.runs.iter().map(|r| json!({
                "order": r.order,
                "key": r.key,
                "served_by": r.served_by,
                "is_mod": r.is_mod,
                "bytes": r.bytes,
                "compiled": r.compiled,
                "status": r.status,
                "error": r.error,
                "new_globals": r.new_globals,
            })).collect::<Vec<Value>>(),
            "mod_globals": report.mod_globals,
            "globals_count": report.globals.len(),
            "globals": globals,
            "readbacks": report.readbacks.iter().map(|g| json!({
                "name": g.name, "type": g.type_name, "value": g.value,
            })).collect::<Vec<Value>>(),
            "shadowed_base_keys": report.shadowed_base_keys,
        });
    }

    let mut report_json = json!({
        "status": "ok",
        "install": root.to_string_lossy(),
        "base": base_path.to_string_lossy(),
        "mod_database_count": sources.len(),
        "overlay": overlay,
        "scripts": scripts,
        "notes": notes,
    });
    let out = out_param(params);
    if let Some(out) = out {
        let path = write_report(ctx, params, out, &report_json)?;
        attach(&mut report_json, &path);
    }
    Ok(report_json)
}
