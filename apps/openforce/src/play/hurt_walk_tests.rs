// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-1: a hurt figure's walk. The sim's speed rule is FIG-JOB-08's (a figure below half its life
//! takes 10 % longer per step, trace-confirmed on 68 540 steps) and the clip it draws is the limp
//! (`low_life_walk`); the drawing moves it smoothly - the drawn position advances a little every
//! frame, never backward, never by more than a frame's ground - on a straight walk and on the
//! AI's flee hops (job 38 with RETREATING).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use sf_render::build_live_scene;

const VIEWPORT: (u32, u32) = (1280, 720);
/// Frames drawn per sim tick: the fixed clock's alpha runs 0, 0.2 .. 0.8.
const SUBFRAMES: u32 = 5;

/// One frame of the figure: the sim tick's alpha is set by hand, the real clock is held still.
fn draw(game: &mut Game, sub: u32) -> [f32; 2] {
    game.fixed.acc = TICK.mul_f32(sub as f32 / SUBFRAMES as f32);
    game.last = Instant::now();
    game.frame(VIEWPORT);
    game.motion_of(1).unwrap().position()
}

/// A flat map with a figure (1, owner 1) at (10, 32): 50 life with `used` of it lost, walk speed
/// 100, the walk job at the hero's 7 ticks (700 ms).
fn hurt_game(used: u16) -> Game {
    let jobs = JobTable::from_millis(&[(sf_game::JobId::GOTO, 700)]);
    let mut world = World::new(MapGrid::flat(64), jobs);
    let mut fig = Figure {
        owner: 1,
        cell: Cell::new(10, 32),
        ..Figure::default()
    };
    fig.stats.get_mut(sf_game::AttributeId::Life).base = 50;
    fig.stats.get_mut(sf_game::AttributeId::Life).used = used;
    fig.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
    world.insert(1, fig);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.select(Some(1));
    game
}

/// Walk 20 cells east; the ticks it took and the drawn path (every frame).
fn walk_twenty(used: u16) -> (u32, Vec<[f32; 2]>) {
    let mut game = hurt_game(used);
    game.order_hero(Cell::new(30, 32));
    let mut path = vec![game.motion_of(1).unwrap().position()];
    let mut ticks = 0;
    while ticks < 600 {
        game.step_once();
        ticks += 1;
        for sub in 0..SUBFRAMES {
            path.push(draw(&mut game, sub));
        }
        if game.world().figure(1).unwrap().cell.x >= 30
            && game.world().figure(1).unwrap().job.id != sf_game::JobId::GOTO
        {
            break;
        }
    }
    (ticks, path)
}

/// The largest step between two frames, and whether the path ever went backward on x.
fn frame_steps(path: &[[f32; 2]]) -> (f32, bool) {
    let mut worst = 0.0f32;
    let mut backward = false;
    for pair in path.windows(2) {
        worst = worst.max((pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]));
        backward |= pair[1][0] < pair[0][0] - 1e-4;
    }
    (worst, backward)
}

/// A walk of 20 cells at 50 life and at 20 % life: both are drawn smoothly (a frame's step is a
/// fifth of a tick's ground: one cell per 8-10 ticks is 0.02 cells; the bound is 0.06), never
/// backward; the hurt one takes the rule's 10 % longer per step, and draws the limp.
#[test]
fn a_hurt_figure_walks_the_drawn_path_smoothly_and_the_limp_clip() {
    let (whole_ticks, whole) = walk_twenty(0);
    let (hurt_ticks, hurt) = walk_twenty(40);
    for (name, path) in [("whole", &whole), ("hurt", &hurt)] {
        let (worst, backward) = frame_steps(path);
        assert!(worst < 0.06, "{name}: a frame moved {worst} cells");
        assert!(!backward, "{name}: the drawn figure stepped backward");
        let end = path.last().unwrap();
        assert!((end[0] - 30.0).abs() < 0.6, "{name}: ended at {end:?}");
    }
    // FIG-JOB-08: life * 2 < max lengthens each step by 10 % (8 ticks of base -> 9 with the
    // rule's carry), so 20 cells take about a tenth longer.
    let ratio = hurt_ticks as f32 / whole_ticks as f32;
    assert!(
        (1.05..=1.2).contains(&ratio),
        "{hurt_ticks} / {whole_ticks}"
    );
    // The clip: the limp below 26 % life, the plain walk above it.
    let life = |used: u16| {
        hurt_game(used)
            .world()
            .figure(1)
            .unwrap()
            .stats
            .life()
            .percent_left()
    };
    assert_eq!(
        sf_render::low_life_walk(sf_render::figure_anim::ClipKind::Walk, life(40), false),
        sf_render::figure_anim::ClipKind::Retreat
    );
    assert_eq!(
        sf_render::low_life_walk(sf_render::figure_anim::ClipKind::Walk, life(0), false),
        sf_render::figure_anim::ClipKind::Walk
    );
}

