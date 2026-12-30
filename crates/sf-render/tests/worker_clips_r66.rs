// SPDX-License-Identifier: GPL-3.0-or-later
//! Every worker library plays **exactly** the economy movies its own `CreateMovieLib` registers
//! and no others (`object/object_figure_init.lua`, RACE-01-40): the dark elf slave's
//! `workstonemasonhut`, `worksmeltingworks`, `workfoodstore`, `workonyxtower`, `pickmushroom` and
//! `workbreeder` (no `work_` underscore, no `harvest`), the dwarf's `work_swinefarm`, the troll's
//! `work_clubmaker`, the orc's `work_shamanhut` and `work_boarbreeding`, and - the owner's report -
//! the orc fisher's `work_smeltingworks` for job 98 where no orc `fish` movie ships.
//!
//! The expected set is `figure_anim::WORK_MOVIES`, which `tests/work_clips_race.rs` checks row for
//! row against the Lua. Here the dressed model must **ship** every one of those rows and **only**
//! those: a Work clip the library registers no row for would draw another race's movie (or the
//! idle) where the engine plays the idle. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Figure;
use sf_render::figure_anim::{self, ClipKind};
use sf_render::{Art, FigureModel, HeroLook};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn worker_kinds(art: &Art, race: u8) -> Vec<ClipKind> {
    let mut f = Figure {
        race,
        ..Figure::default()
    };
    f.job.task = 3;
    sf_game::rts::workers::dress_worker(&mut f, sf_game::rts::workers::worker_body(race), false);
    let recipe = art.dress(&f, HeroLook::default()).unwrap();
    FigureModel::load(art, &recipe).unwrap().clip_kinds()
}

/// The six worker races and the figure library their employed body dresses from.
const RACES: [(u8, &str); 6] = [
    (1, "figure_human"),
    (2, "figure_dwarf"),
    (3, "figure_elf"),
    (4, "figure_troll"),
    (5, "figure_orc"),
    (6, "figure_darkelf_worker"),
];

#[test]
fn each_worker_library_plays_its_own_job_movies() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut checked = 0usize;
    for (race, library) in RACES {
        let kinds = worker_kinds(&art, race);
        let shipped: BTreeSet<u16> = kinds
            .iter()
            .filter_map(|k| match k {
                ClipKind::Work(job) => Some(*job),
                _ => None,
            })
            .collect();
        let registered: BTreeSet<u16> = figure_anim::WORK_MOVIES
            .iter()
            .filter(|m| m.library == library)
            .map(|m| m.job)
            .collect();
        let missing: Vec<u16> = registered.difference(&shipped).copied().collect();
        assert!(
            missing.is_empty(),
            "race {race} ({library}) does not ship its registered job movie(s) {missing:?}"
        );
        let extra: Vec<u16> = shipped.difference(&registered).copied().collect();
        assert!(
            extra.is_empty(),
            "race {race} ({library}) plays job movie(s) {extra:?} its library registers no row for"
        );
        checked += registered.len();
    }
    eprintln!(
        "worker economy movies checked: {checked} over {} libraries",
        RACES.len()
    );
}
