// SPDX-License-Identifier: GPL-3.0-or-later
//! Every worker library plays the economy movies its own `CreateMovieLib` registers
//! (`object/object_figure_init.lua`): the dark elf slave's `workstonemasonhut`, `worksmeltingworks`,
//! `workfoodstore`, `workonyxtower`, `pickmushroom` and `workbreeder` (no `work_` underscore, no
//! `harvest`), the dwarf's `work_swinefarm`, the troll's `work_clubmaker`, the orc's
//! `work_shamanhut` and `work_boarbreeding`. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Figure;
use sf_render::figure_anim::ClipKind;
use sf_render::{Art, FigureModel, HeroLook};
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
    let body = f.race;
    sf_game::rts::workers::dress_worker(&mut f, body, false);
    let recipe = art.dress(&f, HeroLook::default()).unwrap();
    FigureModel::load(art, &recipe).unwrap().clip_kinds()
}

#[test]
fn each_worker_library_plays_its_own_job_movies() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let want: [(u8, &[u16]); 4] = [
        (6, &[5, 48, 57, 63, 90, 135]),
        (2, &[135]),
        (4, &[120]),
        (5, &[63, 135]),
    ];
    for (race, jobs) in want {
        let kinds = worker_kinds(&art, race);
        for job in jobs {
            assert!(
                kinds.contains(&ClipKind::Work(*job)),
                "race {race} has no movie for job {job}: {kinds:?}"
            );
        }
    }
}
