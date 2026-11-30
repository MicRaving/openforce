// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-1 (hurt walk, recurring): the walk-group movie a figure library plays for each walk variant
//! is the one its `kGdJobGroupWalk` registers (`object/object_figure_init.lua`), and a variant the
//! group does not register plays the library's walk movie (`kDrwAnimDefault`). Walking every
//! library of the data, every variant: the clip we resolve is the registered file (or the walk
//! file), it has a length, and it is the same clip the engine's lookup lands on. The old rule
//! tried `<lib>_retreat.bob` first in every library, so the orc (which registers no retreat
//! movie but ships an unrelated `figure_orc_retreat.bob`) drew a non-walking clip for a wounded
//! walk: the figure slid over the ground in a pose that does not step.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use sf_render::figure_anim::ClipKind;
use sf_render::Art;

/// One library's walk group: the variant (`Default`, `Run`, `Retreat`, ...) -> movie name, and the
/// file base (`base_name`).
#[derive(Default, Clone)]
struct Lib {
    base: String,
    walk: BTreeMap<String, String>,
}

fn quoted(value: &str) -> Option<String> {
    let start = value.find('"')? + 1;
    let end = start + value[start..].find('"')?;
    Some(value[start..end].to_string())
}

/// `Movies.<key> = CreateMovieLib{...}`, `CreateMovieLib(<Table>)` and `Movies.<a> = Movies.<b>`.
fn parse(text: &str) -> BTreeMap<String, Lib> {
    let mut tables: BTreeMap<String, Lib> = BTreeMap::new();
    let mut libs: BTreeMap<String, Lib> = BTreeMap::new();
    let mut aliases: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, bool)> = None; // (name, is_table)
    let mut in_walk = false;
    let flush = |current: &mut Option<(String, bool)>,
                 lib: &Lib,
                 tables: &mut BTreeMap<String, Lib>,
                 libs: &mut BTreeMap<String, Lib>| {
        if let Some((name, is_table)) = current.take() {
            if is_table {
                tables.insert(name, lib.clone());
            } else {
                libs.insert(name, lib.clone());
            }
        }
    };
    let mut lib = Lib::default();
    for line in text.lines() {
        let s = line.trim();
        if s.starts_with("DwarfAnims") && s.contains('=') && !s.contains('.') {
            flush(&mut current, &lib, &mut tables, &mut libs);
            lib = Lib::default();
            current = Some(("DwarfAnims".into(), true));
            in_walk = false;
            continue;
        }
        if let Some(rest) = s.strip_prefix("Movies.") {
            let Some((key, value)) = rest.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim().to_string(), value.trim());
            flush(&mut current, &lib, &mut tables, &mut libs);
            lib = Lib::default();
            in_walk = false;
            if let Some(table) = value
                .strip_prefix("CreateMovieLib(")
                .and_then(|v| v.strip_suffix(')'))
            {
                if let Some(t) = tables.get(table) {
                    let mut l = t.clone();
                    l.base = key.clone();
                    libs.insert(key, l);
                }
            } else if value.starts_with("CreateMovieLib") && value.contains('{') {
                current = Some((key, false));
            } else if let Some(other) = value.strip_prefix("Movies.") {
                aliases.push((key, other.trim().to_string()));
            }
            continue;
        }
        if current.is_none() {
            continue;
        }
        if s.starts_with("base_name") || s.contains("base_name =") {
            if let Some(b) = quoted(s) {
                lib.base = b;
            }
        }
        if s.starts_with("kGdJobGroupWalk") && s.contains('{') {
            in_walk = true;
            continue;
        }
        if in_walk {
            if s.starts_with('}') {
                in_walk = false;
            } else if let Some((name, value)) = s.split_once('=') {
                if let (Some(name), Some(value)) =
                    (name.trim().strip_prefix("kDrwAnim"), quoted(value))
                {
                    lib.walk.insert(name.to_string(), value);
                }
            }
        }
    }
    flush(&mut current, &lib, &mut tables, &mut libs);
    for (alias, target) in aliases {
        if let Some(l) = libs.get(&target).cloned() {
            libs.entry(alias).or_insert(l);
        }
    }
    libs
}

