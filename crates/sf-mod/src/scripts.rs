// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.3 — mod script loading.
//!
//! # The order, and what a "mod script" is here
//!
//! Scripts are resolved through the VFS like every other file, and the mount rule is the one
//! `sf-io` implements and this crate's T16.1 plan establishes: **the later mount wins**
//! (`docs/FORMATS.md` §3.4/§7; the boot order is base PAKs, the loose tree, then each mod in
//! `[InstalledMods]` order). A mod therefore ships a script by shipping a file at the same
//! virtual key — `script\conuserinit.lua` — and it shadows the base copy. That is the attested
//! mechanism (there is no separate "mod script" loader in the boot path; scripts are files like
//! any other), so this crate does not invent one.
//!
//! The load order is then:
//!
//! 1. the **base script keys** the caller names (default `script/conuserinit.lua`, the engine's
//!    console-user-init entry the knowledge base documents at
//!    `knowledge/CURRENT/14_SAVEGAME_ACCEPTANCE_AND_LUA.md` §2.7), each resolved through the
//!    VFS — so the copy that runs may be a mod's;
//! 2. then every **additional** script the mod mounts contribute under `script/`, in mount
//!    order and then key order, skipping keys already run.
//!
//! # The observable effect
//!
//! The engine's script API is `sf-script`'s stub surface, so this module claims **no game
//! behaviour**. What it observes is what the script itself does to the merged Lua state: the
//! **globals it defines**. `gamefiles_shard/mod`'s own modding example
//! (`mods/workshop/assets/script/conuserinit.lua`) defines `ConStartMenuUserInit` and
//! `OnMainScreenDataUpdate` at its top level and does nothing else at load, so those two names
//! are the mod's measurable contribution — reported per run as `new_globals` and in the merged
//! state as `mod_globals`, with a named readback for any global the caller asks for.

use crate::discover::{MountKind, MountReport};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use sf_lua::State;
use std::collections::{BTreeMap, HashSet};

/// The Lua 4.0 dump signature (`1b 4c 75 61 40`): a PAK script is compiled bytecode.
pub const LUA_DUMP_SIGNATURE: [u8; 5] = [0x1b, 0x4c, 0x75, 0x61, 0x40];
/// The largest script this loader will read (the shipped mod hook is 1.8 MB of escaped bytes).
pub const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
/// The instruction budget of one mod script file (a tool run has no handler budget; the
/// value matches sf-scriptapi's `events::MOD_LOAD_STEP_BUDGET`).
pub const MOD_LOAD_STEP_BUDGET: u64 = 100_000_000;
/// The default base script key: the engine's console-user-init entry.
pub const DEFAULT_BASE_SCRIPT: &str = "script/conuserinit.lua";
/// The virtual prefix scripts live under.
pub const SCRIPT_PREFIX: &str = "script/";

/// Whether a script image is the SFSF Steam-workshop bootstrap: its `ConStartMenuUserInit`
/// writes the framework's `sfsf.asi` DLL from an embedded string with Lua 4 `openfile`
/// (`docs/MODS.md` 4). OpenForce loads no native code and the mod sandbox has no `openfile`, so
/// running it can only error; the loader skips it and says so in the run's `status`.
pub fn is_sfsf_asi_bootstrap(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.contains("openfile(\"sfsf.asi\"")
}

/// A global's value, as the merged state holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalValue {
    pub name: String,
    /// `type(v)` as the runtime spells it.
    pub type_name: String,
    /// For a number or a string, the value; empty for a table/function/userdata.
    pub value: String,
    /// Whether a mod-served script contributed it.
    pub from_mod: bool,
}

/// One script's load outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptRun {
    pub order: usize,
    /// The virtual key that was run.
    pub key: String,
    /// The mount label that served it (`base tree`, `<mod> assets.pak`, …).
    pub served_by: String,
    /// Whether the serving mount is a mod mount.
    pub is_mod: bool,
    pub bytes: usize,
    /// Whether the payload was compiled Lua 4.0 bytecode.
    pub compiled: bool,
    /// `ran`, `error` or `missing`.
    pub status: &'static str,
    pub error: Option<String>,
    /// Globals this run created or replaced.
    pub new_globals: Vec<String>,
}

/// The merged script-state report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptReport {
    /// `recorded` or `inverted` — the mount order the resolution used.
    pub mount_order: String,
    pub runs: Vec<ScriptRun>,
    /// Every global present in the merged state, sorted by name.
    pub globals: Vec<GlobalValue>,
    /// The globals mod-served scripts contributed.
    pub mod_globals: Vec<String>,
    /// The readback for each name the caller asked for.
    pub readbacks: Vec<GlobalValue>,
    /// Base script keys a mod mount now serves (the shadow, made explicit).
    pub shadowed_base_keys: Vec<(String, String)>,
}

