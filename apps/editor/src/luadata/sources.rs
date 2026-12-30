// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a Lua data table's text comes from, and where a mod's copy of it goes
//! (`docs/spec/ASSETS-05-IMPORT.md` §9).
//!
//! The engine reads `script/sql_*.lua` and the effect library as **Lua 4.0 bytecode out of the
//! paks**; a mod shadows a file by shipping its own loose copy with the same relative path
//! (`docs/MODS.md` §4). Writing one of those files therefore needs *source text*, and the
//! install ships it: `modding\Original Scripts\` carries the official Lua of the same version
//! (ASSETS-05-8). The text there is byte-identical to the published Lua corpus of this build —
//! [`tests::the_installs_original_scripts_are_the_published_corpus`] checks it, and
//! [`tests::the_text_tables_are_the_installs_bytecode`] checks the text against the bytecode
//! the engine actually loads.
//!
//! # Rules this module keeps
//!
//! * **The mod's copy wins.** A file the mod already has is patched again, so two edits build on
//!   each other instead of the second overwriting the first.
//! * **Nothing is written outside the mod.** A table goes to `<mod>/script/<name>.lua` or
//!   `<mod>/object/<name>.lua`; the mod folder is the only root.
//! * **Text only.** A base that is bytecode (a first byte of `0x1b`) is refused by name: there is
//!   nothing to patch in compiled Lua.

use std::path::{Path, PathBuf};

/// The relative paths of the tables a new mesh name is written into, per kind
/// (`docs/spec/ASSETS-05-IMPORT.md` §8).
pub const SQL_ITEM: &str = "script/sql_item.lua";
pub const SQL_HEAD: &str = "script/sql_head.lua";
pub const SQL_OBJECT: &str = "script/sql_object.lua";
pub const SQL_BUILDING: &str = "script/sql_building.lua";

/// The effect registrations of the spell-line cues (`EFFECT-01-01`).
pub const EFFECT_REGISTER: &str = "object/object_effect_register.lua";

/// The official Lua source tree from the environment: `SPELLFORCE_LUA`, when it carries a
/// `script/` folder.
///
/// `SPELLFORCE_CORPUS` is deliberately not used: it is the unpacked install, where the effect
/// library is still **bytecode** (`object/object_effect_register.lua` starts with `0x1b`), and a
/// patch needs text. The install's own `modding/Original Scripts` is the text of the same build
/// ([`root`]).
pub fn root_from_env() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_LUA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|root| root.join("script").is_dir())
}

/// The folder whose `script/` and `object/` are the official Lua source of this install.
///
/// 1. `SPELLFORCE_LUA`, when it has a `script/` folder;
/// 2. `<install>/modding/Original Scripts` — the install's own official text (ASSETS-05-8);
/// 3. `<install>`, when its `script/` folder carries the tables (a loose tree);
/// 4. `<install>/../lua_sources` — the published corpus beside the install (this project's tree);
/// 5. the install, so a failure names the folder the modder typed.
pub fn root(install: &Path) -> PathBuf {
    let has_script = |root: &Path| root.join("script").is_dir();
    if let Some(env) = std::env::var_os("SPELLFORCE_LUA").filter(|v| !v.is_empty()) {
        let root = PathBuf::from(env);
        if has_script(&root) {
            return root;
        }
    }
    if let Some(root) = crate::install::lua_text_root(install) {
        return root;
    }
    if install.join("script").join("sql_item.lua").is_file() {
        return install.to_path_buf();
    }
    if let Some(parent) = install.parent() {
        let corpus = parent.join("lua_sources");
        if has_script(&corpus) {
            return corpus;
        }
    }
    install.to_path_buf()
}