#[test]
fn every_library_plays_the_walk_group_movie_it_registers_and_the_walk_otherwise() {
    let (Some(install), Some(corpus)) = (
        std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()),
        std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()),
    ) else {
        println!("skip: no corpus");
        return;
    };
    let install = PathBuf::from(install);
    let lua = PathBuf::from(corpus)
        .parent()
        .map(|p| p.join("lua_sources/object/object_figure_init.lua"));
    let Some(text) = lua.and_then(|p| std::fs::read(p).ok()) else {
        println!("skip: no lua_sources");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        println!("skip: no GameData.cff");
        return;
    };
    let Ok(art) = Art::open(&install, &db) else {
        println!("skip: the art does not open");
        return;
    };
    let text = String::from_utf8_lossy(&text).into_owned();
    let libs = parse(&text);
    assert!(libs.len() > 80, "parsed {} libraries", libs.len());

    let kinds = [
        ("Default", ClipKind::Walk),
        ("Run", ClipKind::Run),
        ("Retreat", ClipKind::Retreat),
    ];
    let (mut checked, mut wrong) = (0usize, Vec::<String>::new());
    for (key, lib) in &libs {
        let Some(default) = lib.walk.get("Default") else {
            continue;
        };
        // The files are keyed by `base_name`; a library's key is the asset name when none is given.
        let base = if lib.base.is_empty() { key } else { &lib.base };
        for (variant, kind) in kinds {
            let registered = lib.walk.get(variant).unwrap_or(default);
            // The registered movie, else the library's walk (the engine's fallback); a variant that
            // names a movie the install does not ship falls through to the walk the same way.
            let expect = [registered.as_str(), default.as_str()]
                .into_iter()
                .map(|n| format!("animation/{base}_{n}.bob"))
                .find_map(|p| art.read(&p).map(|b| (p, b)));
            let Some((path, bytes)) = expect else {
                continue;
            };
            let want = sf_assets::BobDocument::parse(&bytes).unwrap();
            let want = sf_render::Animation::from_bob(&want);
            checked += 1;
            let got = art.clip(&[base.as_str()], kind);
            match got {
                None => wrong.push(format!("{key} {variant}: no clip, expected {path}")),
                Some(got) => {
                    if got.duration <= 0.0 {
                        wrong.push(format!("{key} {variant}: zero length"));
                    } else if got.duration != want.duration || got.tracks.len() != want.tracks.len()
                    {
                        wrong.push(format!(
                            "{key} {variant}: got a {:.3}s clip, expected {path} ({:.3}s)",
                            got.duration, want.duration
                        ));
                    }
                }
            }
        }
    }
    eprintln!("walk-group movies checked: {checked}");
    assert!(checked > 150, "only {checked} checked");
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Every unit of the unit table, every race: the wounded walk it draws resolves to a clip with a
/// length, and a unit whose library registers no retreat movie draws exactly its own walk clip
/// (no unrelated `*_retreat.bob`, the orc's slide). The bases are the ones the figure loader
/// builds (`animset`, `animset_normal`, the meshes).
#[test]
fn every_unit_types_wounded_walk_is_a_walking_clip() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: no install");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        return;
    };
    let Ok(art) = Art::open(&install, &db) else {
        return;
    };
    let (mut units, mut orcs, mut own_walk) = (0usize, 0usize, 0usize);
    let mut wrong = Vec::<String>::new();
    for id in 0..=u16::MAX {
        let Some(recipe) = art.recipe(id) else {
            continue;
        };
        if recipe.animset.is_empty() {
            continue;
        }
        let normal = format!("{}_normal", recipe.animset);
        let mut bases: Vec<&str> = vec![recipe.animset.as_str(), normal.as_str()];
        bases.extend(recipe.meshes.iter().map(String::as_str));
        let Some(walk) = art.clip(&bases, ClipKind::Walk) else {
            continue; // never walks
        };
        units += 1;
        if recipe.animset.starts_with("figure_orc") {
            orcs += 1;
        }
        let Some(limp) = art.clip(&bases, ClipKind::Retreat) else {
            wrong.push(format!("unit {id} ({}): no wounded walk", recipe.animset));
            continue;
        };
        if limp.duration <= 0.0 || limp.tracks.is_empty() {
            wrong.push(format!(
                "unit {id} ({}): the wounded walk has no length",
                recipe.animset
            ));
        }
        // A library that registers no retreat movie limps on its walk clip.
        let registers = sf_render::figure_anim::registers_retreat(&recipe.animset);
        if !registers {
            own_walk += 1;
            if limp.duration != walk.duration || limp.tracks.len() != walk.tracks.len() {
                wrong.push(format!(
                    "unit {id} ({}): limp {:.3}s is not its walk {:.3}s",
                    recipe.animset, limp.duration, walk.duration
                ));
            }
        }
    }
    eprintln!("units checked: {units} (orcs {orcs}, limping on their own walk {own_walk})");
    assert!(units > 300, "only {units} units resolved");
    assert!(orcs > 0, "no orc unit resolved");
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The war and carry variants against the Lua (round 2 listed four mismatches, round 3 fixed them:
/// a carry walk is the registered movie, else the library's walk). Expected: the movie the walk group registers for the variant, else
/// the library's walk movie; compared by the clip's length and track count. Prints one line per
/// mismatch and the totals; run with `--nocapture`.
#[test]
fn the_other_walk_variants_against_the_lua_are_listed() {
    let (Some(install), Some(corpus)) = (
        std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()),
        std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()),
    ) else {
        println!("skip: no corpus");
        return;
    };
    let install = PathBuf::from(install);
    let lua = PathBuf::from(corpus)
        .parent()
        .map(|p| p.join("lua_sources/object/object_figure_init.lua"));
    let Some(text) = lua.and_then(|p| std::fs::read(p).ok()) else {
        println!("skip: no lua_sources");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        return;
    };
    let Ok(art) = Art::open(&install, &db) else {
        return;
    };
    let libs = parse(&String::from_utf8_lossy(&text));
    let kinds = [
        ("War", ClipKind::War),
        ("Shoulder", ClipKind::CarryShoulder),
        ("Front", ClipKind::CarryFront),
        ("Magic", ClipKind::CarryMagic),
    ];
    let (mut checked, mut mismatched) = (0usize, 0usize);
    for (key, lib) in &libs {
        let Some(default) = lib.walk.get("Default") else {
            continue;
        };
        let base = if lib.base.is_empty() { key } else { &lib.base };
        for (variant, kind) in kinds {
            let registered = lib.walk.get(variant).unwrap_or(default);
            let expect = [registered.as_str(), default.as_str()]
                .into_iter()
                .map(|n| format!("animation/{base}_{n}.bob"))
                .find_map(|p| art.read(&p).map(|b| (p, b)));
            let Some((path, bytes)) = expect else {
                continue;
            };
            let want =
                sf_render::Animation::from_bob(&sf_assets::BobDocument::parse(&bytes).unwrap());
            checked += 1;
            let got = art.clip(&[base.as_str()], kind);
            let same = got.as_ref().is_some_and(|g| {
                g.duration == want.duration && g.tracks.len() == want.tracks.len()
            });
            if !same {
                mismatched += 1;
                println!(
                    "MISMATCH {key} {variant}: lua says {} ({}), we play {}",
                    registered,
                    path,
                    got.map_or("nothing".to_string(), |g| format!(
                        "a {:.3}s clip",
                        g.duration
                    ))
                );
            }
        }
    }
    println!("variants checked {checked}, mismatched {mismatched}");
    assert_eq!(
        mismatched, 0,
        "{mismatched} of {checked} walk variants differ from the Lua"
    );
}