/// A fresh Lua state with the shipped-scripts standard library installed — the host a mod
/// script is loaded into.
pub fn new_script_state() -> State {
    let mut state = State::new();
    sf_lua::install(&mut state);
    state
}

/// Load the base and mod scripts through the VFS, in the recorded order.
pub fn run_scripts(
    vfs: &Vfs,
    mounts: &MountReport,
    base_keys: &[String],
    include_mod_scripts: bool,
    reads: &[String],
    state: &mut State,
) -> R<ScriptReport> {
    let label_of = |id: u32| -> Option<(String, bool)> {
        mounts.entries.iter().find_map(|e| {
            (e.mount_id == Some(id)).then(|| {
                let is_mod = matches!(
                    e.kind,
                    MountKind::ModAssetsPak | MountKind::ModLooseTree | MountKind::ModPackage
                );
                (e.label.clone(), is_mod)
            })
        })
    };

    // The ordered work list: the caller's base keys, then each mod mount's own scripts.
    let mut keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for key in base_keys {
        let normalised = sf_io::vfs::normalise(key);
        if normalised.is_empty() || !seen.insert(normalised.clone()) {
            continue;
        }
        keys.push(normalised);
    }
    if include_mod_scripts {
        for entry in &mounts.entries {
            let is_mod = matches!(
                entry.kind,
                MountKind::ModAssetsPak | MountKind::ModLooseTree | MountKind::ModPackage
            );
            let Some(id) = entry.mount_id else { continue };
            if !is_mod {
                continue;
            }
            let Some(mount) = vfs.mounts().iter().find(|m| m.id == id) else {
                continue;
            };
            let mut own: Vec<String> = mount
                .keys
                .iter()
                .filter(|k| k.starts_with(SCRIPT_PREFIX) && k.ends_with(".lua"))
                .cloned()
                .collect();
            own.sort();
            for key in own {
                if seen.insert(key.clone()) {
                    keys.push(key);
                }
            }
        }
    }

    let mut runs: Vec<ScriptRun> = Vec::with_capacity(keys.len());
    let mut mod_globals: Vec<String> = Vec::new();
    for (order, key) in keys.iter().enumerate() {
        let served = vfs.serving_mount(key).and_then(|m| label_of(m.id));
        let (served_by, is_mod) = served.unwrap_or_else(|| ("(unserved)".to_string(), false));
        let bytes = match vfs.read_virtual(key) {
            Ok(b) => b,
            Err(e) => {
                runs.push(ScriptRun {
                    order,
                    key: key.clone(),
                    served_by,
                    is_mod,
                    bytes: 0,
                    compiled: false,
                    status: "missing",
                    error: Some(e.to_string()),
                    new_globals: Vec::new(),
                });
                continue;
            }
        };
        if bytes.len() > MAX_SCRIPT_BYTES {
            runs.push(ScriptRun {
                order,
                key: key.clone(),
                served_by,
                is_mod,
                bytes: bytes.len(),
                compiled: false,
                status: "error",
                error: Some(format!(
                    "{}: {} bytes exceeds the {MAX_SCRIPT_BYTES}-byte script bound",
                    key,
                    bytes.len()
                )),
                new_globals: Vec::new(),
            });
            continue;
        }
        let compiled = bytes
            .get(..LUA_DUMP_SIGNATURE.len())
            .map(|head| head == LUA_DUMP_SIGNATURE)
            .unwrap_or(false);
        // The SFSF Steam bootstrap only exists to write the framework's native DLL; OpenForce
        // loads no native code (docs/MODS.md 4), so the script is skipped, not run.
        if !compiled && is_sfsf_asi_bootstrap(&bytes) {
            runs.push(ScriptRun {
                order,
                key: key.clone(),
                served_by,
                is_mod,
                bytes: bytes.len(),
                compiled,
                status: "skipped_sfsf_asi",
                error: None,
                new_globals: Vec::new(),
            });
            continue;
        }
        let before = global_names(state);
        let chunk_name = format!("file `{key}'");
        // Mod code is not trusted to return: a finite, generous budget per file (the tool
        // has no handler budget of its own).
        state.set_step_budget(Some(MOD_LOAD_STEP_BUDGET));
        let outcome = if compiled {
            sf_lua::run_bytecode(state, &chunk_name, &bytes).map(|_| ())
        } else {
            sf_lua::run(state, &chunk_name, &bytes).map(|_| ())
        };
        state.set_step_budget(None);
        let after = global_names(state);
        let mut new_globals: Vec<String> = after.difference(&before).cloned().collect();
        new_globals.sort();
        if is_mod {
            for g in &new_globals {
                if !mod_globals.contains(g) {
                    mod_globals.push(g.clone());
                }
            }
        }
        match outcome {
            Ok(()) => runs.push(ScriptRun {
                order,
                key: key.clone(),
                served_by,
                is_mod,
                bytes: bytes.len(),
                compiled,
                status: "ran",
                error: None,
                new_globals,
            }),
            Err(e) => runs.push(ScriptRun {
                order,
                key: key.clone(),
                served_by,
                is_mod,
                bytes: bytes.len(),
                compiled,
                status: "error",
                error: Some(e.to_string()),
                new_globals,
            }),
        }
    }
    mod_globals.sort();

    // A base key a mod mount serves is the shadow, stated.
    let mut shadowed_base_keys: Vec<(String, String)> = Vec::new();
    for key in base_keys {
        let normalised = sf_io::vfs::normalise(key);
        if normalised.is_empty() {
            continue;
        }
        let Some(mount) = vfs.serving_mount(&normalised) else {
            continue;
        };
        if let Some((label, true)) = label_of(mount.id) {
            shadowed_base_keys.push((normalised, label));
        }
    }

    let globals = snapshot(state, &mod_globals);
    let readbacks = readbacks(state, reads);
    Ok(ScriptReport {
        mount_order: mounts.order.as_str().to_string(),
        runs,
        globals,
        mod_globals,
        readbacks,
        shadowed_base_keys,
    })
}