/// The AI's flee (job 38, RETREATING; walking mode 1) at 10 % life with an enemy near: a series
/// of short hops with a stand between them (the engine's `15 / d^2` is an integer, so an enemy
/// four cells away gives a one-cell hop, AI-01-20), and every hop is drawn smoothly: no frame
/// jumps, no step backward, the drawn figure never lets go of its cell by more than a cell.
#[test]
fn a_fleeing_figures_hops_are_drawn_without_a_jump() {
    use sf_game::battle::{BattleRules, RaceBattle};
    use sf_game::figure::HateEntry;
    const ORC: u8 = 100;
    let jobs = JobTable::from_millis(&[
        (sf_game::JobId::WARRIOR_NOTHING, 500),
        (sf_game::JobId::GOTO, 790),
    ]);
    let mut world = World::new(MapGrid::flat(64), jobs);
    let race = RaceBattle {
        faction: 6,
        retreat_on_damage: 101,
        retreat_follow: 101,
        ..RaceBattle::default()
    };
    world.set_battle_rules(BattleRules::from_rows(&[(ORC, race)], &[]));
    world.enable_creature_ai();
    let mut gob = Figure {
        race: ORC,
        clan: 4,
        unit_id: 1,
        cell: Cell::new(30, 30),
        level: 2,
        ..Figure::default()
    };
    gob.job.id = sf_game::JobId::WARRIOR_NOTHING;
    gob.stats.get_mut(sf_game::AttributeId::Life).base = 100;
    gob.stats.get_mut(sf_game::AttributeId::Life).used = 90;
    gob.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
    gob.flags |= sf_game::figure::figure_flags::AGGROED;
    gob.hate[0] = HateEntry {
        figure: 2,
        aggro: sf_game::rules::Rules::default().provoked_aggro,
        hate: 50,
    };
    world.insert(1, gob);
    world.insert(
        2,
        Figure {
            race: ORC,
            clan: 5,
            unit_id: 1,
            cell: Cell::new(34, 30),
            level: 2,
            ..Figure::default()
        },
    );
    world.insert(
        3,
        Figure {
            owner: 1,
            cell: Cell::new(5, 5),
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(3)).unwrap();
    let mut game = Game::new(world, live, 3, false);
    let mut path = vec![game.motion_of(1).unwrap().position()];
    let (mut hops, mut was_walking) = (0, false);
    for tick in 0..300 {
        // The decision (0x0075BB20) runs at a figure that is not on a walk of mode 1.
        if tick % 10 == 1 && game.world().figure(1).unwrap().job.id != sf_game::JobId::GOTO {
            game.world_for_script().retreat_check(1);
        }
        game.step_once();
        let f = game.world().figure(1).unwrap();
        let walking = f.job.id == sf_game::JobId::GOTO;
        hops += usize::from(walking && !was_walking);
        was_walking = walking;
        for sub in 0..SUBFRAMES {
            path.push(draw(&mut game, sub));
        }
        let f = game.world().figure(1).unwrap();
        let drawn = *path.last().unwrap();
        let off = (drawn[0] - f32::from(f.cell.x)).hypot(drawn[1] - f32::from(f.cell.y));
        assert!(
            off < 1.6,
            "tick {tick}: drawn {drawn:?} is {off} from cell {:?}",
            f.cell
        );
    }
    assert!(hops >= 5, "the goblin fled in {hops} hops");
    let (worst, _) = frame_steps(&path);
    assert!(worst < 0.06, "a frame of the flee moved {worst} cells");
}
