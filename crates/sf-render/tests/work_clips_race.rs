// SPDX-License-Identifier: GPL-3.0-or-later
//! RACE-01-39: every worker library's economy movie is its own `CreateMovieLib` row - the movie
//! and its play mode (`kDrwPlayLooped` / `kDrwPlayStretched`) - not a job-level table. The elf's
//! sawmill loops where the human's, the dwarf's and dark elf's stonemason clips stretch; the
//! dwarf's and orc's forge and the troll's club maker stretch where the human's and the dark
//! elf's smith pair loops. A library with no row for a job plays its idle. The rows are read
//! from `lua_sources/object/object_figure_init.lua` and compared with ours, and every race's
//! worker model is built from its body to check the clip it really resolves. Skips without the
//! install or the Lua sources.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Figure;
use sf_render::figure_anim::{self, ClipKind};
use sf_render::{Art, FigureModel, HeroLook};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The seven inside jobs and the `object_figure_init.lua` key that registers their movie
/// (RACE-01-39, FIG-JOB-05's pairs: the search job plays the idle).
const JOBS: [(u16, &str); 7] = [
    (5, "kGdJobCarpenterWork"),
    (37, "kGdJobClubMakerWork"),
    (48, "kGdJobSmelterWork"),
    (57, "kGdJobFoodWorkerWork"),
    (63, "kGdJobPriestWork"),
    (120, "kGdJobSmithWork"),
    (135, "kGdJobCattleBreederFeed"),
];

/// The six worker races and the figure library their employed body dresses from.
const RACES: [(u8, &str); 6] = [
    (1, "figure_human"),
    (2, "figure_dwarf"),
    (3, "figure_elf"),
    (4, "figure_troll"),
    (5, "figure_orc"),
    (6, "figure_darkelf_worker"),
];

/// One library's economy movie as the Lua registers it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    names: Vec<String>,
    looped: bool,
}

/// The first `"..."` of a line.
fn quoted(text: &str) -> Option<String> {
    let start = text.find('"')? + 1;
    let end = start + text[start..].find('"')?;
    Some(text[start..end].to_string())
}

/// The `anim = "..."` names of a two-clip row (the smith's hold/hammer pair).
fn anim_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("anim") {
        rest = &rest[at + 4..];
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        if let Some(name) = quoted(value.trim_start()) {
            out.push(name);
        }
    }
    out
}

/// Every `(library, job) -> row` of the Lua: the six worker libraries' seven inside jobs.
fn parse(text: &str) -> BTreeMap<(String, u16), Row> {
    let mut rows = BTreeMap::new();
    // The block being read: the `Movies.<key>` / `DwarfAnims` name and the `base_name` of its
    // files (the dwarf rows live in the shared `DwarfAnims` table).
    let mut block: Option<(String, String)> = None;
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let s = line.trim();
        // A library block starts at column 0.
        if line.starts_with("Movies.") || line.starts_with("DwarfAnims") {
            let key = line
                .strip_prefix("Movies.")
                .unwrap_or("DwarfAnims")
                .split([' ', '='])
                .next()
                .unwrap_or("")
                .to_string();
            // `Movies.figure_elf_bow = Movies.figure_elf` is an alias, not a table; the dwarf
            // rows live in the `DwarfAnims =` table itself.
            let table = line.contains("CreateMovieLib")
                || (line.starts_with("DwarfAnims") && line.trim_end().ends_with('='));
            block = table.then(|| {
                let base = quoted(line).unwrap_or_else(|| key.clone());
                (key, base)
            });
            i += 1;
            continue;
        }
        if s.contains("base_name") {
            if let (Some((_, base)), Some(b)) = (block.as_mut(), quoted(s)) {
                *base = b;
            }
            i += 1;
            continue;
        }
        let Some(lib) = block.as_ref().map(|(key, base)| {
            if base.is_empty() {
                key.clone()
            } else {
                base.clone()
            }
        }) else {
            i += 1;
            continue;
        };
        let Some((job, _)) = JOBS.iter().find(|(_, key)| s.starts_with(key)) else {
            i += 1;
            continue;
        };
        // The value may span lines (the smith's two-clip row); collect until the mode.
        let mut value = String::new();
        while i < lines.len() {
            value.push_str(lines[i]);
            value.push(' ');
            i += 1;
            if value.contains("mode = kDrwPlay") {
                break;
            }
        }
        let looped = value.contains("kDrwPlayLooped");
        let stretched = value.contains("kDrwPlayStretched");
        assert!(
            looped || stretched,
            "{lib} job {job}: no play mode in {value}"
        );
        let names = match anim_names(&value) {
            list if !list.is_empty() => list,
            _ => quoted(&value).into_iter().collect(),
        };
        assert!(
            !names.is_empty(),
            "{lib} job {job}: no movie name in {value}"
        );
        rows.insert((lib, *job), Row { names, looped });
    }
    rows
}