/// Read a table's base text: the mod's own copy when it has one, else the official source.
///
/// Returns the path read and whether it was the mod's copy (so a caller can report what a write
/// patched).
pub fn read_base(
    mod_dir: &Path,
    lua_root: &Path,
    relative: &str,
) -> Result<(PathBuf, Vec<u8>, bool), String> {
    let own = mod_dir.join(relative);
    let (path, copied) = if crate::staged::is_file(&own) {
        (own, false)
    } else {
        (lua_root.join(relative), true)
    };
    let bytes =
        crate::staged::read(&path).ok_or_else(|| format!("{}: cannot be read", path.display()))?;
    if bytes.first() == Some(&0x1b) {
        return Err(format!(
            "{} is compiled Lua bytecode; a patch needs the source text \
             (modding/Original Scripts)",
            path.display()
        ));
    }
    Ok((path, bytes, copied))
}

/// Where a table's patched copy goes in the mod.
pub fn mod_target(mod_dir: &Path, relative: &str) -> PathBuf {
    mod_dir.join(relative)
}

/// Check a patched table and write it into the mod folder.
///
/// The file is parsed with [`sf_lua::check`] before anything is written, so a table the engine
/// cannot load never reaches the mod. The write goes through a temporary file, so a failed write
/// leaves the previous copy in place.
pub fn write_patched(mod_dir: &Path, relative: &str, patched: &[u8]) -> Result<PathBuf, String> {
    let name = relative.rsplit('/').next().unwrap_or(relative).to_string();
    sf_lua::check(&name, patched).map_err(|e| format!("the patched {name} does not parse: {e}"))?;
    let target = mod_target(mod_dir, relative);
    crate::staged::write(&target, patched)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// The install's own `modding/Original Scripts` carries the same bytes as the published Lua
    /// corpus of this build, so writing one or the other is the same file. This is how the
    /// "version that matches the install's bytecode" was established: same tree, same bytes.
    #[test]
    fn the_installs_original_scripts_are_the_published_corpus() {
        let Some(install) = install() else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Some(corpus) = root_from_env() else {
            println!("skip: no published Lua corpus (SPELLFORCE_LUA)");
            return;
        };
        let original = install.join("modding").join("Original Scripts");
        let mut checked = 0usize;
        for relative in [
            SQL_ITEM,
            SQL_HEAD,
            SQL_OBJECT,
            SQL_BUILDING,
            EFFECT_REGISTER,
        ] {
            let (Ok(theirs), Ok(ours)) = (
                std::fs::read(original.join(relative)),
                std::fs::read(corpus.join(relative)),
            ) else {
                continue;
            };
            assert!(
                theirs == ours,
                "{relative} differs between the install ({}) and the corpus ({})",
                original.display(),
                corpus.display()
            );
            checked += 1;
        }
        println!(
            "{checked} table{} identical between the install and the corpus",
            crate::ui::widgets::plural_suffix(checked)
        );
        assert!(checked >= 1, "no table was found in both trees");
    }

    /// The text tables and the bytecode in the paks are the same data: run both and compare every
    /// row the two share, field by field. This is the check that the text a mod ships is the table
    /// the engine loads; the only difference it found on this build is 23 `tcg_*` object rows the
    /// text has and the pak does not (`sql_object.lua`, see the printout).
    #[test]
    fn the_text_tables_are_the_installs_bytecode() {
        let Some(install) = install() else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let lua_root = root(&install);
        let mut compared = 0usize;
        let mut rows = 0usize;
        for relative in [
            SQL_ITEM,
            SQL_HEAD,
            SQL_OBJECT,
            SQL_BUILDING,
            "script/sql_effect.lua",
            "script/sql_good.lua",
            "script/sql_race.lua",
            "script/sql_spellline.lua",
            "script/sql_unit.lua",
        ] {
            let Some(bytecode) = art.read(relative) else {
                println!("note: the install has no {relative}");
                continue;
            };
            let Ok(text) = std::fs::read(lua_root.join(relative)) else {
                continue;
            };
            let name = relative.rsplit('/').next().unwrap_or(relative).to_string();

            // The compiled chunk: run it and read its table through the same conversion the
            // writer's reader uses.
            let mut state = sf_lua::State::new();
            sf_lua::install(&mut state);
            let compiled_values = if bytecode.first() == Some(&0x1b) {
                sf_lua::run_bytecode(&mut state, &name, &bytecode)
            } else {
                sf_lua::run(&mut state, &name, &bytecode)
            };
            let compiled_values = compiled_values.unwrap_or_else(|e| panic!("{name}: {e}"));
            let compiled = crate::luadata::value::table_of_results(&name, &compiled_values)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let from_text =
                crate::luadata::value::read(&name, &text).unwrap_or_else(|e| panic!("{name}: {e}"));

            // Every row both tables have must be the same value; the text may add rows the
            // install's export predates.
            let mut shared = 0usize;
            for (key, row) in compiled.entries() {
                let other = from_text.field(key).unwrap_or_else(|| {
                    panic!("{name}: the text has no row {key:?} that the pak has")
                });
                assert!(
                    crate::luadata::value::same_value(row, other),
                    "{name}: row {key:?} differs between the text and the pak"
                );
                shared += 1;
            }
            let extra: Vec<i64> = from_text
                .indexed()
                .iter()
                .filter(|(key, _)| compiled.get_index(*key).is_none())
                .map(|(key, _)| *key)
                .collect();
            println!(
                "{name}: {shared} shared row{} identical, {} row{} only in the text {}",
                crate::ui::widgets::plural_suffix(shared),
                extra.len(),
                crate::ui::widgets::plural_suffix(extra.len()),
                if extra.is_empty() {
                    String::new()
                } else {
                    format!("(first {:?})", extra.iter().take(4).collect::<Vec<_>>())
                }
            );
            if relative == SQL_OBJECT {
                // The 23 rows are the trading-card-game object types (`tcg_*`), added to the
                // modding kit's export after the pak was built.
                assert_eq!(extra.len(), 23, "{name}: the extra rows are measured at 23");
            } else {
                assert!(
                    extra.is_empty(),
                    "{name}: {} extra row{}",
                    extra.len(),
                    crate::ui::widgets::plural_suffix(extra.len())
                );
            }
            compared += 1;
            rows += shared;
        }
        println!(
            "{compared} table{}, {rows} row{} identical between text and bytecode",
            crate::ui::widgets::plural_suffix(compared),
            crate::ui::widgets::plural_suffix(rows)
        );
        assert!(compared >= 1, "no table could be compared");
    }

    #[test]
    fn a_bytecode_base_is_refused_by_name() {
        let dir = std::env::temp_dir().join(format!("sf-luadata-bytecode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lua = dir.join("lua");
        std::fs::create_dir_all(lua.join("script")).unwrap();
        std::fs::write(
            lua.join("script").join("sql_item.lua"),
            [0x1b, 0x4c, 0x75, 0x61],
        )
        .unwrap();
        let err = read_base(&dir.join("mod"), &lua, "script/sql_item.lua").unwrap_err();
        assert!(err.contains("bytecode"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The mod's own copy is preferred to the base, so a second edit patches the first.
    #[test]
    fn the_mods_copy_is_read_when_it_has_one() {
        let dir = std::env::temp_dir().join(format!("sf-luadata-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lua = dir.join("lua");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(lua.join("script")).unwrap();
        std::fs::create_dir_all(mod_dir.join("script")).unwrap();
        std::fs::write(lua.join(SQL_ITEM), "return {}").unwrap();
        std::fs::write(lua.join(SQL_HEAD), "return {}").unwrap();
        std::fs::write(mod_dir.join(SQL_ITEM), "return {[1] = {mesh={\"a\", }}}").unwrap();
        let (path, bytes, copied) = read_base(&mod_dir, &lua, SQL_ITEM).unwrap();
        assert_eq!(path, mod_dir.join(SQL_ITEM));
        assert!(!copied);
        assert!(String::from_utf8_lossy(&bytes).contains("\"a\""));
        let (path, _, copied) = read_base(&mod_dir, &lua, SQL_HEAD).unwrap();
        assert_eq!(path, lua.join(SQL_HEAD));
        assert!(copied);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
