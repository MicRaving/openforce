// SPDX-License-Identifier: GPL-3.0-or-later
//! FIG-JOB-T4 / FIG-JOB-T4a: every figure library plays the movies its own `CreateMovieLib` row
//! names. The game reads them by running the script (`movie_library`); here the readable script of
//! `lua_sources/object/object_figure_init.lua` is parsed as a text, by a reader that shares nothing
//! with the game's, and the two are compared row by row: the job, the subtype, every variant's file
//! and the play mode.
//!
//! Skips without the install or the Lua sources.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::handlers::SpecialBlow;
use sf_game::Figure;
use sf_render::figure_anim::{ClipKind, Grip};
use sf_render::movie_library::{constant, job, Blow, MovieKey, MovieRow, PlayMode};
use sf_render::{Art, FigureModel, HeroLook};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The jobs whose rows a figure plays by weapon, blow, shot, cast, hurt, ability and load.
const JOBS: [u16; 10] = [
    job::STRIKE,
    job::STAB,
    job::PUNCH,
    job::AIM,
    job::SHOOT,
    job::CAST,
    job::CAST_RESOLVE,
    job::CRITICAL_HIT,
    job::MELEE_ABILITY,
    job::STOOP,
];

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn script() -> Option<String> {
    let corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let path = corpus
        .parent()?
        .join("lua_sources/object/object_figure_init.lua");
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

// ---- the readable script --------------------------------------------------------------------

/// A value of a table constructor. A list entry's key is its number, as Lua counts it.
#[derive(Clone, Debug)]
enum Lit {
    Text(String),
    Name(String),
    Table(Vec<(String, Lit)>),
}

impl Lit {
    fn get(&self, key: &str) -> Option<&Lit> {
        match self {
            // The last assignment of a key wins, as in the constructor.
            Lit::Table(fields) => fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn mode(&self) -> Option<PlayMode> {
        match self.get("mode")? {
            Lit::Name(n) if n == "kDrwPlayLooped" => Some(PlayMode::Looped),
            Lit::Name(n) if n == "kDrwPlayStretched" => Some(PlayMode::Stretched),
            other => panic!("a play mode the shipped script does not use: {other:?}"),
        }
    }
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn peek(&mut self) -> u8 {
        while self.text[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
        self.text[self.at]
    }

    fn word(&mut self) -> String {
        self.peek();
        let from = self.at;
        while matches!(self.text[self.at], b'_' | b'.' | b'-')
            || self.text[self.at].is_ascii_alphanumeric()
        {
            self.at += 1;
        }
        assert!(self.at > from, "a word at byte {from}");
        String::from_utf8_lossy(&self.text[from..self.at]).into_owned()
    }

    fn value(&mut self) -> Lit {
        match self.peek() {
            b'"' => {
                self.at += 1;
                let from = self.at;
                while self.text[self.at] != b'"' {
                    self.at += 1;
                }
                self.at += 1;
                Lit::Text(String::from_utf8_lossy(&self.text[from..self.at - 1]).into_owned())
            }
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                let mut listed = 0;
                loop {
                    match self.peek() {
                        b'}' => {
                            self.at += 1;
                            return Lit::Table(fields);
                        }
                        b',' | b';' => {
                            self.at += 1;
                            continue;
                        }
                        _ => {}
                    }
                    let before = self.at;
                    if !matches!(self.text[self.at], b'"' | b'{') {
                        let key = self.word();
                        if self.peek() == b'=' {
                            self.at += 1;
                            fields.push((key, self.value()));
                            continue;
                        }
                        self.at = before;
                    }
                    listed += 1;
                    fields.push((listed.to_string(), self.value()));
                }
            }
            _ => Lit::Name(self.word()),
        }
    }
}

/// The libraries of the script: their names in `Movies` and their tables.
fn tables(text: &str) -> BTreeMap<String, Lit> {
    let text: String = text
        .lines()
        .map(|line| line.split("--").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let mut named: BTreeMap<String, Lit> = BTreeMap::new();
    let mut out: BTreeMap<String, Lit> = BTreeMap::new();
    let mut offset = 0;
    for line in text.lines() {
        let start = offset;
        offset += line.len() + 1;
        let Some((left, _)) = line.split_once('=') else {
            continue;
        };
        let left_trimmed = left.trim();
        // `DwarfAnims = {`, `DwarfAnims.kGdJobX = {`: the table three dwarf libraries share.
        if let Some(rest) = left_trimmed.strip_prefix("DwarfAnims") {
            let mut r = Reader {
                text: text.as_bytes(),
                at: start + left.len() + 1,
            };
            let value = r.value();
            match rest.strip_prefix('.') {
                None => {
                    named.insert("DwarfAnims".into(), value);
                }
                Some(key) => {
                    if let Some(Lit::Table(fields)) = named.get_mut("DwarfAnims") {
                        fields.push((key.to_string(), value));
                    }
                }
            }
            continue;
        }
        let Some(name) = left_trimmed.strip_prefix("Movies.") else {
            continue;
        };
        let mut r = Reader {
            text: text.as_bytes(),
            at: start + left.len() + 1,
        };
        let what = r.word();
        let table = if let Some(other) = what.strip_prefix("Movies.") {
            // `Movies.figure_tar_skerg = Movies.figure_skerg` names a library there is none of.
            out.get(other).cloned()
        } else {
            assert_eq!(what, "CreateMovieLib", "{name}");
            if r.peek() == b'(' {
                r.at += 1;
                named.get(&r.word()).cloned()
            } else {
                Some(r.value())
            }
        };
        if let Some(table) = table {
            out.insert(name.to_string(), table);
        }
    }
    out
}

/// What `CreateMovieLib` registers of a table, a file that does not ship left out.
fn rows(table: &Lit, ships: &dyn Fn(&str) -> bool) -> BTreeMap<MovieKey, MovieRow> {
    let Some(Lit::Text(base)) = table.get("base_name") else {
        panic!("a library without a base name");
    };
    let Lit::Table(params) = table else {
        panic!("a library is a table");
    };
    let mut out = BTreeMap::new();
    for (key, types) in params {
        if key == "base_name" || key == "walkcycle" {
            continue;
        }
        let movie_job = constant(key).unwrap_or_else(|| panic!("{key} is no constant"));
        let Lit::Table(entries) = types else {
            panic!("{base} {key}: not a table");
        };
        for (sub, variants) in entries {
            if sub == "mode" || sub == "sound" {
                continue;
            }
            let sub = match sub.parse::<u16>() {
                Ok(n) => n - 1,
                Err(_) => constant(sub).unwrap_or_else(|| panic!("{sub} is no constant")),
            };
            let list: Vec<&Lit> = match variants {
                Lit::Table(_) => (1..)
                    .map_while(|n: usize| variants.get(&n.to_string()))
                    .collect(),
                one => vec![one],
            };
            let mut row = MovieRow::default();
            for (n, entry) in list.iter().enumerate() {
                let anim = match entry {
                    Lit::Text(name) => name,
                    tagged => match tagged.get("anim") {
                        Some(Lit::Text(name)) => name,
                        _ => panic!("{base} {key}: no movie in {tagged:?}"),
                    },
                };
                let mut file = format!("{base}_{anim}");
                let attack = format!("{base}_attack{anim}");
                if matches!(key.as_str(), "kGdJobStrike" | "kGdJobStab" | "kGdJobPunch")
                    && ships(&attack)
                {
                    file = attack;
                }
                if !ships(&file) {
                    break;
                }
                if n == 0 {
                    row.play = entry
                        .mode()
                        .or_else(|| variants.mode())
                        .or_else(|| types.mode())
                        .unwrap_or_default();
                }
                row.files.push(file);
            }
            if !row.files.is_empty() {
                out.insert(MovieKey::new(movie_job, sub), row);
            }
        }
    }
    out
}

// ---- the tests ------------------------------------------------------------------------------

#[test]
fn every_library_is_the_scripts_own_row_by_row() {
    let (Some(art), Some(text)) = (art(), script()) else {
        eprintln!("skipped: no install or no Lua sources");
        return;
    };
    let ships = |stem: &str| art.exists(&format!("animation/{stem}.bob"));
    let libraries = art.movie_libraries();
    assert!(libraries.notes.is_empty(), "{:?}", libraries.notes);
    let tables = tables(&text);
    let mut wrong = Vec::new();
    let (mut compared, mut unread, mut rows_compared) = (0, Vec::new(), 0);
    for (name, table) in &tables {
        let Some(got) = libraries.get(name) else {
            // A library no item of the shipped data names cannot be reached by any figure.
            unread.push(name.as_str());
            continue;
        };
        let want = rows(table, &ships);
        let got: BTreeMap<MovieKey, MovieRow> = got.rows().map(|(k, r)| (k, r.clone())).collect();
        for key in want.keys().chain(got.keys()) {
            if want.get(key) != got.get(key) {
                wrong.push(format!(
                    "{name} {key:?}: the script {:?}, ours {:?}",
                    want.get(key),
                    got.get(key)
                ));
            }
        }
        compared += 1;
        rows_compared += want.len();
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(
        unread,
        ["figure_elf_bow", "figure_npc_dervish", "wing_test"],
        "only these three are named by no item"
    );
    assert_eq!(compared, 97, "every other library of the shipped script");
    eprintln!("{compared} libraries, {rows_compared} rows");
}

/// No library stands in its idle where the script has a row, for any weapon in either hand, any
/// mark of the blow, either shooting style or any load; and every variant of a row is a clip.
#[test]
fn no_blow_shot_or_load_falls_back_to_the_idle_where_a_row_exists() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut wrong = Vec::new();
    let mut blows = 0;
    for (name, library) in art.movie_libraries().iter() {
        let has = |j: u16| library.rows().any(|(k, _)| k == MovieKey::new(j, 0));
        for right in 0..=21 {
            for left in [None, Some(4), Some(7)] {
                for shield in [false, true] {
                    for special in [
                        None,
                        Some(SpecialBlow::Whirlwind),
                        Some(SpecialBlow::Scythe),
                    ] {
                        let blow = Blow {
                            right,
                            left,
                            shield,
                            stab: false,
                            special,
                        };
                        let key = library.blow(&blow);
                        let struck = key
                            .is_some_and(|k| matches!(k.job, job::STRIKE | job::STAB | job::PUNCH));
                        if has(job::STRIKE) && !struck {
                            wrong.push(format!("{name}: {blow:?} plays {key:?}"));
                        }
                        blows += 1;
                    }
                }
            }
        }
        for style in [4, 5, 17] {
            for shot in [job::AIM, job::SHOOT] {
                let key = library.find(shot, style);
                if has(shot) && key.is_none_or(|k| k.job != shot) {
                    wrong.push(format!("{name}: shot {shot}/{style} plays {key:?}"));
                }
            }
        }
        for (key, row) in library.rows() {
            let load = key.job == job::NOTHING && (10..=13).contains(&key.sub);
            if !load && !JOBS.contains(&key.job) {
                continue;
            }
            if library.find(key.job, key.sub) != Some(key) {
                wrong.push(format!("{name}: {key:?} is not found by its own key"));
            }
            if art.row_clips(row).len() != row.files.len() {
                wrong.push(format!("{name}: {key:?} names a clip that does not read"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    eprintln!("{blows} blows");
}

/// The units whose body item names no library of the script. They keep the clips found by name; the
/// original gives such a body its idle and walk alone (`QuickRegister`). Listed so that somebody
/// can look at them. In the shipped data all of them are the tower garrisons and helpers whose body
/// is the invisible triangle, so there is nothing to see.
#[test]
fn the_units_without_a_library_are_the_invisible_ones() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut without: BTreeMap<(String, Vec<String>), Vec<u16>> = BTreeMap::new();
    let mut dressed = 0;
    for unit_id in 1..=4000 {
        let f = Figure {
            unit_id,
            ..Figure::default()
        };
        let Some(recipe) = art.dress(&f, HeroLook::default()) else {
            continue;
        };
        dressed += 1;
        if art.movie_library(&recipe.animset).is_none() {
            without
                .entry((recipe.animset, recipe.meshes))
                .or_default()
                .push(unit_id);
        }
    }
    assert!(dressed > 1000, "{dressed} units dressed");
    for ((animset, meshes), units) in &without {
        eprintln!("no library: animset {animset:?}, body {meshes:?}: units {units:?}");
    }
    let seen: Vec<_> = without
        .keys()
        .filter(|(_, meshes)| meshes.iter().any(|m| m != "system_element_invis"))
        .collect();
    assert!(
        seen.is_empty(),
        "visible figures without a library: {seen:?}"
    );
}

/// A unit as it is dressed, its hands holding weapons of the given types.
fn unit(art: &Art, unit_id: u16, right: u16, left: u16) -> FigureModel {
    let mut f = Figure {
        unit_id,
        ..Figure::default()
    };
    f.melee.kind = right;
    f.ranged.kind = left;
    let recipe = art.dress(&f, HeroLook::default()).unwrap();
    FigureModel::load(art, &recipe).unwrap()
}

/// The finding the lane began with: the wolf, the bear and the boar bite, with both their movies.
#[test]
fn a_wolf_a_bear_and_a_boar_bite_in_two_ways() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    for (unit_id, library, weapon) in [
        (349, "figure_animal_wolf", 20),
        (344, "figure_animal_bear", 19),
        (348, "figure_animal_wildboar_normal", 2),
    ] {
        let model = unit(&art, unit_id, weapon, 0);
        assert_eq!(model.animset(), library);
        let kind = model.blow_kind(false, false, None).unwrap();
        assert_eq!(kind, ClipKind::Movie(MovieKey::new(job::STRIKE, 0)));
        assert_eq!(model.variant_count(kind), 2, "{library}");
        assert_eq!(model.clip(kind).unwrap().0, kind, "{library}: its own clip");
        assert!(!model.clip_looped(kind) && !model.clip_clamped(kind));
    }
}

/// The rows of one figure alone: the dwarf Warrior's whirl, the orc Spearman's wide swing, a
/// second blade, the drummer's drum, the human's crossbow, the elf's bow.
#[test]
fn the_special_figures_play_their_own_rows() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let movie = |j, s| Some(ClipKind::Movie(MovieKey::new(j, s)));
    let warrior = unit(&art, 1237, 5, 0);
    let whirl = warrior.blow_kind(false, false, Some(SpecialBlow::Whirlwind));
    assert_eq!(whirl, movie(job::STRIKE, 106));
    assert_eq!(warrior.clip(whirl.unwrap()).unwrap().0, whirl.unwrap());
    let spearman = unit(&art, 1247, 14, 0);
    let wide = spearman.blow_kind(false, false, Some(SpecialBlow::Scythe));
    assert_eq!(wide, movie(job::STRIKE, 105));
    assert_eq!(spearman.clip(wide.unwrap()).unwrap().0, wide.unwrap());
    let assassin = unit(&art, 428, 4, 3);
    assert_eq!(
        assassin.blow_kind(true, false, None),
        movie(job::STRIKE, 100),
        "the left hand's movie"
    );
    assert_ne!(
        assassin.blow_kind(false, false, None),
        movie(job::STRIKE, 100)
    );
    let drummer = unit(&art, 553, 18, 0);
    let drum = drummer.job_kind(job::MELEE_ABILITY, 0).unwrap();
    assert_eq!(Some(drum), movie(job::MELEE_ABILITY, 0));
    assert!(drummer.clip_looped(drum), "the drum goes on");
    let ranger = unit(&art, 456, 2, 16);
    for second in [false, true] {
        assert_eq!(ranger.shot_kind(true, second), movie(job::AIM, 0));
        assert_eq!(ranger.shot_kind(false, second), movie(job::SHOOT, 0));
    }
    // Loads: the elf holds a log on its shoulder; the dwarf's row has only the front.
    assert_eq!(ranger.job_kind(job::NOTHING, 11), movie(job::NOTHING, 11));
    assert_eq!(ranger.job_kind(job::STOOP, 11), movie(job::STOOP, 11));
    assert_eq!(warrior.job_kind(job::NOTHING, 11), Some(ClipKind::Idle));
    assert_eq!(warrior.job_kind(job::NOTHING, 10), movie(job::NOTHING, 10));
}

/// What the rows add to a figure's model, for the lane's report: the clips and their keys' bytes.
#[test]
fn a_figure_loads_only_the_rows_its_hands_can_reach() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let hero = art.movie_library("figure_hero_male").unwrap();
    let all: usize = hero.rows().map(|(_, r)| r.files.len()).sum();
    let sword = Grip {
        weapon: 4,
        ranged: 0,
        shield: false,
    };
    let reached: usize = hero
        .reachable(sword)
        .iter()
        .filter_map(|k| hero.row(*k))
        .map(|r| r.files.len())
        .sum();
    assert!(reached < all, "{reached} of {all}");
    eprintln!("the hero with a sword: {reached} of its library's {all} clips");
}