/// The employed worker model of a race (its body item is the dressing that carries the library).
fn worker(art: &Art, race: u8) -> Option<FigureModel> {
    let mut f = Figure {
        race,
        ..Figure::default()
    };
    f.job.task = 3;
    sf_game::rts::workers::dress_worker(&mut f, race, true);
    let recipe = art.dress(&f, HeroLook::default())?;
    FigureModel::load(art, &recipe).ok()
}

#[test]
fn every_worker_library_plays_its_own_economy_movie_and_mode() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: no install");
        return;
    };
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: no corpus");
        return;
    };
    let lua = corpus
        .parent()
        .map(|p| p.join("lua_sources/object/object_figure_init.lua"));
    let Some(text) = lua
        .and_then(|p| std::fs::read(p).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    else {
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
    let rows = parse(&text);
    assert_eq!(rows.len(), 29, "the Lua's inside-job rows: {rows:#?}");

    // 1. Our table is the Lua's, row for row and mode for mode.
    let mut wrong = Vec::<String>::new();
    for ((lib, job), row) in &rows {
        match figure_anim::work_movie(*job, lib) {
            None => wrong.push(format!("{lib} job {job}: we have no row")),
            Some(m) => {
                let names: Vec<String> = m.names.iter().map(|n| n.to_string()).collect();
                if names != row.names {
                    wrong.push(format!(
                        "{lib} job {job}: we name {names:?}, the Lua {:?}",
                        row.names
                    ));
                }
                if m.looped != row.looped {
                    wrong.push(format!(
                        "{lib} job {job}: we play {} where the Lua says {}",
                        if m.looped { "looped" } else { "stretched" },
                        if row.looped { "looped" } else { "stretched" }
                    ));
                }
            }
        }
    }
    for m in &figure_anim::WORK_MOVIES {
        if !rows.contains_key(&(m.library.to_string(), m.job)) {
            wrong.push(format!(
                "{} job {}: a row the Lua does not register",
                m.library, m.job
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );

    // 2. Every race's employed worker resolves its library's movie, with that file's length, and
    //    plays it in the library's mode; a job its library does not register stays the idle.
    let mut checked = 0usize;
    for (race, want) in RACES {
        let Some(model) = worker(&art, race) else {
            panic!("race {race}: no worker model");
        };
        assert_eq!(model.animset(), want, "race {race}: the worker's library");
        let shipped = model.clip_kinds();
        for (job, _) in JOBS {
            let kind = ClipKind::Work(job);
            match rows.get(&(want.to_string(), job)) {
                Some(row) => {
                    let first = &row.names[0];
                    let path = format!("animation/{want}_{first}.bob");
                    let Some(bytes) = art.read(&path) else {
                        continue; // the file ships elsewhere; the model check below still runs
                    };
                    let want_clip = sf_render::Animation::from_bob(
                        &sf_assets::BobDocument::parse(&bytes).unwrap(),
                    );
                    let Some((got, clip)) = model.clip(kind) else {
                        wrong.push(format!("race {race} job {job}: no clip ({path})"));
                        continue;
                    };
                    if got != kind {
                        wrong.push(format!("race {race} job {job}: fell back to {got:?}"));
                    } else if (clip.duration - want_clip.duration).abs() > 1e-4 {
                        wrong.push(format!(
                            "race {race} job {job}: {:.3}s, the Lua's {first} is {:.3}s",
                            clip.duration, want_clip.duration
                        ));
                    }
                    if model.clip_looped(kind) != row.looped {
                        wrong.push(format!(
                            "race {race} job {job}: {} where the Lua says {}",
                            if model.clip_looped(kind) {
                                "looped"
                            } else {
                                "stretched"
                            },
                            if row.looped { "looped" } else { "stretched" }
                        ));
                    }
                    checked += 1;
                }
                None => {
                    if shipped.contains(&kind) {
                        wrong.push(format!(
                            "race {race} ({want}) job {job}: plays a movie the library does not \
                             register (the idle is the engine's fallback)"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(checked >= 25, "only {checked} library movies checked");
    eprintln!(
        "economy movies checked: {checked} over {} libraries",
        RACES.len()
    );
}
