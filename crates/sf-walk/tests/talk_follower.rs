// SPDX-License-Identifier: GPL-3.0-or-later
//! Talking to a following NPC (Sandor, npc 2867, `P63\n2867.lua`: `Follow{Target = Avatar}` while
//! `SandorMustFollowAvatar`). The order is the one the app's click sends (`Command::Issue` with
//! `Order::Talk`); the shipped scripts run on Greyfell's own map.
//!
//! The engine's talk validator (0x0069A020, DIALOG-01-27) refuses a target whose job is not in the
//! idle class (0x006E3940) or the plain walk (38): a follower still walking after the avatar
//! (job 139, WalkToMaster) cannot be talked to, and ours refuses the same. A follower that has
//! caught up stands idle and takes the order, so a player's click opens the dialog within a few
//! seconds; this test clicks every 10 ticks as a player would.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_game::figure::figure_flags;
use sf_game::orders::{Order, OrderMode};
use sf_game::Cell;
use sf_walk::{Catalogs, MapRun, StartConfig};

fn catalogs() -> Option<Catalogs> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?);
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty())?);
    if !install.join("pak").is_dir() || !corpus.is_dir() {
        return None;
    }
    Catalogs::load(&install, &corpus).ok()
}

#[test]
fn a_talk_order_on_following_sandor_opens_his_dialog() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: no install");
        return;
    };
    let map = cat.map_of(63).expect("Greyfell's map");
    let (mut world, doc) = cat.build_world(&map).expect("the world");
    let avatar = cat.place_new_avatar(&mut world, &doc).expect("avatar");
    let mut run = MapRun::start(
        &cat,
        map,
        world,
        avatar,
        None,
        StartConfig {
            assists: sf_walk::Assists::default(),
            chests: Vec::new(),
            honest: false,
        },
    )
    .expect("start");
    for _ in 0..40 {
        run.tick();
    }
    let sandor = run.world.find_npc(2867).expect("Sandor stands on the map");
    let avatar = run.avatar;
    // The scripts' own flag makes him follow; he is brought to the avatar's side (the walk across
    // the map is a different question) and left to settle behind it.
    run.api.set_global_flag("gfSandorMustFollowAvatar", true);
    let here = run.world.figure(avatar).unwrap().cell;
    {
        let s = run.world.figure_mut(sandor).unwrap();
        s.cell = Cell::new(here.x + 3, here.y);
        s.destination = s.cell;
    }
    run.world.start_idle(sandor);
    let mut jobs = Vec::new();
    let mut opened = None;
    for n in 1..=600u32 {
        run.tick();
        if n % 10 == 0 {
            let s = run.world.figure(sandor).unwrap();
            jobs.push(s.job.id.0);
            if run
                .world
                .issue(avatar, Order::Talk { npc: sandor }, OrderMode::Now)
                && opened.is_none()
            {
                // accepted: the avatar walks up and the dialog follows
            }
        }
        let talking = run
            .world
            .figure(avatar)
            .is_some_and(|f| f.has_flag(figure_flags::IS_TALKING))
            || run
                .world
                .figure(sandor)
                .is_some_and(|f| f.has_flag(figure_flags::IS_TALKING));
        if talking && opened.is_none() {
            opened = Some(n);
            break;
        }
    }
    println!("Sandor's jobs while following: {jobs:?}; dialog opened at {opened:?}");
    assert!(
        opened.is_some(),
        "a click on following Sandor opens his dialog within 600 ticks (his jobs: {jobs:?})"
    );
}
