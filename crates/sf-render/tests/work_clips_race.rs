// SPDX-License-Identifier: GPL-3.0-or-later
//! RACE-01-39 / RACE-01-40: every worker library's economy movie is its own `CreateMovieLib` row -
//! the movie and its play mode (`kDrwPlayLooped` / `kDrwPlayStretched`) - and that is **all** it
//! plays. The elf's sawmill loops where the human's, the dwarf's and dark elf's stonemason clips
//! stretch; the dwarf's and orc's forge and the troll's club maker stretch where the human's and
//! the dark elf's smith pair loops. A library with no row for a job plays its idle - it never
//! borrows another library's movie (the orc fisher's job 98 is the case the owner reported: the
//! human's `fish` is registered by no orc row and ships no `figure_orc_fish.bob`).
//!
//! The rows are read from `lua_sources/object/object_figure_init.lua` and compared with ours, and
//! every race's worker model is built from its body to check the clip it really resolves. Skips
//! without the install or the Lua sources.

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

/// The economy jobs of `object_figure_init.lua`: the Lua key and its `kGdJob*` id.
const JOBS: [(u16, &str); 20] = [
    (5, "kGdJobCarpenterWork"),
    (18, "kGdJobBuilderBuild"),
    (26, "kGdJobWoodCutterCutTree"),
    (35, "kGdJobStoneMinerCrushStone"),
    (37, "kGdJobClubMakerWork"),
    (48, "kGdJobSmelterWork"),
    (54, "kGdJobShrineWorkerTakeMana"),
    (57, "kGdJobFoodWorkerWork"),
    (60, "kGdJobGathererWork"),
    (63, "kGdJobPriestWork"),
    (78, "kGdJobForesterPlant"),
    (85, "kGdJobFarmerSow"),
    (87, "kGdJobCorpseCollectorCutCorpse"),
    (90, "kGdJobFarmerHarvest"),
    (98, "kGdJobFisherWork"),
    (113, "kGdJobMinerWork"),
    (120, "kGdJobSmithWork"),
    (122, "kGdJobHunterCutCorpse"),
    (128, "kGdJobHunterHitTarget"),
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

/// The movie names of one row's **subtype 0** (`CreateMovieLib`'s registration loop: a numeric
/// key `n` is subtype `n-1`, so a flat `{"a", "b"}` is subtypes 0 and 1 of one clip each and only
/// `a` answers an economy job; the smith's `{{anim="a"}, {anim="b"}}` is one subtype of two
/// variants). Sounds (`name = "..."`) are not movies.
fn movie_names(value: &str) -> Vec<String> {
    let names = anim_names(value);
    if !names.is_empty() {
        return names;
    }
    // The first movie-ish field of the row: a keyed `kDrwAnimDefault`/`[1]`, or the first bare
    // value (the row's subtype 0). Everything after it is another subtype. `value` still carries
    // the row's own `kGdJobX =`, so the table starts at its first `{`.
    let value = value.split_once('=').map_or(value, |(_, tail)| tail);
    let inner = value.trim();
    let inner = inner
        .strip_prefix('{')
        .and_then(|v| v.rfind('}').map(|at| &v[..at]))
        .unwrap_or(inner);
    let fields = split_fields(inner);
    let mut chosen = None;
    for (key, val) in &fields {
        match key.as_deref() {
            Some("mode") | Some("sound") | Some("walkcycle") | Some("base_name") => continue,
            Some("kDrwAnimDefault") => {
                chosen = Some(*val);
                break;
            }
            Some(k) if k.chars().all(|c| c.is_ascii_digit()) => {
                if k == "1" {
                    chosen = Some(*val);
                }
                break;
            }
            Some(_) => continue,
            None => {
                chosen = Some(*val);
                break;
            }
        }
    }
    let Some(val) = chosen else { return Vec::new() };
    tag_names(val)
}

/// The variant names of one subtype's value: the `anim = "..."` of each tag, or a bare string.
fn tag_names(value: &str) -> Vec<String> {
    let v = value.trim();
    if !v.starts_with('{') {
        return quoted_all(v);
    }
    let inner = v
        .strip_prefix('{')
        .and_then(|t| t.rfind('}').map(|at| &t[..at]))
        .unwrap_or(v);
    let mut out = Vec::new();
    for (key, val) in split_fields(inner) {
        match key.as_deref() {
            // A tag's own field: its movie. A tag's `sound` is not a movie.
            Some("anim") => out.extend(quoted_all(val)),
            Some(_) => {}
            None => out.extend(tag_names(val)),
        }
    }
    out
}

/// Split a Lua table body at its commas at depth 0 into `(key, value)`; a bare value has no key.
fn split_fields(text: &str) -> Vec<(Option<String>, &str)> {
    let mut fields = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (at, ch) in text.char_indices() {
        match ch {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ',' | ';' if depth == 0 => {
                fields.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    fields.push(&text[start..]);
    let mut out = Vec::new();
    for f in fields {
        let f = f.trim();
        if f.is_empty() {
            continue;
        }
        match f.split_once('=') {
            Some((key, val)) if !key.trim().is_empty() && !val.trim().is_empty() => {
                let key = key.trim().trim_start_matches('[').trim_end_matches(']');
                out.push((Some(key.trim().to_string()), val.trim()));
            }
            _ => out.push((None, f)),
        }
    }
    out
}

/// Every `"..."` of the text, in order.
fn quoted_all(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(name) = quoted(rest) {
        let at = rest.find('"').unwrap_or(0) + name.len() + 2;
        out.push(name);
        rest = &rest[at..];
    }
    out
}

/// The `anim = "..."` names of a two-anim row (the smith's hold/hammer pair).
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

/// One `Movies.<key> = ...` block of the Lua: its key, the declaration line and its body.
struct Block {
    key: String,
    decl: String,
    body: Vec<String>,
}

/// The `CreateMovieLib` / local-table blocks of the file, in order.
fn blocks(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("Movies.") || line.starts_with("DwarfAnims") {
            let key = line
                .strip_prefix("Movies.")
                .unwrap_or("DwarfAnims")
                .split([' ', '='])
                .next()
                .unwrap_or("")
                .to_string();
            let mut body = Vec::new();
            let mut j = i + 1;
            while j < lines.len()
                && !lines[j].starts_with("Movies.")
                && !lines[j].starts_with("DwarfAnims")
            {
                body.push(lines[j].to_string());
                j += 1;
            }
            out.push(Block {
                key,
                decl: line.to_string(),
                body,
            });
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// The local table a `CreateMovieLib(<name>)` alias reads, if the block is one.
fn alias_source(decl: &str) -> Option<String> {
    let at = decl.find("CreateMovieLib(")? + "CreateMovieLib(".len();
    let name: String = decl[at..]
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Every `(library, job) -> row` of the Lua: the economy rows of the six worker libraries. The
/// dwarf libraries share the `DwarfAnims` local table and its `CreateMovieLib` alias.
fn parse(text: &str) -> BTreeMap<(String, u16), Row> {
    let blocks = blocks(text);
    // A shared local table's (base name, body), by its variable name.
    let mut shared: BTreeMap<&str, (String, &[String])> = BTreeMap::new();
    for b in &blocks {
        let base = quoted(&format!(
            "{} {}",
            b.decl,
            b.body.first().map_or("", String::as_str)
        ));
        if let Some(base) = base {
            shared.insert(b.key.as_str(), (base, &b.body));
        }
    }
    let mut rows = BTreeMap::new();
    for b in &blocks {
        let (base, body): (String, &[String]) = match alias_source(&b.decl) {
            Some(source) => match shared.get(source.as_str()) {
                Some((base, body)) => (base.clone(), body),
                None => continue,
            },
            None => {
                let base = quoted(&format!(
                    "{} {}",
                    b.decl,
                    b.body.first().map_or("", String::as_str)
                ));
                let Some(base) = base else { continue };
                (base, &b.body)
            }
        };
        let mut k = 0usize;
        while k < body.len() {
            let s = body[k].trim();
            let Some((job, _)) = JOBS.iter().find(|(_, key)| s.starts_with(*key)) else {
                k += 1;
                continue;
            };
            // The value may span lines (the smith's two-anim row).
            let mut value = String::new();
            let mut depth = 0i32;
            while k < body.len() {
                let line = body[k].as_str();
                value.push_str(line);
                value.push(' ');
                depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
                k += 1;
                if depth <= 0 {
                    break;
                }
            }
            let value = value.split("--").next().unwrap_or("").to_string();
            let looped = value.contains("kDrwPlayLooped");
            let stretched = value.contains("kDrwPlayStretched");
            assert!(
                looped || stretched,
                "{base} job {job}: no play mode in {value}"
            );
            let names = movie_names(&value);
            assert!(
                !names.is_empty(),
                "{base} job {job}: no movie name in {value}"
            );
            rows.insert((base.clone(), *job), Row { names, looped });
        }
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
    sf_game::rts::workers::dress_worker(&mut f, sf_game::rts::workers::worker_body(race), true);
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
    assert!(
        rows.len() >= 60,
        "the Lua's economy rows: only {} read",
        rows.len()
    );

    // 1. Our table is the Lua's, row for row and mode for mode - every economy job, not only the
    //    building-inside ones.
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

    // 2. Every race's employed worker resolves its library's own movie, with that file's length,
    //    and plays it in the library's mode; a job its library does not register stays the idle.
    let mut checked = 0usize;
    for (race, want) in RACES {
        let Some(model) = worker(&art, race) else {
            panic!("race {race}: no worker model");
        };
        assert_eq!(model.animset(), want, "race {race}: the worker's library");
        let shipped = model.clip_kinds();
        for (job, key) in JOBS {
            let kind = ClipKind::Work(job);
            match rows.get(&(want.to_string(), job)) {
                Some(row) => {
                    let first = &row.names[0];
                    let path = format!("animation/{want}_{first}.bob");
                    let Some(bytes) = art.read(&path) else {
                        wrong.push(format!(
                            "race {race} job {job} ({key}): {} does not ship ({path})",
                            row.names[0]
                        ));
                        continue;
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
    assert!(checked >= 60, "only {checked} library movies checked");
    eprintln!(
        "economy movies checked: {checked} over {} libraries",
        RACES.len()
    );
}
