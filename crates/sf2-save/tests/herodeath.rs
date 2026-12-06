// SPDX-License-Identifier: GPL-3.0-or-later
//! Lya's death on Iron Fields as the tutorial plays it, headless on the Gold install
//! (`SF2-HEROES-C-*`): the script adds, spawns and kills her
//! (`cs_ironfields_a_02_lyas_corpse.lua`), the script world reads her dead and her corpse under
//! `pl_HumanHeroLya_DEAD`, the game saves and loads with her lying there, the avatar resurrects
//! her and the conditions of the tutorial's next step answer.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::{CastTarget, Command, EntityId, Who, DEFAULT_PLAYER, RESURRECT_SPELL};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_save::campaign::{CampaignGame, Files};
use sf2_script::{Arg, ScriptWorld};

const AVATAR: &str = "pl_HumanAvatar";
const LYA: &str = "pl_HumanHeroLya";
const LYA_DEAD: &str = "pl_HumanHeroLya_DEAD";
const SEED: u64 = 0x5F32_0001;

struct Gold {
    stack: Rc<LayerStack>,
    files: Files,
}

fn gold() -> Option<Gold> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let mount = Rc::new(
        Installs::with_roots(Some(root), None, None)
            .open_campaign(Campaign::ShadowWars)
            .expect("the Gold install mounts"),
    );
    let stack = Rc::new(LayerStack::from_mount(&mount).expect("the Gold layers stack"));
    let files: Files = Rc::new(move |key: &str| mount.read(key).ok());
    Some(Gold { stack, files })
}

fn steps(game: &mut CampaignGame, count: u32) {
    for _ in 0..count {
        assert!(game.step().expect("a step").is_none(), "no travel");
    }
}

fn living(game: &CampaignGame, tag: &str) -> Option<EntityId> {
    game.game().world().living_tagged(tag).next().map(|e| e.id)
}

fn place(game: &CampaignGame, id: EntityId) -> [f32; 2] {
    let p = game.game().world().entity(id).unwrap().position;
    [p[0], p[2]]
}

/// Iron Fields after the opening, Lya added, spawned beside the avatar and killed, as the
/// cutscene `cs_ironfields_a_02_lyas_corpse` does it.
fn lya_dies(gold: &Gold) -> CampaignGame {
    let mut game = CampaignGame::start(
        Campaign::ShadowWars,
        Rc::clone(&gold.stack),
        Rc::clone(&gold.files),
        SEED,
        None,
    )
    .expect("a new campaign");
    steps(&mut game, 600);
    let at = place(&game, living(&game, AVATAR).expect("the avatar"));
    game.script_action(
        "CScriptActionPlayerHeroAdd",
        &[Arg::str(DEFAULT_PLAYER), Arg::Int(9)],
    );
    game.script_action(
        "CScriptActionSpawnHero",
        &[
            Arg::str(DEFAULT_PLAYER),
            Arg::str("HeroLya"),
            Arg::Num(f64::from(at[0]) + 5.0),
            Arg::Num(f64::from(at[1])),
            Arg::Num(0.0),
        ],
    );
    assert!(game.game_mut().figure_alive(LYA));
    steps(&mut game, 20);
    game.script_action("CScriptActionFigureKill", &[Arg::str(LYA)]);
    steps(&mut game, 20);
    game
}

#[test]
fn lya_dies_saves_and_is_resurrected_by_the_avatar() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = lya_dies(&gold);
    assert!(!game.game_mut().figure_alive(LYA), "FigureIsAlive");
    assert!(game.game_mut().figure_exists(LYA_DEAD));
    let world = game.game().world();
    let corpse = world
        .entities_tagged(LYA_DEAD)
        .next()
        .expect("the corpse")
        .id;
    assert!(world.is_corpse(corpse));
    let position = world
        .player_rpg(DEFAULT_PLAYER)
        .unwrap()
        .position_of("HeroLya");
    let who = Who::Hero(position.expect("still in the roster"));
    assert_eq!(world.corpse_of(DEFAULT_PLAYER, who), Some(corpse));
    let sheet = world.sheet(DEFAULT_PLAYER, who).unwrap().clone();
    let clock = world.death_clock(DEFAULT_PLAYER, who).expect("a clock");

    // A save with her lying there loads equal and stays equal.
    let saved = game.save();
    let mut loaded = CampaignGame::load(&saved, Rc::clone(&gold.stack), Rc::clone(&gold.files))
        .expect("the save loads");
    assert_eq!(loaded.hashes(), game.hashes());
    assert_eq!(
        loaded.game().world().death_clock(DEFAULT_PLAYER, who),
        Some(clock)
    );
    assert!(loaded.game().world().is_corpse(corpse));

    // The avatar's Resurrect button.
    let mut back = Vec::new();
    for g in [&mut game, &mut loaded] {
        let avatar = living(g, AVATAR).expect("the avatar");
        assert_eq!(g.game().world().can_resurrect(avatar, corpse), Ok(()));
        g.game_mut().world_mut().push_command(Command::Cast {
            caster: avatar,
            spell: RESURRECT_SPELL,
            target: CastTarget::Figure(corpse),
        });
        let mut alive = None;
        for _ in 0..400 {
            steps(g, 1);
            alive = living(g, LYA);
            if alive.is_some() {
                break;
            }
        }
        back.push(alive.expect("Lya is back"));
    }
    assert_eq!(back[0], back[1]);
    assert_eq!(game.hashes(), loaded.hashes());
    assert!(game.game_mut().figure_alive(LYA), "tutorial Block11");
    assert!(!game.game_mut().figure_exists(LYA_DEAD));
    let world = game.game().world();
    assert_eq!(world.sheet(DEFAULT_PLAYER, who), Some(&sheet));
    assert_eq!(world.skull_ends(DEFAULT_PLAYER, who), None);

    // Tutorial Block12: the avatar walks to her, within 3 of her.
    let lya = back[0];
    let avatar = living(&game, AVATAR).unwrap();
    let target = place(&game, lya);
    game.game_mut().world_mut().push_command(Command::Goto {
        entity: avatar,
        target,
    });
    let mut closest = f32::MAX;
    for _ in 0..150 {
        steps(&mut game, 1);
        let (a, b) = (place(&game, avatar), place(&game, lya));
        closest = closest.min((a[0] - b[0]).hypot(a[1] - b[1]));
    }
    assert!(closest <= 3.0, "{closest}");
}

#[test]
fn a_skull_left_to_fill_reports_the_game_over_to_the_scripts_side() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = lya_dies(&gold);
    assert!(game.game().staging().game_over.is_empty());
    steps(&mut game, 1_850);
    assert!(game.game().world().party_fallen(DEFAULT_PLAYER));
    let reports = &game.game().staging().game_over;
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].player, DEFAULT_PLAYER);
}