/// The merged state's global names, as a set.
fn global_names(state: &State) -> HashSet<String> {
    let mut out = HashSet::new();
    let globals = state.globals();
    let Ok(table) = globals.try_borrow() else {
        return out;
    };
    for (key, value) in table.pairs() {
        if let sf_lua::Value::Str(name) = key {
            if !value.is_nil() {
                out.insert(String::from_utf8_lossy(&name).into_owned());
            }
        }
    }
    out
}

/// Every global in the merged state, sorted, with its type and (for scalars) its value.
fn snapshot(state: &State, mod_globals: &[String]) -> Vec<GlobalValue> {
    let mut map: BTreeMap<String, GlobalValue> = BTreeMap::new();
    let globals = state.globals();
    if let Ok(table) = globals.try_borrow() {
        for (key, value) in table.pairs() {
            if let sf_lua::Value::Str(name) = key {
                let name = String::from_utf8_lossy(&name).into_owned();
                if value.is_nil() {
                    continue;
                }
                let scalar = match value {
                    sf_lua::Value::Number(_) | sf_lua::Value::Str(_) => {
                        sf_lua::value::short_describe(&value)
                    }
                    _ => String::new(),
                };
                let from_mod = mod_globals.contains(&name);
                map.insert(
                    name.clone(),
                    GlobalValue {
                        name,
                        type_name: value.type_name().to_string(),
                        value: scalar,
                        from_mod,
                    },
                );
            }
        }
    }
    map.into_values().collect()
}

/// The requested readbacks.
fn readbacks(state: &State, reads: &[String]) -> Vec<GlobalValue> {
    let mut out = Vec::with_capacity(reads.len());
    for name in reads {
        let value = state.get_global(name);
        let scalar = match &value {
            sf_lua::Value::Number(_) | sf_lua::Value::Str(_) => {
                sf_lua::value::short_describe(&value)
            }
            _ => String::new(),
        };
        out.push(GlobalValue {
            name: name.clone(),
            type_name: value.type_name().to_string(),
            value: scalar,
            from_mod: false,
        });
    }
    out
}

/// The base script keys a caller did not name but that exist under the script prefix, sorted.
/// A convenience for tooling that wants the whole base script surface; the loader itself works
/// from explicit keys so its order is always the caller's.
pub fn base_script_keys(vfs: &Vfs, mounts: &MountReport) -> R<Vec<String>> {
    let base_ids: HashSet<u32> = mounts
        .entries
        .iter()
        .filter(|e| {
            !matches!(
                e.kind,
                MountKind::ModAssetsPak | MountKind::ModLooseTree | MountKind::ModPackage
            )
        })
        .filter_map(|e| e.mount_id)
        .collect();
    let mut out: Vec<String> = Vec::new();
    for mount in vfs.mounts() {
        if !base_ids.contains(&mount.id) {
            continue;
        }
        for key in &mount.keys {
            if key.starts_with(SCRIPT_PREFIX) && key.ends_with(".lua") && !out.contains(key) {
                out.push(key.clone());
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(Error::new(ErrorKind::Schema)
            .context("no base script key was found under the mounted plan"));
    }
    Ok(out)
}
