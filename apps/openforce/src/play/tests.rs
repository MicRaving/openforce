// SPDX-License-Identifier: GPL-3.0-or-later
//! The play tests: the fixed step, the mouse and camera replays and the renders.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::play::ctrlgroups::GroupKeyEffect;
use sf_render::build_live_scene;

#[test]
fn the_fixed_step_runs_whole_ticks_and_keeps_the_rest() {
    // At speed 1 (`advance_scaled`): the process-wide speeds are other tests' to set.
    let mut f = FixedStep::new(TICK, MAX_LAG);
    assert_eq!(f.advance_scaled(Duration::from_millis(60), 1.0, 1.0), 0);
    assert!((f.alpha() - 0.6).abs() < 1e-4);
    assert_eq!(f.advance_scaled(Duration::from_millis(60), 1.0, 1.0), 1);
    assert!((f.alpha() - 0.2).abs() < 1e-4);
    assert_eq!(f.advance_scaled(Duration::from_millis(200), 1.0, 1.0), 2);
    assert!((f.alpha() - 0.2).abs() < 1e-4, "{}", f.alpha());
}

#[test]
fn a_stall_is_clamped_to_the_lag_limit() {
    let mut f = FixedStep::new(TICK, MAX_LAG);
    assert_eq!(f.advance_scaled(Duration::from_secs(30), 1.0, 1.0), 2);
    assert!(f.alpha() < 1.0);
}

/// SLOT-BODY: a new owner of a slot (another unit, a shape change) gets a node that is not in
/// the renderer's scene until the hand-over. Between the change and the hand-over the live scene
/// holds no body for that slot - not the last owner's mesh from a reused node, nor the bind pose
/// of a new mesh - it is neither drawn, picked nor hovered, while other figures stay visible.
#[test]
fn a_figure_that_takes_a_slot_stays_hidden_until_the_scene_is_handed_over() {
    use sf_game::Cell;
    let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(10, 10),
            ..Figure::default()
        },
    );
    world.insert(
        2,
        Figure {
            owner: 5,
            unit_id: 349,
            cell: Cell::new(12, 10),
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    let hero_node = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 1)
        .unwrap()
        .node;
    let old_node = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 2)
        .unwrap()
        .node;
    // The slot's owner vanishes and another unit takes the same slot (the renderer's scene still
    // holds the old node and mesh).
    game.world.insert(
        2,
        Figure {
            owner: 6,
            unit_id: 344,
            cell: Cell::new(14, 10),
            ..Figure::default()
        },
    );
    game.sync_figures_within(std::time::Duration::MAX);
    let hidden = sf_render::hidden_transform();
    assert!(
        !game.live.figures.iter().any(|f| f.index == 2),
        "a new owner is staged, not in the drawn list"
    );
    assert!(
        !game.drawn(2, game.world.figure(2).unwrap()),
        "a hidden figure is not drawn, picked or hovered"
    );
    // The pick and the hover walk the drawn figures: the hidden new owner at its spawn cell is
    // neither under the cursor nor hovered.
    game.frame(VIEWPORT);
    if let Some(at) = game.screen_of(2, VIEWPORT) {
        assert_ne!(
            game.figure_under(at, VIEWPORT),
            Some(2),
            "the hidden new owner is not picked at its cell"
        );
        game.cursor = Some(at);
        assert_ne!(
            game.hover_target(VIEWPORT),
            Some(2),
            "the hidden new owner is not hovered at its cell"
        );
    }
    for _ in 0..4 {
        let frame = game.frame(VIEWPORT);
        assert_eq!(
            frame.transforms[old_node], hidden,
            "the taken slot draws nothing before the scene hand-over"
        );
        assert_ne!(
            frame.transforms[hero_node], hidden,
            "the other figures stay drawn (no flicker)"
        );
    }
    // The hand-over ships the new node and mesh: the figure enters the drawn list visible.
    game.world.tick += 6;
    let scene = game.take_scene_growth().expect("the scene hand-over");
    assert!(scene.nodes.len() >= 3);
    assert!(game.live.figures.iter().any(|f| f.index == 2));
    assert!(game.drawn(2, game.world.figure(2).unwrap()));
    let node = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 2)
        .unwrap()
        .node;
    let frame = game.frame(VIEWPORT);
    assert_ne!(
        frame.transforms[node], hidden,
        "the new owner draws once the renderer has its node"
    );
    assert_ne!(frame.transforms[hero_node], hidden);
}

/// A figure of the same unit whose outfit changes keeps its old body (node, mesh, model), posed
/// and moving, until the hand-over: it never leaves the drawn list and the staged replacement
/// cannot take its node or mesh (SLOT-BODY). A shape change (another unit id on a living figure)
/// hides the old body at once like a new owner.
#[test]
fn an_outfit_change_keeps_the_old_body_until_the_hand_over() {
    use sf_game::Cell;
    let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            unit_id: 475,
            cell: Cell::new(10, 10),
            ..Figure::default()
        },
    );
    world.insert(
        2,
        Figure {
            owner: 5,
            unit_id: 349,
            cell: Cell::new(12, 10),
            ..Figure::default()
        },
    );
    world.insert(
        3,
        Figure {
            owner: 1,
            unit_id: 475,
            cell: Cell::new(10, 12),
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    let before = *game.live.figures.iter().find(|f| f.index == 1).unwrap();
    let second_before = *game.live.figures.iter().find(|f| f.index == 2).unwrap();
    let third_before = *game.live.figures.iter().find(|f| f.index == 3).unwrap();
    // Slot 2 takes a new owner and slot 1 a new chest item, in the same tick.
    game.world.insert(
        2,
        Figure {
            owner: 6,
            unit_id: 344,
            cell: Cell::new(14, 10),
            ..Figure::default()
        },
    );
    if let Some(f) = game.world.figure_mut(1) {
        f.equipment[2] = 385;
    }
    game.sync_figures_within(std::time::Duration::MAX);
    let hidden = sf_render::hidden_transform();
    // The redressed figure is the same drawn body, visible, before the hand-over.
    assert!(game.drawn(1, game.world.figure(1).unwrap()));
    let old = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 1)
        .copied()
        .expect("the old body stays in the drawn list");
    assert_eq!(
        (old.node, old.mesh, old.model),
        (before.node, before.mesh, before.model),
        "the old body keeps its own node, mesh and model"
    );
    assert!(game.live.has_pending_figure(1));
    assert!(game.live.has_pending_figure(2));
    // The other slot's staged figure did not take the kept node or mesh.
    assert!(
        !game.live.figures.iter().any(|f| f.index == 2),
        "the new owner of slot 2 is still hidden"
    );
    for _ in 0..4 {
        let frame = game.frame(VIEWPORT);
        assert_ne!(
            frame.transforms[before.node], hidden,
            "the old outfit body is drawn every frame before the hand-over"
        );
        assert_ne!(
            frame.transforms[third_before.node], hidden,
            "the other figures stay drawn (no flicker)"
        );
        assert_eq!(
            frame.transforms[second_before.node], hidden,
            "a new owner's old body is hidden at once"
        );
    }
    // The hand-over swaps the outfit body and the new owner in, no empty frame after it.
    game.world.tick += 6;
    let _ = game.take_scene_growth().expect("the scene hand-over");
    let now = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 1)
        .copied()
        .expect("the new outfit body");
    assert_ne!(now.node, before.node, "the replacement has its own node");
    assert!(game.live.figures.iter().any(|f| f.index == 2));
    assert!(game.drawn(1, game.world.figure(1).unwrap()));
    assert!(game.drawn(2, game.world.figure(2).unwrap()));
    let frame = game.frame(VIEWPORT);
    assert_ne!(frame.transforms[now.node], hidden);
    // A shape change on a living figure (another unit id) hides it until the hand-over.
    let old_hero = now;
    if let Some(f) = game.world.figure_mut(1) {
        f.unit_id = 454;
    }
    game.sync_figures_within(std::time::Duration::MAX);
    assert!(
        !game.drawn(1, game.world.figure(1).unwrap()),
        "the old shape is hidden at once"
    );
    assert!(game.live.has_pending_figure(1));
    let frame = game.frame(VIEWPORT);
    assert_eq!(
        frame.transforms[old_hero.node], hidden,
        "the old shape draws nothing until the hand-over"
    );
    game.world.tick += 6;
    let _ = game.take_scene_growth().expect("the scene hand-over");
    let changed = game
        .live
        .figures
        .iter()
        .find(|f| f.index == 1)
        .copied()
        .expect("the changed shape");
    assert!(game.drawn(1, game.world.figure(1).unwrap()));
    let frame = game.frame(VIEWPORT);
    assert_ne!(
        frame.transforms[changed.node], hidden,
        "the changed shape draws once the renderer has its node"
    );
}

/// The developer's live view (`play --map`, `play::run`) attaches no script host and builds no
/// HUD: the map's startup scripts never run and nothing of the game's interface is drawn. The
/// full game's start (`--start-map`, the shell) attaches both (`shell/loading.rs`), so this is
/// the difference the editor's Play moved from.
#[test]
fn the_live_view_has_no_script_host_and_no_hud() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let game = Game::new(world, live, hero, false);
    assert!(
        game.script().is_none(),
        "play --map attaches no script host"
    );
    assert!(game.ui().is_none(), "play --map builds no HUD");
}

#[test]
fn a_bind_point_teleports_on_its_map_or_asks_for_the_change() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.platform = 63;
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    world.add_bind_point(sf_game::BindPoint::at(63, Cell::new(20, 20)));
    world.add_bind_point(sf_game::BindPoint::at(1, Cell::new(30, 30)));
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    // A point of this map: the local teleport (0xFF8) moves the avatar.
    game.travel_to_bind_point(63, 20, 20);
    assert_eq!(game.world().figure(hero).unwrap().cell, Cell::new(20, 20));
    assert!(game.take_bind_travel().is_none());
    // The teleport leaves the active bind point alone (0xFF8).
    game.world_for_script()
        .set_active_bind_point_for(1, sf_game::BindPoint::at(63, Cell::new(20, 20)));
    assert_eq!(game.world().active_bind_point().unwrap().platform, 63);
    // A point of another map: the shell gets the request, the avatar stays.
    game.travel_to_bind_point(1, 30, 30);
    assert_eq!(game.world().figure(hero).unwrap().cell, Cell::new(20, 20));
    assert_eq!(
        game.take_bind_travel(),
        Some(sf_game::BindPoint::at(1, Cell::new(30, 30)))
    );
    // The journey makes its point the active one (0x0062C140).
    assert_eq!(
        game.world().active_bind_point(),
        Some(sf_game::BindPoint::at(1, Cell::new(30, 30)))
    );
    // An entry that is not in the list is ignored (0x1FBA).
    game.travel_to_bind_point(63, 1, 1);
    assert_eq!(game.world().figure(hero).unwrap().cell, Cell::new(20, 20));
    assert!(game.take_bind_travel().is_none());
}

/// CUTSCENE-01-06: a script camera looks at a figure's ground position (the cell x 1.4 and the
/// terrain height), not at the sub-cell point the walking curve draws. A speaker that is not
/// drawn yet (a scene at load, a spawned figure) still gives the flight its target.
#[test]
fn a_cutscene_anchor_is_the_figures_cell_on_the_ground() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let game = Game::new(world, live, hero, false);
    let anchor = game.anchor(0).unwrap();
    let cell = 10.0 * f64::from(sf_render::std_camera::CELL_SIZE);
    assert!(
        (anchor[0] - cell).abs() < 1e-4
            && (anchor[1] - cell).abs() < 1e-4
            && anchor[2].abs() < 1e-4,
        "the avatar's cell on the flat ground: {anchor:?}"
    );
    assert!(game.anchor(12345).is_none(), "an npc that is not there");
}

/// SCRIPT-02-06: the scene draws the world's map-object table, not a second copy of the map's
/// `0x1D`/`0x23`/`0x1E` records. A script's object therefore is what the renderer places.
#[test]
fn the_scene_placements_follow_the_worlds_map_objects() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let gate = Cell::new(5, 6);
    assert!(world.map_objects.set(gate, 803, 90, false, false));
    let placements = render_placements(&world);
    assert!(
        placements.iter().any(|p| {
            p.kind == sf_render::objects::PlacedKind::Object(803) && p.cell == gate && p.angle == 90
        }),
        "{placements:?}"
    );
}

#[test]
fn a_cell_argument_is_x_comma_y() {
    assert_eq!(parse_cell("69, 265", "hero").unwrap(), Cell::new(69, 265));
    assert!(parse_cell("69", "hero").is_err());
    assert!(parse_cell("a,b", "hero").is_err());
}

fn greyfell() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let path = root.join("map/campaign/000_Greyfell.map");
    path.is_file().then_some(path)
}

/// F6 (pt-bow): a campaign map's initial bind point is its **first bindstone object** in chunk
/// `0x1E` order (`AppMenu::StartGame` 0x00599040 -> 0x00969B31, the filter 0x00969860 tests for
/// `0x301`; CAMPAIGN-01-B3), not the first chunk-`0x37` start point. On Mirraw Thur the two
/// differ: the first start point is (34,431), the first bindstone (47,66), the stone the campaign
/// opens beside. A death with no claimed stone returns to it (CAMPAIGN-01-16).
#[test]
fn a_campaign_map_binds_its_player_to_the_first_bindstone() {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let map = root.join("map/campaign2/P101_Mirraw_Thur.map");
    if !map.is_file() {
        eprintln!("skipped: no corpus");
        return;
    }
    let Some(install) = find_install(&map, None) else {
        eprintln!("skipped: no install");
        return;
    };
    let loaded = load_world(&map, Some(&install)).unwrap();
    let mut world = loaded.world;
    let stones: Vec<Cell> = world
        .bind_points_of(1)
        .iter()
        .filter(|p| p.platform == 101)
        .map(|p| p.cell())
        .collect();
    assert_eq!(stones, vec![Cell::new(47, 66)], "the initial bind point");
    assert_eq!(world.map_start, Some(Cell::new(47, 66)));
    // The avatar dies on the road start and enters the start bindstone (47,66): it waits there
    // (CAMPAIGN-01-16c) and steps out beside that stone, not 400 cells away at (34,431).
    let hero = choose_hero(&mut world, None, Some(Cell::new(37, 54)), loaded.avatar).unwrap();
    world.deal_damage(0, hero, 0x7FFF);
    assert!(world.request_respawn(1));
    world.step(&mut sf_game::GridPlanner);
    let (_, stone) = world
        .avatar_waits_in(1)
        .expect("the dead avatar waits inside the start bindstone");
    assert_eq!(
        stone,
        Cell::new(47, 66),
        "the avatar entered the start bindstone, not the road start"
    );
    assert!(!world
        .figure(hero)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::DEAD));
    for _ in 0..600 {
        world.monument_pass();
    }
    let f = world.figure(hero).unwrap();
    assert!(!f.has_flag(
        sf_game::figure::figure_flags::DEAD | sf_game::figure::figure_flags::RESERVED_ONLY
    ));
    let cell = f.cell;
    assert!(
        cell.x.abs_diff(47) <= 10 && cell.y.abs_diff(66) <= 10,
        "the avatar came back at {cell:?}, not beside the start bindstone (47,66)"
    );
}

/// The whole non-window path on the real map: footprints, job table, placements, a hero, a
/// click's walk order, stepping, and the interpolated position moving.
#[test]
fn the_hero_walks_across_greyfell() {
    let Some(map) = greyfell() else {
        eprintln!("skipped: no corpus");
        return;
    };
    let Some(install) = find_install(&map, None) else {
        eprintln!("skipped: no install");
        return;
    };
    let loaded = load_world(&map, Some(&install)).unwrap();
    assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    assert!(loaded.placed > 50, "{}", loaded.placed);
    let mut world = loaded.world;
    let start = Cell::new(69, 265);
    let hero = choose_hero(&mut world, None, Some(start), loaded.avatar).unwrap();
    assert_eq!(world.figure(hero).unwrap().stats.walk_speed.max(), 100);
    assert_eq!(world.figure(hero).unwrap().stats.mana.max(), 40);
    let live = build_live_scene(&world, Some(hero)).unwrap();
    assert!(live.figures.iter().any(|f| f.index == hero));
    let mut game = Game::new(world, live, hero, false);

    // A click on the ground: pick the centre pixel, then order the walk to that cell.
    let view = game.view;
    let target = pick_terrain(&view, &game.live.heights, 640.0, 360.0, 1280, 720).unwrap();
    let target = Cell::new(target.0, target.1);
    assert!(target.x.abs_diff(start.x) <= 12 && target.y.abs_diff(start.y) <= 12);
    let goal = Cell::new(start.x + 6, start.y);
    game.order_hero(goal);
    let mut seen_cells = BTreeSet::new();
    for _ in 0..200 {
        game.step_once();
        seen_cells.insert(game.world().figure(hero).unwrap().cell);
    }
    let end = game.world().figure(hero).unwrap().cell;
    assert_ne!(end, start, "the hero moved");
    assert!(seen_cells.len() > 2, "{seen_cells:?}");
    assert!(
        end.x.abs_diff(goal.x) <= 1 && end.y.abs_diff(goal.y) <= 1,
        "{end:?}"
    );
}

// ---- the mouse and the camera, replayed as window events (INPUT-01, CAM-01) ----------------

const VIEWPORT: (u32, u32) = (1280, 720);
const CENTRE: (f32, f32) = (640.0, 360.0);

/// A game on flat ground with the hero (figure 1, owner 1) at cell (32, 32), no HUD. The hero is
/// selected, as the live game selects it at the map start (INPUT-01-22) — a right click orders the
/// selection, not a fallback.
fn drill() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = Figure {
        owner: 1,
        cell: Cell::new(32, 32),
        ..Figure::default()
    };
    world.insert(1, hero);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.select(Some(1));
    game
}

fn send(game: &mut Game, event: LiveEvent) {
    game.event(event, VIEWPORT);
}

fn at(game: &mut Game, (x, y): (f32, f32)) {
    send(game, LiveEvent::Cursor { x, y });
}

fn button(game: &mut Game, button: LiveButton, pressed: bool) {
    send(game, LiveEvent::Button { button, pressed });
}

fn click(game: &mut Game, which: LiveButton) {
    button(game, which, true);
    button(game, which, false);
}

fn ordered_walk(game: &Game) -> bool {
    game.world().figure(1).unwrap().next_job.id == sf_game::JobId::GOTO
}

#[test]
fn the_right_button_orders_the_hero_and_the_left_button_does_not() {
    let mut game = drill();
    at(&mut game, CENTRE);
    click(&mut game, LiveButton::Left);
    assert!(!ordered_walk(&game), "a left click only selects");
    click(&mut game, LiveButton::Right);
    assert!(ordered_walk(&game), "a right click walks");
    let to = game.world().figure(1).unwrap().next_job.walk_to;
    assert!(to.0.abs_diff(32) <= 3 && to.1.abs_diff(32) <= 3, "{to:?}");
}

#[test]
fn a_left_click_selects_the_figure_under_the_cursor_and_empty_ground_clears_it() {
    let mut game = drill();
    let hero_at = game
        .view
        .project(
            sf_render::math::Vec3::new(32.0 * 1.4, 32.0 * 1.4, BODY_HEIGHT),
            VIEWPORT.0,
            VIEWPORT.1,
        )
        .unwrap();
    at(&mut game, hero_at);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.selected(), Some(1));
    at(&mut game, (100.0, 600.0));
    click(&mut game, LiveButton::Left);
    assert_eq!(game.selected(), None);
    assert!(!ordered_walk(&game));
}

/// The drill with a second own figure (2) at (34, 32) and an enemy (3) at (33, 34).
fn drill_group() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    for (slot, owner, cell) in [
        (1u16, 1u16, Cell::new(32, 32)),
        (2, 1, Cell::new(34, 32)),
        (3, 0, Cell::new(33, 34)),
    ] {
        world.insert(
            slot,
            Figure {
                owner,
                cell,
                ..Figure::default()
            },
        );
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    Game::new(world, live, 1, false)
}

fn body(game: &Game, slot: u16) -> (f32, f32) {
    game.screen_of(slot, VIEWPORT).unwrap()
}

/// The screen point of the centre of ground cell `cell` (a projection of its ground position),
/// checked to pick that cell back.
fn ground(game: &Game, cell: Cell) -> (f32, f32) {
    let px = game
        .view
        .project(
            sf_render::math::Vec3::new(f32::from(cell.x) * 1.4, f32::from(cell.y) * 1.4, 0.0),
            VIEWPORT.0,
            VIEWPORT.1,
        )
        .unwrap();
    let picked = game.cell_under(px, VIEWPORT).unwrap();
    assert_eq!(picked, cell, "the pixel picks its own cell");
    px
}

/// The area heal (line 38, job 38, `CastType2` 5, SPELL-01-T2 "Healing Area"): every friend of
/// the caster within `Params[0]` cells of the position is healed by the power of `Params[1]`
/// (`(charisma + 15) * P1 * 2 / 100`), with no resist roll - the ground aim decides. The radius
/// is the fixture's (7 cells) so the clicked cell is well clear of the friend on screen.
fn install_area_heal(world: &mut World) {
    use sf_game::spells::{relation, school, LineRow, SpellRow};
    world.handlers.spells.insert_row(SpellRow {
        id: AREA_HEAL,
        line: 38,
        mana: 20,
        cast_ms: 1000,
        recast_ms: 2000,
        min_range: 0,
        max_range: 15,
        relation: relation::FRIEND,
        target_kind: 5,
        params: [7, 15, 0, 0, 0, 0, 0, 0, 0, 0],
        ..SpellRow::default()
    });
    world.handlers.spells.insert_line(LineRow {
        id: 38,
        school: school::FIRE,
        ..LineRow::default()
    });
}

/// Spell 1902 stands in for the line-38 row (the install's own id of an area heal is not needed
/// here; the row above states the rule).
const AREA_HEAL: u16 = 1902;

/// The drill with a hurt friend (2) of the avatar at (34, 32) and the avatar at (32, 32) with the
/// area heal in bar slot 0.
fn area_heal_game() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let mut hero = Figure {
        owner: 1,
        cell: Cell::new(32, 32),
        ..Figure::default()
    };
    hero.stats.mana.base = 100;
    hero.stats.charisma.base = 40;
    world.insert(1, hero);
    let mut friend = Figure {
        owner: 1,
        cell: Cell::new(34, 32),
        ..Figure::default()
    };
    friend.stats.life.base = 60;
    friend.stats.life.used = 40;
    world.insert(2, friend);
    install_area_heal(&mut world);
    world.set_spellbook(1, vec![AREA_HEAL]);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.select(Some(1));
    game
}

#[test]
fn a_position_spell_is_cast_at_the_ground_cell_under_the_click() {
    // SPELL-01-31: the engine's cast tool takes the grid cell under the mouse for a
    // `CastType2` 4/5 spell (0x00A369C0's ground arm, 0x009A0840 -> 0x00A364F0 with target id 0),
    // not a figure: a click on empty ground beside a friend orders the cast at that cell.
    let mut game = area_heal_game();
    game.arm_spell(0);
    assert_eq!(
        game.armed_spell(),
        Some(AREA_HEAL),
        "the ground spell picks its cell"
    );
    // The click lands on ground six cells right of the friend, so no figure is picked: the
    // ground arm of the tool is the one that answers.
    let px = ground(&game, Cell::new(40, 32));
    assert_eq!(game.figure_under(px, VIEWPORT), None, "empty ground");
    at(&mut game, px);
    let _ = heard(&mut game);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.armed_spell(), None, "the click cast it");
    game.step_once();
    assert!(
        heard(&mut game).is_empty(),
        "an accepted cast has no sample of its own, and it is no walk (SOUND-01-56)"
    );
    // The first tick runs the cast order's walk step: the position is in range, so job 103 takes
    // the order with its cell (SPELL-01-05).
    let job = game.world().figure(1).unwrap().job;
    assert_eq!(job.target.kind, 4, "the order's target kind is a position");
    assert_eq!(
        (job.target.x, job.target.y),
        (40, 32),
        "the order carries the clicked cell"
    );
    assert_eq!(job.action_sub, AREA_HEAL, "the order names the spell");
    for _ in 0..60 {
        game.step_once();
    }
    let friend = game.world().figure(2).unwrap();
    assert!(
        friend.stats.life.current() > 20,
        "the friend within the area was healed: {}",
        friend.stats.life.current()
    );
    assert_eq!(
        game.world().figure(1).unwrap().stats.mana.current(),
        80,
        "the cast paid its 20 mana"
    );
}

/// SOUND-01-56: a cast on the ground the test refuses is answered once, by the command's answer
/// (0x00A364F0 plays 0x140), and with nothing at the click.
#[test]
fn a_refused_cast_on_the_ground_is_answered_once() {
    let mut game = area_heal_game();
    game.arm_spell(0);
    // No mana: the cast test refuses.
    let stats = &mut game.world_for_script().figure_mut(1).unwrap().stats;
    stats.mana.used = stats.mana.max();
    let _ = heard(&mut game);
    let _ = game.cast_at_ground(Cell::new(40, 32));
    // A single-player `queue` applies the order and absorbs its answer at once: the refused
    // command's answer is the one sample (0x00A364F0 plays 0x140 once; the tool's click is no
    // walk click, SOUND-01-56).
    assert_eq!(
        heard(&mut game),
        [sf_sound::UiCue::CastSpellFailed],
        "the command's answer once, no walk click"
    );
    game.step_once();
    assert!(heard(&mut game).is_empty(), "once");
}

#[test]
fn a_figure_spell_keeps_the_tool_on_empty_ground() {
    // The figure arm of the engine's tool orders nothing on empty ground (0x00A37AD0 needs a
    // figure of the row's kind under the pointer); the tool stays armed.
    let mut game = drill();
    game.world_for_script().handlers.spells.insert_row({
        use sf_game::spells::SpellRow;
        SpellRow {
            id: 14,
            line: 18,
            ..SpellRow::pain()
        }
    });
    game.world_for_script().set_spellbook(1, vec![14]);
    game.arm_spell(0);
    assert_eq!(game.armed_spell(), Some(14), "a bolt picks a figure");
    let px = ground(&game, Cell::new(36, 33));
    at(&mut game, px);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.armed_spell(), Some(14), "empty ground orders nothing");
    game.step_once();
    assert_ne!(
        game.world().figure(1).unwrap().next_job.target.kind,
        4,
        "no position order was sent"
    );
}

#[test]
fn the_cast_cursor_is_valid_over_a_position_in_range() {
    // 0x00A377D0: the cast pointer turns into the valid one when the test passes for the cell
    // under the pointer; 0x00A37C20 is that test. The pointer's own comparison needs a HUD, so
    // the decision it draws from is tested here.
    let mut game = area_heal_game();
    game.arm_spell(0);
    assert!(
        game.cast_allowed_at(1, AREA_HEAL, Cell::new(40, 32)),
        "a cell in range is a valid target"
    );
    // Beyond the row's 15 cells the RTS camera still accepts the order (the walk closes the
    // distance, 0x006F8C06 passes `check = 0`), so the pointer stays valid.
    assert!(
        game.cast_allowed_at(1, AREA_HEAL, Cell::new(48, 32)),
        "RTS mode does not range-test the click"
    );
    // A figure cell is no position target for another spell's ground arm, and the avatar in the
    // third-person camera is range-checked (below).
    game.camera.third_person = true;
    assert!(
        !game.cast_allowed_at(1, AREA_HEAL, Cell::new(48, 32)),
        "third person withholds the valid pointer out of range"
    );
    assert!(
        game.cast_allowed_at(1, AREA_HEAL, Cell::new(40, 32)),
        "third person keeps it in range"
    );
}

#[test]
fn the_third_person_avatar_refuses_a_position_out_of_range() {
    // 0x00A364F0 passes the cast test's `check` argument for the player's own avatar in the
    // third-person camera only (0x007E66B0 == 2); a position outside [MinRange, MaxRange] is
    // refused there (0x006F8C06 step 3) and no order goes out.
    let mut game = area_heal_game();
    game.camera.third_person = true;
    game.arm_spell(0);
    let far = Cell::new(48, 32);
    let px = ground(&game, far);
    at(&mut game, px);
    click(&mut game, LiveButton::Left);
    assert_eq!(
        game.armed_spell(),
        Some(AREA_HEAL),
        "a refusal keeps the tool"
    );
    game.step_once();
    assert_ne!(
        game.world().figure(1).unwrap().job.target.kind,
        4,
        "no order went out"
    );
    // In range the same camera casts.
    let px = ground(&game, Cell::new(40, 32));
    at(&mut game, px);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.armed_spell(), None, "an in-range cell casts");
}

#[test]
fn a_dragged_box_selects_the_players_own_figures_inside_it_and_not_the_enemy() {
    let mut game = drill_group();
    let (a, b, enemy) = (body(&game, 1), body(&game, 2), body(&game, 3));
    let (x0, y0) = (a.0.min(b.0) - 40.0, a.1.min(b.1) - 40.0);
    let (x1, y1) = (a.0.max(b.0) + 40.0, a.1.max(b.1).max(enemy.1) + 40.0);
    assert!(
        enemy.0 > x0 && enemy.0 < x1,
        "the enemy is inside the rectangle"
    );
    at(&mut game, (x0, y0));
    button(&mut game, LiveButton::Left, true);
    at(&mut game, (x1, y1));
    assert!(
        game.build_marks(VIEWPORT).rect.is_some(),
        "the rectangle is drawn while dragging"
    );
    button(&mut game, LiveButton::Left, false);
    assert_eq!(
        game.selection(),
        [1, 2],
        "the hero first, the enemy left out"
    );
    // A box over nothing clears it.
    at(&mut game, (900.0, 100.0));
    button(&mut game, LiveButton::Left, true);
    at(&mut game, (990.0, 190.0));
    button(&mut game, LiveButton::Left, false);
    assert!(game.selection().is_empty());
}

#[test]
fn the_avatar_leads_a_selection_it_joined_late() {
    // Round-47 finding 1: a Shift-click, a Ctrl type-grab or a control group can append the
    // avatar after other figures; the HUD shows the first and the formation spread follows the
    // list, so the avatar must lead (INPUT-01-20).
    let mut game = drill_group();
    game.select_many(vec![2, 1]);
    assert_eq!(game.selection(), [1, 2], "the avatar moves to the front");
    assert_eq!(game.selected(), Some(1));
}

#[test]
fn a_selection_is_ordered_as_the_originals_portrait_list_is() {
    // UI-01-34b, 0x00A29A40: every portrait record takes an order key - the avatar 0xFFFF, a
    // rune hero 0xFFFE, any other figure its unit id (0 for a worker, 1 for another unit-less
    // one) - and 0x00A270C0 sorts the list with std::greater, so the order is descending. The
    // avatar leads, the heroes follow, the units go by unit id and the worker runes end it.
    let mut game = drill_group();
    for (slot, cell) in [
        (4u16, Cell::new(40, 32)),
        (5, Cell::new(41, 32)),
        (6, Cell::new(42, 32)),
        (7, Cell::new(43, 32)),
    ] {
        game.world_for_script().insert(
            slot,
            Figure {
                owner: 1,
                cell,
                ..Figure::default()
            },
        );
    }
    let world = game.world_for_script();
    world.figure_mut(1).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    world.figure_mut(2).unwrap().job.task = sf_game::heroes::KIND_HERO;
    world.figure_mut(4).unwrap().unit_id = 100;
    world.figure_mut(5).unwrap().unit_id = 200;
    world.figure_mut(6).unwrap().job.task = 2; // a worker: unit id 0
    world.figure_mut(7).unwrap().unit_id = 100;
    game.select_many(vec![6, 4, 2, 5, 1]);
    assert_eq!(game.selection(), [1, 2, 5, 4, 6]);
    assert_eq!(game.selected(), Some(1), "the first portrait is the avatar");
    // Equal keys keep the order they were given in (the sort is stable).
    game.select_many(vec![7, 4]);
    assert_eq!(game.selection(), [7, 4]);
}

#[test]
fn a_walk_order_goes_to_every_selected_figure_on_its_own_cell() {
    let mut game = drill_group();
    game.select_many(vec![1, 2]);
    at(&mut game, CENTRE);
    click(&mut game, LiveButton::Right);
    let goto = |slot| {
        let f = game.world().figure(slot).unwrap();
        (f.next_job.id == sf_game::JobId::GOTO).then_some(f.next_job.walk_to)
    };
    let (a, b) = (goto(1), goto(2));
    assert!(a.is_some() && b.is_some(), "both are ordered: {a:?} {b:?}");
    assert_ne!(a, b, "on different cells");
    assert!(goto(3).is_none(), "the enemy is not");
}

#[test]
fn the_hovered_figure_is_the_live_one_under_the_cursor() {
    let mut game = drill_group();
    let on_enemy = body(&game, 3);
    at(&mut game, on_enemy);
    game.hover = game.hover_target(VIEWPORT);
    assert_eq!(game.hovered(), Some(3));
    at(&mut game, (50.0, 700.0));
    game.hover = game.hover_target(VIEWPORT);
    assert_eq!(game.hovered(), None);
    let marks = {
        game.select(Some(2));
        game.build_marks(VIEWPORT)
    };
    // The figure's ring is the scene's (UI-01-299), level on the figure's own
    // drawn point - the same point its floor ring (`Aura2`) is placed from.
    assert_eq!(marks.rings.len(), 1);
    assert!(marks.circles.is_empty());
    let (x, y, ground) = {
        let figure = game.figure(2).expect("figure 2");
        game.drawn_at(2, figure)
    };
    assert_eq!(marks.scene_rings()[0].at, [x, y, ground]);
    assert_eq!(marks.bars.len(), 1);
    assert!(
        marks.gate.shows(&marks.bars[0]),
        "the default level draws it"
    );
}

#[test]
fn the_health_bars_row_hides_the_bars_and_the_reveal_key_brings_them_back() {
    // The `HealthBars` row (ours, UI-01-43): the default is today's rule (a selected figure shows
    // its bar); `Never` hides it, `On key` shows it only while the reveal binding (Alt) is held,
    // and `Always` shows it too. The bar is still collected, so the gate is the only switch.
    use sf_render::marks::HealthBars;
    let mut game = drill_group();
    game.select(Some(2));
    let drawn = |game: &Game| {
        let marks = game.build_marks(VIEWPORT);
        marks.bars.iter().filter(|b| marks.gate.shows(b)).count()
    };
    assert_eq!(drawn(&game), 1);
    game.settings.set("Graphic", "HealthBars", 3);
    assert_eq!(drawn(&game), 0);
    game.settings.set("Graphic", "HealthBars", 2);
    assert_eq!(drawn(&game), 0);
    game.held.set(sf_render::LiveKey::Alt, true);
    assert_eq!(drawn(&game), 1);
    game.held.set(sf_render::LiveKey::Alt, false);
    assert_eq!(drawn(&game), 0);
    game.settings.set("Graphic", "HealthBars", 0);
    assert_eq!(drawn(&game), 1);
    assert_eq!(game.bar_gate().level, HealthBars::Always);
    // The owner's `When hurt`: a wounded figure the selection does not hold shows its bar.
    game.settings.set("Graphic", "HealthBars", 1);
    game.select(None);
    assert_eq!(drawn(&game), 0);
    let m = game.world_for_script().figure_mut(2).unwrap();
    m.stats.life.base = 100;
    m.stats.life.used = 40;
    let marks = game.build_marks(VIEWPORT);
    assert!(
        marks
            .bars
            .iter()
            .any(|b| b.reason == sf_render::marks::BarReason::Hurt && marks.gate.shows(b)),
        "the wounded figure's bar is a Hurt bar the default level draws: {:?}",
        marks.bars
    );
    assert!(
        marks
            .bars
            .iter()
            .any(|b| b.reason == sf_render::marks::BarReason::Hurt && marks.gate.shows(b)),
        "the wounded figure's bar is a Hurt bar the default level draws: {:?}",
        marks.bars
    );
    // A rebound reveal key follows the binding, not the physical Alt.
    game.settings.set("Graphic", "HealthBars", 2);
    game.keymap.rebind(
        sf_ui::Action::RevealHealthBars,
        sf_ui::Binding::key(sf_render::LiveKey::J),
    );
    game.held.set(sf_render::LiveKey::Alt, true);
    assert_eq!(drawn(&game), 0);
    game.held.set(sf_render::LiveKey::J, true);
    assert_eq!(drawn(&game), 1);
}

#[test]
fn a_right_drag_scrolls_the_view_and_orders_nothing() {
    let mut game = drill();
    let before = game.camera.target;
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Right, true);
    at(&mut game, (CENTRE.0 - 100.0, CENTRE.1 + 40.0));
    // CAM-01-06: Move(dx * 0.05, dy * -0.05) at dt = 1, speed 1.5 at the far zoom step.
    assert!((game.camera.target[0] - (before[0] - 100.0 * 0.05 * 1.5)).abs() < 1e-3);
    assert!((game.camera.target[1] - (before[1] - 40.0 * 0.05 * 1.5)).abs() < 1e-3);
    // Held longer than 0.3 s and moved 100 px: the release is not a click.
    game.right.as_mut().unwrap().at -= Duration::from_secs(1);
    button(&mut game, LiveButton::Right, false);
    assert!(!ordered_walk(&game));
    assert!(game.right.is_none());
}

#[test]
fn a_short_small_right_press_is_still_a_click() {
    let mut game = drill();
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Right, true);
    at(&mut game, (CENTRE.0 + 4.0, CENTRE.1 + 3.0));
    button(&mut game, LiveButton::Right, false);
    assert!(ordered_walk(&game), "under 0.3 s and 10 px orders");
}

#[test]
fn only_a_selected_avatar_takes_an_order_or_a_cast() {
    // The owner's round-35 finding (INPUT-01-22): the order senders walk the selection and never
    // fall back to the avatar, so an unselected avatar is neither ordered nor cast for.
    let mut game = drill();
    game.select(None);
    assert!(!game.hero_selected());
    // The bottom spell row belongs to the selected figure (UI-01-60): with the avatar unselected
    // no spell slot is offered (an empty row that still answered a click was the round-36 finding).
    assert!(game.spell_slot_states().is_empty());
    at(&mut game, CENTRE);
    click(&mut game, LiveButton::Right);
    assert!(!ordered_walk(&game), "an unselected avatar is not ordered");
    game.armed = Some(14);
    assert!(
        game.cast_at(1).is_err(),
        "an unselected avatar is not cast for"
    );
    assert_eq!(game.armed, Some(14), "the cast tool stays armed");
    // Selecting the hero restores both (the cast tool owns the left button, so put it away first).
    game.disarm();
    let hero_at = body(&game, 1);
    at(&mut game, hero_at);
    click(&mut game, LiveButton::Left);
    assert!(game.hero_selected());
    at(&mut game, CENTRE);
    click(&mut game, LiveButton::Right);
    assert!(ordered_walk(&game), "a selected avatar is ordered");
}

#[test]
fn right_and_left_together_turn_the_view_and_the_left_release_returns_to_scrolling() {
    let mut game = drill();
    let before = game.camera.target;
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Right, true);
    button(&mut game, LiveButton::Left, true);
    assert!(game.looking());
    at(&mut game, (CENTRE.0 + 60.0, CENTRE.1));
    assert!(
        (game.camera.yaw - (-60.0 * 0.005)).abs() < 1e-5,
        "{}",
        game.camera.yaw
    );
    assert_eq!(game.camera.target, before, "turning does not scroll");
    button(&mut game, LiveButton::Left, false);
    assert!(!game.looking());
    at(&mut game, (CENTRE.0 + 60.0, CENTRE.1 + 10.0));
    assert_ne!(game.camera.target, before, "scrolling again");
    assert!(!ordered_walk(&game), "the chord orders nothing");
}

#[test]
fn the_wheel_zooms_in_to_third_person_and_out_again() {
    let mut game = drill();
    // Wheel up zooms in: 2 -> 1 -> 0, then the refused step hands over to the hero.
    for _ in 0..2 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert_eq!(game.camera.step, 0);
    assert!(!game.camera.third_person);
    send(&mut game, LiveEvent::Wheel(1.0));
    assert!(game.camera.third_person);
    assert_eq!(game.camera.distance, 8.0);
    // One more notch in does nothing; out returns to the standard camera at step 0.
    send(&mut game, LiveEvent::Wheel(1.0));
    assert!(game.camera.third_person);
    send(&mut game, LiveEvent::Wheel(-1.0));
    assert!(!game.camera.third_person);
    assert_eq!((game.camera.step, game.camera.distance), (0, 15.0));
    assert_eq!(game.camera.target, [32.0 * 1.4, 32.0 * 1.4]);
}

/// T and Home turn the standard camera north; in the close-up view, where the heading is also the
/// avatar's walk direction, they do nothing (`0x0099FEA0` case 0x13/0x77 asks the camera's mode).
#[test]
fn the_north_key_turns_only_the_standard_camera() {
    let mut game = drill();
    game.camera.yaw = 0.6;
    game.key_action(sf_ui::Action::CameraNorth);
    assert_eq!(game.camera.yaw, 0.0, "the standard view turns north");
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    game.camera.yaw = 0.6;
    game.key_action(sf_ui::Action::CameraNorth);
    assert_eq!(game.camera.yaw, 0.6, "the close-up view keeps its heading");
}

#[test]
fn the_hand_over_needs_the_hero_within_eight_units_of_the_target() {
    let mut game = drill();
    game.camera.step = 0;
    game.camera.target = [32.0 * 1.4 + 9.0, 32.0 * 1.4];
    send(&mut game, LiveEvent::Wheel(1.0));
    assert!(!game.camera.third_person, "9 units away: refused");
    game.camera.target = [32.0 * 1.4 + 7.0, 32.0 * 1.4];
    send(&mut game, LiveEvent::Wheel(1.0));
    assert!(game.camera.third_person, "7 units away: handed over");
}

#[test]
fn in_third_person_the_right_button_looks_and_the_keys_walk_the_hero() {
    let mut game = drill();
    game.camera.step = 0;
    send(&mut game, LiveEvent::Wheel(1.0));
    assert!(game.camera.third_person);
    let hero_target = game.camera.target;
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Right, true);
    assert_eq!(
        game.frame(VIEWPORT).pointer_lock,
        sf_render::PointerLock::Pin,
        "the host holds the pointer where the press was (0x00912BC0)"
    );
    let pitch = game.camera.look_pitch;
    let yaw = game.camera.yaw;
    at(&mut game, (CENTRE.0 - 50.0, CENTRE.1 - 100.0));
    assert!((game.camera.yaw - (yaw + 50.0 * 0.005)).abs() < 1e-4);
    // Up the screen looks up, 0.001 rad per pixel (CAM-01-14).
    assert!((game.camera.look_pitch - (pitch + 0.1)).abs() < 1e-5);
    assert_eq!(game.camera.target, hero_target, "no scroll in third person");
    button(&mut game, LiveButton::Right, false);
    assert_eq!(
        game.frame(VIEWPORT).pointer_lock,
        sf_render::PointerLock::Free
    );
    // W walks the hero along the view (draft).
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    game.step_once();
    // The tick took the order up: the hero left its cell towards the view's forward.
    let hero = game.world().figure(1).unwrap();
    assert!(
        hero.job.id == sf_game::JobId::GOTO || hero.cell != Cell::new(32, 32),
        "{:?} at {:?}",
        hero.job.id,
        hero.cell
    );
}

/// The RPG close-up's walk (CAM-01-14, draft on the CUiGame side) is an ordinary walk order:
/// the same step check as an RTS walk (PATH-01-08, FIG-JOB-07) - the hero stops at a wall - and
/// the engine's step time (FIG-JOB-08) instead of one cell per tick. The old path re-issued the
/// order every tick, which restarted the walk and reset its carries, so the hero walked about
/// three times too fast and its waits never held.
#[test]
fn the_third_person_walk_obeys_the_step_check_and_the_step_time() {
    let mut game = drill();
    // A wall across the hero's way; it faces +x, so holding W walks it east into the wall.
    for y in 0..64 {
        let cell = Cell::new(37, y);
        if let Some(c) = game.world().grid.cell(cell).copied() {
            game.world_for_script().grid.set_dynamic(
                cell,
                c.flags | sf_game::map::cell_flags::BLOCKED,
                c.sector,
                c.path_bits,
            );
        }
    }
    game.world_for_script()
        .blocking_changed(Cell::new(37, 0), Cell::new(37, 63));
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    let start = game.world().figure(1).unwrap().cell;
    for _ in 0..40 {
        game.step_once();
        let f = game.world().figure(1).unwrap();
        let blocked = game.world().grid.flags(f.cell) & sf_game::map::cell_flags::BLOCKED != 0;
        assert!(!blocked, "the hero stood on a blocked cell at {:?}", f.cell);
    }
    let end = game.world().figure(1).unwrap().cell;
    assert!(
        end.x < 37,
        "the wall stopped the hero: {start:?} -> {end:?}"
    );
    assert!(
        end.x.abs_diff(start.x) <= 11,
        "40 ticks at the engine's step time is at most 11 cells, not one per tick: {start:?} -> {end:?}"
    );
}

/// The camera's per-frame input and update, as `draw_frame` runs them, at a stated frame time.
fn camera_frame(game: &mut Game, dt: f32) {
    game.camera_inputs(dt);
    game.camera.update(dt);
}

// The free game's build menu: a plan whose required building does not stand is not armed and
// says which building it needs (pt-free3 F3-14: `Place(5)` and `Place(1)` armed nothing and gave
// no word why; both 2029 chains start at the woodcutter, kind 2).
#[test]
fn a_plan_whose_requirement_does_not_stand_says_so_instead_of_arming() {
    use sf_game::rts::plans::{PlanItem, PlanTarget};
    use sf_game::rts::{BuildingDef, PlanKit, PlanTable, RtsCatalog};
    let mut game = drill();
    let mut catalog = RtsCatalog::default();
    // kind 2 needs nothing; kind 5 and kind 1 need kind 2 (the shipped human board's chain).
    for (kind, requires) in [(2u8, 0u16), (5, 2), (1, 2)] {
        catalog.buildings.insert(
            kind,
            BuildingDef {
                id: kind,
                requires,
                ..BuildingDef::default()
            },
        );
    }
    // The player holds the three plans (a plan the board does not hold is refused before the
    // requirement: RTS-01-56 - the fixture is a board as the kit makes one).
    let mut plans = PlanTable::default();
    for (item, kind) in [(300u16, 2u8), (301, 5), (302, 1)] {
        plans.items.insert(
            item,
            PlanItem {
                target: PlanTarget::Building(kind),
                kind: sf_game::rts::plans::item_kind::BUILDING_BOARD,
                race: 1,
            },
        );
    }
    catalog.plans = plans;
    game.world_for_script().rts.catalog = Some(std::sync::Arc::new(catalog));
    game.world_for_script().apply_plan_kit(
        1,
        &PlanKit {
            buildings: vec![(0, vec![300, 301, 302])],
            units: Vec::new(),
        },
    );
    game.choose_build(5);
    assert_eq!(
        game.rts_placing(),
        None,
        "a plan whose woodcutter does not stand is not armed (F3-14)"
    );
    assert!(
        game.rts.note.contains("needs"),
        "the plan says what it needs: {:?}",
        game.rts.note
    );
    // The plan whose requirement stands is armed as before.
    game.choose_build(2);
    assert_eq!(game.rts_placing(), Some(2), "the woodcutter arms");
}

/// UI-01-98 (tips213): the start turn holds the building's `AngleOffset` once, and the finished
/// record keeps the very angle of the preview. Kind 5 has the offset 300 (chunk 2029).
#[test]
fn a_placed_building_keeps_the_previews_angle_with_its_angle_offset_in_it_once() {
    use sf_game::rts::plans::{PlanItem, PlanTarget};
    use sf_game::rts::{BuildingDef, PlanKit, PlanTable, RtsCatalog};
    const OFFSET: u16 = 300;
    let mut game = drill();
    let mut catalog = RtsCatalog::default();
    catalog.buildings.insert(
        5,
        BuildingDef {
            id: 5,
            angle_offset: OFFSET,
            ..BuildingDef::default()
        },
    );
    let mut plans = PlanTable::default();
    plans.items.insert(
        300,
        PlanItem {
            target: PlanTarget::Building(5),
            kind: sf_game::rts::plans::item_kind::BUILDING_BOARD,
            race: 1,
        },
    );
    catalog.plans = plans;
    game.world_for_script().rts.catalog = Some(std::sync::Arc::new(catalog));
    game.world_for_script().apply_plan_kit(
        1,
        &PlanKit {
            buildings: vec![(0, vec![300])],
            units: Vec::new(),
        },
    );
    game.choose_build(5);
    assert_eq!(game.rts_placing(), Some(5), "the plan is armed");
    let angle = game.placing_angle();
    // (rand() % 40 + 340 + AngleOffset) mod 360: from 20 degrees short of the offset to 19 past it.
    let off = (i32::from(angle) - i32::from(OFFSET) + 180).rem_euclid(360) - 180;
    assert!((-20..20).contains(&off), "{angle} lies around {OFFSET}");
    let site = game
        .world_for_script()
        .place_building(1, 5, Cell::new(20, 20), angle, &[])
        .expect("the site is free");
    assert_eq!(game.world_ref().rts.records[&site].angle, angle);
}

#[test]
fn the_middle_drag_turns_a_chosen_plan_and_leaves_the_view() {
    // The engine's build tool owns the middle drag while a plan is chosen: -0.015 rad per mouse
    // count turns the building, not the camera (0x00A35CC0; r63, item 15).
    let mut game = drill();
    game.camera.yaw = 0.6;
    game.rts.placing = Some(4);
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Middle, true);
    at(&mut game, (CENTRE.0 - 100.0, CENTRE.1));
    assert_eq!(game.camera.yaw, 0.6, "the view must not turn while placing");
    // The pointer moved 100 counts to the left, so the engine's `delta * -0.015` turns the plan
    // +1.5 rad = +85.94 degrees; the turn starts at 0.
    assert_eq!(game.placing_angle(), 86, "100 counts = 86 degrees");
    // Without a plan the same drag is the camera's look again.
    game.rts.placing = None;
    at(&mut game, (CENTRE.0 - 200.0, CENTRE.1));
    assert_ne!(game.camera.yaw, 0.6, "the look drag turns the view again");
    button(&mut game, LiveButton::Middle, false);
}

/// Auto-north turns the view towards north while nobody drags it (CAM-01-04).
#[test]
fn auto_north_yields_while_the_view_is_dragged_and_returns_on_release() {
    // The middle button (the wheel click): the engine's look drag raises the rotating flag at the
    // press, so auto-north stops until the release (CAM-01-07).
    let mut game = drill();
    assert!(game.camera.auto_north);
    game.camera.yaw = 0.6;
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Middle, true);
    at(&mut game, (CENTRE.0 - 1.0, CENTRE.1));
    let dragged = game.camera.yaw;
    camera_frame(&mut game, 0.1);
    assert_eq!(
        game.camera.yaw, dragged,
        "auto-north turned the view mid-drag"
    );
    assert!(game.camera.rotating);
    button(&mut game, LiveButton::Middle, false);
    camera_frame(&mut game, 0.1);
    assert!(
        game.camera.yaw.abs() < dragged.abs(),
        "auto-north did not come back on release: {} -> {}",
        dragged,
        game.camera.yaw
    );

    // The right button in the standard camera drag-scrolls; ours holds auto-north off for the
    // whole drag too, because a pan along the view's own right and forward is turned under the
    // pointer while it runs (ours; the engine's scroll tool leaves the flag clear, CAM-01-06).
    game.camera.yaw = 0.6;
    at(&mut game, CENTRE);
    let target = game.camera.target;
    button(&mut game, LiveButton::Right, true);
    at(&mut game, (CENTRE.0 + 40.0, CENTRE.1));
    let dragged = game.camera.yaw;
    for _ in 0..5 {
        camera_frame(&mut game, 0.1);
    }
    assert_eq!(
        game.camera.yaw, dragged,
        "auto-north turned the view mid-scroll"
    );
    assert_ne!(game.camera.target, target, "the drag panned the view");
    button(&mut game, LiveButton::Right, false);
    camera_frame(&mut game, 0.1);
    assert!(
        game.camera.yaw.abs() < dragged.abs(),
        "auto-north did not come back on the release: {} -> {}",
        dragged,
        game.camera.yaw
    );

    // A right press that never moves is a click (an order), not a drag: auto-north keeps turning
    // the view (CAM-01-06's click rule).
    game.camera.yaw = 0.6;
    button(&mut game, LiveButton::Right, true);
    camera_frame(&mut game, 0.1);
    assert!(
        game.camera.yaw.abs() < 0.6,
        "a press without travel is a drag"
    );
    button(&mut game, LiveButton::Right, false);
}

/// The close-up walk keeps walking while the key is held (CAM-01-14). A held key used to let each
/// leg end at its three-cell aim, and the figure fell idle for a tick before the next leg was
/// switched in: the owner saw that as the walk being "interrupted at irregular intervals". The
/// running walk job now keeps its plan and countdown while its target moves out along the view,
/// so on open ground every tick takes a step, the drawn body stays on the line, and the job never
/// falls idle.
#[test]
fn the_close_up_walk_never_stops_on_a_held_key() {
    let jobs = JobTable::from_millis(&[
        (sf_game::JobId::WARRIOR_NOTHING, 500),
        (sf_game::JobId::GOTO, 790),
    ]);
    let mut world = World::new(MapGrid::flat(1024), jobs);
    let mut hero = Figure {
        owner: 1,
        cell: Cell::new(100, 100),
        ..Figure::default()
    };
    hero.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
    hero.stats.get_mut(sf_game::AttributeId::Life).base = 50;
    hero.stats.get_mut(sf_game::AttributeId::Stamina).base = 50;
    world.insert(1, hero);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    game.camera.yaw = -0.4;
    // The frames draw between two ticks, at a fixed point (the test clock stands): a frame at a
    // tick's very start draws the first tick of a step where the last one ended.
    draw_at_phase(&mut game, 0.5);
    let (sin, cos) = game.camera.yaw.sin_cos();
    let dir = [-sin, cos];
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    let mut last = game.world().figure(1).unwrap().cell;
    let mut last_drawn = game.drawn_point(1, game.motion_of(1).unwrap().position());
    let mut started = false;
    let mut last_along = f32::MIN;
    let mut since_step = 0u32;
    let mut travelled = 0.0f32;
    for tick in 1..=600u32 {
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap().clone();
        let drawn = game.drawn_point(1, game.motion_of(1).unwrap().position());
        if f.cell != last {
            started = true;
            since_step = 0;
        } else {
            since_step += 1;
        }
        assert!(
            started,
            "the held walk never started (tick {tick}, job {})",
            f.job.id.0
        );
        assert_eq!(
            f.job.id,
            sf_game::JobId::GOTO,
            "the walk job ended at tick {tick}: the figure fell idle at {:?}",
            f.cell
        );
        assert!(
            !f.has_flag(figure_flags::WALK_JOB_WAIT | figure_flags::IS_SWAPPING),
            "the step check armed a wait on open ground at tick {tick}"
        );
        assert!(
            since_step < 8,
            "the step cadence stalled at tick {tick} on {:?}",
            f.cell
        );
        let moved = (drawn[0] - last_drawn[0]).hypot(drawn[1] - last_drawn[1]);
        assert!(
            moved > 1e-4,
            "the drawn body stood still at tick {tick} on {:?}",
            f.cell
        );
        travelled += moved;
        assert!(
            game.walk_off_line().is_some_and(|off| off < 1e-3),
            "the drawn body is off the view's line at tick {tick}: {:?}",
            game.walk_off_line()
        );
        let goal = game.walk_goal().expect("a guided walk");
        let along = (f32::from(goal.x) - 100.0) * dir[0] + (f32::from(goal.y) - 100.0) * dir[1];
        assert!(
            along >= last_along - 1e-4,
            "the aim went back along the view at tick {tick}: {last_along} -> {along}"
        );
        last_along = along;
        last = f.cell;
        last_drawn = drawn;
    }
    assert!(
        travelled > 100.0,
        "the drawn body travelled only {travelled} cells in 60 s"
    );
}

/// CAM-01-17: the close-up's avatar is drawn at an even pace whatever way it walks. Its steps take
/// whole ticks (a diagonal 5 or 6), so the walk's own curve changes its pace from cell to cell
/// (walkzig29: sd 0.029 cells a tick on a slanted line, 0.017 or less on a straight one); the
/// engine moves the avatar it steers by velocity (0x00A34F20) and has no such change. The body
/// moves every tick, stays on the view's line, and never moves on more than 1.75 times the curve.
#[test]
fn the_close_up_walk_is_drawn_at_an_even_pace_at_every_angle() {
    use std::f32::consts::FRAC_PI_4;
    let sd = |v: &[f32]| {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / v.len() as f32).sqrt()
    };
    let mut spreads = Vec::new();
    // The view's yaw, and how much it turns each tick (a curved walk).
    for (name, yaw, turn) in [
        ("straight", 0.0, 0.0),
        ("slanted", 0.4, 0.0),
        ("diagonal", FRAC_PI_4, 0.0),
        ("curve", 0.4, 0.004),
    ] {
        let mut game = close_up_walker(1024, Cell::new(512, 512), yaw, &[]);
        // The frames draw half way between two ticks (the test clock stands: no real time moves
        // the point, and none adds a tick).
        draw_at_phase(&mut game, 0.5);
        forward(&mut game, true);
        let mut last_curve = game.motion_of(1).unwrap().position();
        let mut last = game.drawn_point(1, last_curve);
        let (mut drawn, mut curve) = (Vec::new(), Vec::new());
        for tick in 0..400 {
            game.camera.yaw += turn;
            game.step_once();
            game.frame(VIEWPORT);
            let c = game.motion_of(1).unwrap().position();
            let d = game.drawn_point(1, c);
            let step = (d[0] - last[0]).hypot(d[1] - last[1]);
            let walked = (c[0] - last_curve[0]).hypot(c[1] - last_curve[1]);
            assert!(step > 1e-4, "{name}: the body stood still at tick {tick}");
            assert!(
                step <= 1.75 * walked + 1e-3,
                "{name}: the body jumped {step} at tick {tick}, the walk {walked}"
            );
            if turn == 0.0 {
                let off = game.walk_off_line().unwrap_or(1.0);
                assert!(off < 1e-3, "{name}: the body stepped off the line: {off}");
            }
            drawn.push(step);
            curve.push(walked);
            (last, last_curve) = (d, c);
        }
        // The first steps set the pace.
        let (sd_drawn, sd_curve) = (sd(&drawn[60..]), sd(&curve[60..]));
        println!("subcell29 {name}: drawn sd {sd_drawn:.4}, curve sd {sd_curve:.4}");
        if turn == 0.0 {
            spreads.push((name, sd_drawn));
        } else {
            // The walk's mean pace itself changes with the line's angle.
            assert!(
                sd_drawn < sd_curve * 0.5,
                "{name}: {sd_curve} -> {sd_drawn}"
            );
        }
    }
    let straight = spreads[0].1;
    for (name, spread) in spreads {
        assert!(
            (spread - straight).abs() < 0.005,
            "{name}: sd {spread:.4}, straight {straight:.4}"
        );
    }
}

/// Releasing the walk key stands the avatar down at once (the owner's round-35 finding): the leg
/// used to keep running to its aim, which read as a lingering walk pose. The step in progress
/// finishes (`order_stop`, FIG-JOB-04's `may_switch`), then the figure idles and the guide is
/// dropped, so the walk clip eases into the idle.
#[test]
fn the_close_up_walk_stands_down_when_the_key_is_released() {
    let jobs = JobTable::from_millis(&[
        (sf_game::JobId::WARRIOR_NOTHING, 500),
        (sf_game::JobId::GOTO, 790),
    ]);
    let mut world = World::new(MapGrid::flat(1024), jobs);
    let mut hero = Figure {
        owner: 1,
        cell: Cell::new(100, 100),
        ..Figure::default()
    };
    hero.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
    hero.stats.get_mut(sf_game::AttributeId::Life).base = 50;
    hero.stats.get_mut(sf_game::AttributeId::Stamina).base = 50;
    world.insert(1, hero);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    for _ in 0..60 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    assert_eq!(
        game.world().figure(1).unwrap().job.id,
        sf_game::JobId::GOTO,
        "the held key walks"
    );
    // Release the key: the avatar must stand down within the step in progress.
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: false,
        },
    );
    let mut idled = None;
    for tick in 0..10u32 {
        game.step_once();
        game.frame(VIEWPORT);
        if game.world().figure(1).unwrap().job.id != sf_game::JobId::GOTO {
            idled = Some(tick);
            break;
        }
    }
    let tick = idled.expect("the released walk did not stand down");
    assert!(
        tick <= 2,
        "the walk kept going {tick} ticks after the release"
    );
    assert_eq!(
        game.world().figure(1).unwrap().job.id,
        sf_game::JobId::WARRIOR_NOTHING,
        "the released walk idles"
    );
    assert!(
        game.walk_goal().is_none(),
        "the guide outlived the released walk"
    );
}

/// A view turned while the key is held re-aims the running walk without a new order or an idle
/// tick (CAM-01-14): the job and its cadence stay, only the target moves to the new line.
#[test]
fn a_turned_view_re_aims_the_held_walk_without_stopping() {
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    let hero = Figure {
        owner: 1,
        cell: Cell::new(128, 128),
        ..Figure::default()
    };
    world.insert(1, hero);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    game.camera.yaw = 0.25;
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    for _ in 0..20 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    let before = game.world().figure(1).unwrap().clone();
    assert!(before.cell != Cell::new(128, 128), "the walk started");
    // A hard turn across the old line, the player still holding forward.
    game.camera.yaw = -0.35;
    for tick in 0..40 {
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap();
        assert_eq!(
            f.job.id,
            sf_game::JobId::GOTO,
            "the walk dropped to idle after the turn (tick {tick})"
        );
        assert!(
            game.walk_off_line().is_some_and(|off| off < 1e-3),
            "the drawn body left the new line (tick {tick}): {:?}",
            game.walk_off_line()
        );
    }
    let after = game.world().figure(1).unwrap().clone();
    assert_ne!(after.cell, before.cell, "the turned walk went nowhere");
}

/// A close-up walk on open ground: the hero (figure 1) at `cell` on a flat map `side` cells wide,
/// the view at `yaw`, and the extra figures `others`.
fn close_up_walker(side: u16, cell: Cell, yaw: f32, others: &[(u16, Cell, u16)]) -> Game {
    let jobs = JobTable::from_millis(&[
        (sf_game::JobId::WARRIOR_NOTHING, 500),
        (sf_game::JobId::GOTO, 790),
        (sf_game::JobId(26), 500),
    ]);
    let mut world = World::new(MapGrid::flat(side), jobs);
    let mut hero = Figure {
        owner: 1,
        cell,
        ..Figure::default()
    };
    hero.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
    hero.stats.get_mut(sf_game::AttributeId::Life).base = 50;
    hero.stats.get_mut(sf_game::AttributeId::Stamina).base = 50;
    // The player's avatar fights with a weapon: the attack validator (0x006B3050, SCRIPT-02-37)
    // reads a non-zero range band, and two tests here order its plain attack at figure 9.
    hero.melee = sf_game::figure::Weapon {
        min_damage: 2,
        max_damage: 3,
        min_range: 1,
        max_range: 1,
        speed: 100,
        ..sf_game::figure::Weapon::default()
    };
    world.insert(1, hero);
    for &(slot, cell, job) in others {
        let mut f = Figure {
            owner: 0,
            cell,
            ..Figure::default()
        };
        f.job.id = sf_game::JobId(job);
        world.insert(slot, f);
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    game.camera.yaw = yaw;
    game.frame(VIEWPORT);
    game
}

/// Put the frames' interpolation point at `phase` of a tick: the frames of a test add no real
/// time (the test clock stands, `play::set_frame_time`), so the point stays where this puts it.
/// It stood at 0 then, the start of every tick; a test that judges the drawing between two ticks
/// picks a phase instead of taking whatever fraction a frame's real time left (which moved with
/// the machine's load).
fn draw_at_phase(game: &mut Game, phase: f32) {
    game.fixed.acc = TICK.mul_f32(phase.clamp(0.0, 0.999));
}

/// The test clock (flake48): a frame of this binary's tests adds no tick from the real time it
/// took, however long that was, until a test runs the clock itself (`play::set_frame_time`).
#[test]
fn the_test_clock_stands_unless_a_test_runs_it() {
    let mut game = close_up_walker(64, Cell::new(32, 32), 0.0, &[]);
    let start = game.sim_tick();
    // Longer than the lag limit: on the wall clock this frame would run two ticks.
    std::thread::sleep(Duration::from_millis(300));
    game.frame(VIEWPORT);
    assert_eq!(
        game.sim_tick(),
        start,
        "a slow frame added a tick of its own"
    );
    let before = super::set_frame_time(Some(TICK));
    game.frame(VIEWPORT);
    super::set_frame_time(before);
    assert_eq!(
        game.sim_tick(),
        start + 1,
        "a frame one tick long runs one tick"
    );
    game.frame(VIEWPORT);
    assert_eq!(game.sim_tick(), start + 1, "the clock stands again");
}

fn forward(game: &mut Game, pressed: bool) {
    send(
        game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed,
        },
    );
}

/// The hero's drawn point and its motion curve's point (what the sim's walk draws), in cells.
fn drawn_and_curve(game: &Game) -> ([f32; 2], [f32; 2]) {
    let curve = game.motion_of(1).unwrap().position();
    (game.drawn_point(1, curve), curve)
}

/// Run `ticks` ticks (one frame each) with `before` ahead of every one, and hold the drawn body
/// to the walk (`camera::DrawnSteps::is_jump`): in no tick may it move more than 1.75 times what
/// the sim's walk curve moved, nor more than 0.6 cells (the run covers about a quarter a tick).
fn walk_without_a_jump(
    game: &mut Game,
    ticks: u32,
    what: &str,
    mut before: impl FnMut(&mut Game, u32),
) {
    let (mut drawn, mut curve) = drawn_and_curve(game);
    for t in 0..ticks {
        before(game, t);
        game.step_once();
        game.frame(VIEWPORT);
        let (d, c) = drawn_and_curve(game);
        let moved = (d[0] - drawn[0]).hypot(d[1] - drawn[1]);
        let walked = (c[0] - curve[0]).hypot(c[1] - curve[1]);
        assert!(
            !camera::DrawnSteps::is_jump(moved, walked),
            "{what}: tick {t} moved the drawn body {moved} cells ({drawn:?} -> {d:?}) while the \
             walk moved {walked}"
        );
        (drawn, curve) = (d, c);
    }
}

/// The owner's 0.1.8 playtest: "in RPG walk the avatar is sometimes glitch-teleported a bit left
/// or right". A frame of mouse look under 1.8 degrees kept the walk's line origin but took the
/// camera's new yaw, so the projection swung the drawn body around the line's far end (1.08 cells
/// in a tick after 40 cells of walking; 1.60 cells on the owner's Eloni save).
#[test]
fn a_slowly_turned_view_never_teleports_the_drawn_body() {
    let mut game = close_up_walker(1024, Cell::new(100, 100), 0.0, &[]);
    forward(&mut game, true);
    walk_without_a_jump(&mut game, 160, "the straight walk", |_, _| {});
    walk_without_a_jump(&mut game, 80, "the turned view", |game, t| {
        // A few pixels of mouse look a tick (0.005 rad each, CAM-01-07).
        if t < 40 {
            game.camera.yaw += 1.5f32.to_radians();
        }
    });
}

/// The same owner row: a detour round figures that stay put leaves the walk's line by more than
/// the line's reach (1.5 cells). The projection was cut at the reach, so the body crossed it in
/// one tick (1.63 cells).
#[test]
fn a_detour_round_stationary_figures_never_teleports_the_drawn_body() {
    // Five figures at work (job 26, stationary for the search) across the walk's line.
    let wall: Vec<(u16, Cell, u16)> = (0..5).map(|i| (2 + i, Cell::new(30 + i, 40), 26)).collect();
    let mut game = close_up_walker(64, Cell::new(32, 32), 0.0, &wall);
    forward(&mut game, true);
    let (mut min_x, mut max_x) = (32u16, 32u16);
    walk_without_a_jump(&mut game, 200, "the detour", |game, _| {
        // The wall stays: it stands for figures that stay at their work.
        for &(slot, cell, job) in &wall {
            if let Some(f) = game.world_for_script().figure_mut(slot) {
                f.cell = cell;
                f.job.id = sf_game::JobId(job);
            }
        }
        let x = game.world().figure(1).unwrap().cell.x;
        (min_x, max_x) = (min_x.min(x), max_x.max(x));
    });
    assert!(
        max_x >= 35 || min_x <= 29,
        "the walk never went round the wall (x {min_x}..{max_x}): the fixture proves nothing"
    );
}

/// The same owner row, "sometimes": any figure anywhere that took a new node (a villager
/// changing tools, a spawn) dropped the close-up walk's line for that tick, so the avatar was
/// drawn off its line and the next line started there.
#[test]
fn another_figures_redraw_keeps_the_walks_line_and_the_drawn_body() {
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[(2, Cell::new(20, 20), 0)]);
    forward(&mut game, true);
    walk_without_a_jump(&mut game, 20, "the start", |_, _| {});
    let origin = game.walk_line().expect("a guided walk").0;
    walk_without_a_jump(&mut game, 60, "a bystander's new tool", |game, t| {
        if let Some(f) = game.world_for_script().figure_mut(2) {
            f.equipment[1] = 1 + (t % 2) as u16;
        }
    });
    assert_eq!(
        game.walk_line().expect("a guided walk").0,
        origin,
        "the redraw restarted the walk's line"
    );
}

/// The avatar's own redraw (an item put on or taken off) keeps where it is drawn.
#[test]
fn the_avatars_own_redraw_does_not_move_it() {
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
    forward(&mut game, true);
    walk_without_a_jump(&mut game, 60, "the avatar's new item", |game, t| {
        if t % 7 == 3 {
            if let Some(f) = game.world_for_script().figure_mut(1) {
                f.equipment[1] = 1 + (t % 2) as u16;
            }
        }
    });
}

/// Letting the walk key go and pressing it again, at whatever phase of the cell staircase: the
/// drawn body was put back on the curve in one tick on the release (the line was dropped).
#[test]
fn releasing_and_pressing_the_walk_key_never_moves_the_drawn_body_sideways() {
    for hold in 11..23 {
        let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
        forward(&mut game, true);
        walk_without_a_jump(&mut game, hold, "held", |_, _| {});
        forward(&mut game, false);
        walk_without_a_jump(&mut game, 9, "released", |_, _| {});
        forward(&mut game, true);
        walk_without_a_jump(&mut game, 20, "pressed again", |_, _| {});
    }
}

/// How far the avatar is drawn from its motion curve (cells).
fn pull_of(game: &Game) -> f32 {
    let (d, c) = drawn_and_curve(game);
    (d[0] - c[0]).hypot(d[1] - c[1])
}

/// Walk on, under the jump bounds, until the avatar has stood for five ticks; then its offset
/// from the curve is used up, and standing on it does not move.
fn stands_on_its_curve(game: &mut Game, what: &str) {
    let mut standing = 0;
    for _ in 0..400 {
        walk_without_a_jump(game, 1, what, |_, _| {});
        let walking = game.world().figure(1).unwrap().job.id == sf_game::JobId::GOTO;
        standing = if walking { 0 } else { standing + 1 };
        if standing == 5 {
            break;
        }
    }
    assert_eq!(standing, 5, "{what}: the avatar never stood");
    let left = pull_of(game);
    assert!(
        left < 0.05,
        "{what}: the avatar stands {left} cells off its curve"
    );
    let at = drawn_and_curve(game).0;
    walk_without_a_jump(game, 20, what, |_, _| {});
    assert_eq!(
        drawn_and_curve(game).0,
        at,
        "{what}: the standing avatar slid"
    );
}

/// Let the walk key go and hold the release to the owner's rule of 2026-11-27 ("stop at once,
/// keep offset"): the Stop goes out on the first tick, no further step is taken (the one under
/// way finishes), the drawn offset never grows, and the standing avatar does not slide. Returns
/// the offset it stands with (cells).
fn release_stands_at_once(game: &mut Game, what: &str) -> f32 {
    use sf_game::JobId;
    let before = game.world().figure(1).unwrap().clone();
    assert_eq!(
        before.job.id,
        JobId::GOTO,
        "{what}: not walking at the release"
    );
    forward(game, false);
    let mut offset = pull_of(game);
    let mut walked = 0;
    for tick in 0..30 {
        walk_without_a_jump(game, 1, what, |_, _| {});
        let f = game.world().figure(1).unwrap().clone();
        if tick == 0 {
            let stop_waits = f.next_job.id == JobId::WARRIOR_NOTHING
                && f.next_job.flags & sf_game::job::job_flags::MANUAL_JOB_CHANGE != 0;
            assert!(
                f.job.id == JobId::WARRIOR_NOTHING || stop_waits,
                "{what}: no Stop on the first tick (job {}, next {})",
                f.job.id.0,
                f.next_job.id.0
            );
        }
        assert_eq!(
            f.cell, before.cell,
            "{what}: tick {tick} after the release took another step"
        );
        let now = pull_of(game);
        assert!(
            now <= offset + 1e-3,
            "{what}: tick {tick} after the release the offset grew from {offset} to {now}"
        );
        offset = now;
        walked += u16::from(f.job.id == JobId::GOTO);
    }
    assert!(
        walked <= before.countdown,
        "{what}: walked {walked} ticks, the step under way had {}",
        before.countdown
    );
    assert_eq!(
        game.world().figure(1).unwrap().job.id,
        JobId::WARRIOR_NOTHING,
        "{what}: not standing"
    );
    let at = drawn_and_curve(game).0;
    walk_without_a_jump(game, 20, what, |_, _| {});
    assert_eq!(
        drawn_and_curve(game).0,
        at,
        "{what}: the standing avatar slid"
    );
    offset
}

/// A release stops the avatar at once, whatever the view and the phase of the step the key came
/// up in; what it is drawn off its curve stays until it walks again, and a click then walks it
/// onto its curve.
#[test]
fn a_released_walk_stands_at_once_and_keeps_its_offset() {
    let mut most = 0.0f32;
    for yaw in [0.1f32, 0.2, 0.38, 0.55, 0.7, 1.0, 1.2, -0.4] {
        for hold in 20..36 {
            let mut game = close_up_walker(256, Cell::new(100, 100), yaw, &[]);
            forward(&mut game, true);
            walk_without_a_jump(&mut game, hold, "held", |_, _| {});
            let what = format!("release at yaw {yaw}, tick {hold}");
            let kept = release_stands_at_once(&mut game, &what);
            most = most.max(kept);
            let cell = game.world().figure(1).unwrap().cell;
            game.queue(sf_game::Command::Walk {
                figure: 1,
                to: Cell::new(cell.x, cell.y + 8),
                run: true,
            });
            stands_on_its_curve(&mut game, &format!("{what}, then a click"));
        }
    }
    // The owner's accepted remainder: under a cell.
    assert!(
        most > 0.3 && most < 1.0,
        "the largest offset kept was {most} cells"
    );
}

/// The key coming up on any tick of a steer, also the one on which the steer has just ordered
/// its next leg and the sim has not switched to it: that leg is let go too (it used to be walked
/// to its end with the key up), and the avatar stands at once.
#[test]
fn a_walk_released_while_it_steers_stands_at_once() {
    for hold in 30..75 {
        let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
        for x in 91..=97u16 {
            let cell = Cell::new(x, 112);
            let c = game.world().grid.cell(cell).copied().unwrap();
            game.world_for_script().grid.set_dynamic(
                cell,
                c.flags | sf_game::map::cell_flags::BLOCKED,
                c.sector,
                c.path_bits,
            );
        }
        game.world_for_script()
            .blocking_changed(Cell::new(91, 112), Cell::new(97, 112));
        forward(&mut game, true);
        walk_without_a_jump(&mut game, hold, "held", |_, _| {});
        release_stands_at_once(&mut game, &format!("release in the steer, tick {hold}"));
    }
}

/// A held walk that comes to a stop (the map's rim) uses the offset up on the way there.
#[test]
fn a_walk_that_stops_with_the_key_held_stands_on_its_curve() {
    for yaw in [0.1f32, 0.2, 0.38, 0.55, 0.7, -0.2, -0.4, -0.55] {
        for start in 0..4u16 {
            let mut game = close_up_walker(64, Cell::new(32 + start, 40), yaw, &[]);
            forward(&mut game, true);
            walk_without_a_jump(&mut game, 6, "the start", |_, _| {});
            stands_on_its_curve(&mut game, &format!("the rim at yaw {yaw}, x {start}"));
        }
    }
}

/// A click while the avatar is drawn off its curve, the way to the target leading round figures
/// that stay at their work: it arrives on its curve.
#[test]
fn a_detour_to_a_clicked_target_stands_on_its_curve() {
    let wall: Vec<(u16, Cell, u16)> = (0..5)
        .map(|i| (2 + i, Cell::new(87 + i, 125), 26))
        .collect();
    let mut off_at_the_click = 0.0f32;
    for hold in 20..32 {
        let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &wall);
        forward(&mut game, true);
        walk_without_a_jump(&mut game, hold, "held", |_, _| {});
        off_at_the_click = off_at_the_click.max(pull_of(&game));
        // The click's order, the key coming up with it.
        game.queue(sf_game::Command::Walk {
            figure: 1,
            to: Cell::new(87, 132),
            run: true,
        });
        forward(&mut game, false);
        stands_on_its_curve(&mut game, &format!("the click after {hold} ticks"));
        assert_eq!(
            game.world().figure(1).unwrap().cell,
            Cell::new(87, 132),
            "the click's target"
        );
    }
    assert!(
        off_at_the_click > 0.3,
        "the avatar was never off its curve at a click ({off_at_the_click}): the fixture proves nothing"
    );
}

/// A fight that interrupts a held walk: while the hero's job is the fight, the walk's line is
/// not drawn on it (the fighter is drawn where the sim puts it), the drawn offset never grows and
/// no frame of the cut jumps; the held walk resumes when the fight ends.
#[test]
fn a_fight_interrupting_a_held_walk_is_not_drawn_on_the_walk_line() {
    // This test counts sim ticks (`step_once`) and holds each frame's drawn step to one tick of
    // walk, so a frame must add no tick of its own from the real time it took. On a loaded
    // machine one did (the CI run of 86a0b5e4e: the curve moved 0.55 cells, two ticks of run, in
    // "tick 0" of the fight, and the drawn step crossed the 0.6-cell cap); the test clock now
    // stands for every test of this binary (`play::FRAME_TIME`).
    let mut game = close_up_walker(
        256,
        Cell::new(100, 100),
        0.38,
        &[(9, Cell::new(101, 108), 42)],
    );
    {
        let enemy = game.world_for_script().figure_mut(9).unwrap();
        enemy.owner = 2;
        enemy.stats.get_mut(sf_game::AttributeId::Life).base = 500;
        enemy.stats.get_mut(sf_game::AttributeId::Life).used = 0;
    }
    forward(&mut game, true);
    walk_without_a_jump(&mut game, 16, "the walk", |_, _| {});
    let kept = pull_of(&game);
    // The player's attack order on the figure in the way, the walk key still held.
    game.world_for_script().order_attack(1, 9);
    let mut fought = 0;
    let mut most = kept;
    for _ in 0..40 {
        walk_without_a_jump(&mut game, 1, "the fight", |_, _| {});
        let f = game.world().figure(1).unwrap().clone();
        if f.job.id != sf_game::JobId::GOTO {
            fought += 1;
            assert!(
                game.walk_line().is_none(),
                "the fight is drawn on the walk's line (job {})",
                f.job.id.0
            );
            most = most.max(pull_of(&game));
        }
    }
    assert!(fought > 0, "the fight never interrupted the walk");
    assert!(
        most <= kept + 1e-3,
        "the offset grew while the fight cut the walk: {kept} -> {most}"
    );
}

/// The player's attack order ends the walk ("combat cuts it short"): the walk stops at once
/// without a Stop order of ours, the avatar does not slide, and what it is drawn off its curve is
/// kept until the next walk.
#[test]
fn a_walk_cut_short_by_a_fight_stops_and_keeps_its_offset() {
    let mut game = close_up_walker(
        256,
        Cell::new(100, 100),
        0.38,
        &[(9, Cell::new(106, 106), 42)],
    );
    {
        let enemy = game.world_for_script().figure_mut(9).unwrap();
        enemy.owner = 2;
        enemy.stats.get_mut(sf_game::AttributeId::Life).base = 500;
        enemy.stats.get_mut(sf_game::AttributeId::Life).used = 0;
    }
    forward(&mut game, true);
    walk_without_a_jump(&mut game, 24, "the walk", |_, _| {});
    let kept = pull_of(&game);
    assert!(
        kept > 0.2,
        "the avatar was on its curve at the cut ({kept})"
    );
    // The click: the attack is the order and the walk key comes up with it.
    forward(&mut game, false);
    game.world_for_script().order_attack(1, 9);
    let mut most = kept;
    let mut last = drawn_and_curve(&game);
    for t in 0..60 {
        walk_without_a_jump(&mut game, 1, "the fight", |_, _| {});
        let now = drawn_and_curve(&game);
        let f = game.world().figure(1).unwrap().clone();
        // While the sim's own walk curve does not move, the drawn body must not either.
        if (now.1[0] - last.1[0]).abs() < 1e-4 && (now.1[1] - last.1[1]).abs() < 1e-4 {
            assert!(
                (now.0[0] - last.0[0]).abs() < 1e-3 && (now.0[1] - last.0[1]).abs() < 1e-3,
                "tick {t}: the standing avatar slid"
            );
        }
        last = now;
        most = most.max(pull_of(&game));
        assert_ne!(
            f.job.id,
            sf_game::JobId::WARRIOR_NOTHING,
            "a Stop was sent for a fight that is not ours"
        );
    }
    assert!(
        most <= kept + 1e-3,
        "the offset grew after the walk was cut: {kept} -> {most}"
    );
}

/// A lasting block: a wall across the way that the walk cannot pass and cannot steer round. The
/// avatar stands at it, does not slide, and keeps what it is drawn off its curve (the owner's rule
/// for a walk that ends without the key coming up); the key coming up then changes nothing.
#[test]
fn a_walk_stopped_by_a_wall_keeps_its_offset_and_does_not_slide() {
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
    for x in 60..=140u16 {
        let cell = Cell::new(x, 118);
        let c = game.world().grid.cell(cell).copied().unwrap();
        game.world_for_script().grid.set_dynamic(
            cell,
            c.flags | sf_game::map::cell_flags::BLOCKED,
            c.sector,
            c.path_bits,
        );
    }
    game.world_for_script()
        .blocking_changed(Cell::new(60, 118), Cell::new(140, 118));
    forward(&mut game, true);
    // Walk until the avatar has stood at the wall for 25 ticks (a step takes at most five).
    let mut still = 0;
    let mut last = game.world().figure(1).unwrap().cell;
    let mut kept = 0.0;
    for _ in 0..300 {
        walk_without_a_jump(&mut game, 1, "to the wall", |_, _| {});
        let cell = game.world().figure(1).unwrap().cell;
        still = if cell == last { still + 1 } else { 0 };
        last = cell;
        if still == 25 {
            kept = pull_of(&game);
            break;
        }
    }
    assert_eq!(still, 25, "the walk never stood at the wall");
    // Standing: the drawn body moves only with the sim's curve, and the offset never grows.
    let mut most = kept;
    for _ in 0..30 {
        let before = drawn_and_curve(&game);
        walk_without_a_jump(&mut game, 1, "at the wall", |_, _| {});
        let now = drawn_and_curve(&game);
        if (now.1[0] - before.1[0]).abs() < 1e-4 && (now.1[1] - before.1[1]).abs() < 1e-4 {
            assert!(
                (now.0[0] - before.0[0]).abs() < 1e-3 && (now.0[1] - before.0[1]).abs() < 1e-3,
                "the standing avatar slid"
            );
        }
        most = most.max(pull_of(&game));
    }
    assert!(
        most <= kept + 1e-3,
        "the offset grew at the wall: {kept} -> {most}"
    );
    // The key coming up: nothing is left of the walk to stop, and the offset stays.
    forward(&mut game, false);
    walk_without_a_jump(&mut game, 10, "after the release", |_, _| {});
    assert!(
        (pull_of(&game) - kept).abs() < 1e-3,
        "the release changed the offset: {kept} -> {}",
        pull_of(&game)
    );
}

/// A figure that is not the avatar walks in a new outfit (the sim redraws its node): it keeps the
/// motion it is drawn with instead of snapping onto its cell.
#[test]
fn another_figures_new_outfit_keeps_its_drawn_motion() {
    let mut game = close_up_walker(
        256,
        Cell::new(100, 100),
        0.0,
        &[(2, Cell::new(120, 120), 42)],
    );
    game.world_for_script()
        .order_walk(2, Cell::new(120, 150), true);
    for _ in 0..8 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    let mut last = game.motion_of(2).unwrap().position();
    let mut most: f32 = 0.0;
    for t in 0..40 {
        if t % 5 == 0 {
            if let Some(f) = game.world_for_script().figure_mut(2) {
                f.equipment[1] = 1 + (t / 5) as u16;
            }
        }
        game.step_once();
        game.frame(VIEWPORT);
        let now = game.motion_of(2).unwrap().position();
        most = most.max((now[0] - last[0]).hypot(now[1] - last[1]));
        last = now;
    }
    let cell = game.world().figure(2).unwrap().cell;
    let off = (last[0] - f32::from(cell.x)).hypot(last[1] - f32::from(cell.y));
    assert!(
        most < 0.45,
        "a new outfit moved the figure {most} cells in a tick"
    );
    assert!(
        off > 0.1,
        "the figure is drawn on its cell ({off}): the fixture proves nothing"
    );
}

/// The steer round an obstacle takes the body off the walk's line and gives it back: neither
/// switch may move the drawn body at once.
#[test]
fn the_steer_round_an_obstacle_never_teleports_the_drawn_body() {
    for blocked_row in [112u16, 113, 114, 115, 116] {
        let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
        // A short bar across the slanted line.
        for x in 91..=97u16 {
            let cell = Cell::new(x, blocked_row);
            let c = game.world().grid.cell(cell).copied().unwrap();
            game.world_for_script().grid.set_dynamic(
                cell,
                c.flags | sf_game::map::cell_flags::BLOCKED,
                c.sector,
                c.path_bits,
            );
        }
        game.world_for_script()
            .blocking_changed(Cell::new(91, blocked_row), Cell::new(97, blocked_row));
        forward(&mut game, true);
        let mut steered = false;
        walk_without_a_jump(&mut game, 120, "round the bar", |game, _| {
            steered |= game.walk_evading();
        });
        assert!(steered, "row {blocked_row}: the walk never steered");
    }
}

/// The close-up walk's drawn body is the exact projection on the line the order was issued along
/// (ours, CAM-01-14): the sim walks cells and the step check owns every step, but the body the
/// player sees travels straight along the view's forward instead of along the cell staircase.
#[test]
fn the_close_up_walk_is_drawn_on_the_cameras_forward() {
    // About 22 degrees east of north: a slope no cell step can draw straight. Open ground all
    // the way: a walk that nears its end leaves its line to stand on its curve (the rim's test).
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.38, &[]);
    game.camera.yaw = 0.38;
    let (sin, cos) = game.camera.yaw.sin_cos();
    let dir = [-sin, cos];
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    let start = game.motion_of(1).unwrap().position();
    let mut worst_drawn: f32 = 0.0;
    let mut worst_curve: f32 = 0.0;
    let mut last_along = f32::MIN;
    let mut travelled: f32 = 0.0;
    for _ in 0..120 {
        game.step_once();
        game.frame(VIEWPORT);
        let curve = game.motion_of(1).unwrap().position();
        let drawn = game.drawn_point(1, curve);
        let (dx, dy) = (drawn[0] - start[0], drawn[1] - start[1]);
        let along = dx * dir[0] + dy * dir[1];
        let off = (dx * dir[1] - dy * dir[0]).abs();
        worst_drawn = worst_drawn.max(off);
        let (rx, ry) = (curve[0] - start[0], curve[1] - start[1]);
        worst_curve = worst_curve.max((rx * dir[1] - ry * dir[0]).abs());
        assert!(
            along >= last_along - 1e-4,
            "the drawn body went backwards along the line: {last_along} -> {along}"
        );
        last_along = along;
        assert!(
            game.walk_off_line().is_some_and(|off| off < 1e-3),
            "the probe reads the drawn body off the line: {:?} at cell {:?}",
            game.walk_off_line(),
            game.world().figure(1).map(|f| f.cell),
        );
        travelled = along;
    }
    assert!(travelled > 25.0, "the walk covered only {travelled} cells");
    assert!(
        worst_drawn < 1e-3,
        "the drawn body strays {worst_drawn} cells from the camera's forward"
    );
    assert!(
        worst_curve > 0.05,
        "the cell curve is straight: the test proves nothing ({worst_curve})"
    );
    assert!(travelled > 3.0, "the hero walked {travelled} cells");
}

/// A wall in front of the close-up walk ends the leg there: the sim never stands on a blocked
/// cell, the body never creeps into the wall, and the drawn line does not drag the body through
/// ground the step check refused (CAM-01-14, PATH-01-08).
#[test]
fn the_close_up_walk_stops_at_a_wall_without_being_drawn_through_it() {
    let mut game = drill();
    for y in 0..64 {
        let cell = Cell::new(37, y);
        if let Some(c) = game.world().grid.cell(cell).copied() {
            game.world_for_script().grid.set_dynamic(
                cell,
                c.flags | sf_game::map::cell_flags::BLOCKED,
                c.sector,
                c.path_bits,
            );
        }
    }
    game.world_for_script()
        .blocking_changed(Cell::new(37, 0), Cell::new(37, 63));
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person);
    // Nearly east, so the walk runs into the wall with a slight slant.
    game.camera.yaw = -1.47;
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    for _ in 0..120 {
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap().clone();
        let blocked = game.world().grid.flags(f.cell) & sf_game::map::cell_flags::BLOCKED != 0;
        assert!(!blocked, "the hero stood on a blocked cell at {:?}", f.cell);
    }
    let end = game.world().figure(1).unwrap().cell;
    assert!(end.x < 37, "the wall stopped the hero: {end:?}");
    // The body is held where it stopped: no creep into the wall over the next second.
    let before = game.motion_of(1).unwrap().position();
    for _ in 0..10 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    let after = game.motion_of(1).unwrap().position();
    let creep = (after[0] - before[0]).hypot(after[1] - before[1]);
    assert!(
        creep < 1e-3,
        "the drawn body crept {creep} cells into the wall"
    );
}

/// walkcam29: an obstacle met far from where the walk's line began is steered round forwards.
/// The steer's aim was sampled from the line's origin, so after a long walk it ordered a step
/// back toward the start and the avatar swung about "every now and then" (Greyfell, a one-tick
/// steer every eight ticks).
#[test]
fn a_steer_met_far_along_a_walk_never_aims_backwards() {
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.0, &[]);
    forward(&mut game, true);
    for _ in 0..80 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    let me = game.world().figure(1).unwrap().cell;
    assert!(me.y > 110, "the walk went south: {me:?}");
    // A tree on the walk's line two cells ahead.
    let tree = Cell::new(me.x, me.y + 2);
    let c = game.world().grid.cell(tree).copied().unwrap();
    game.world_for_script().grid.set_dynamic(
        tree,
        c.flags | sf_game::map::cell_flags::BLOCKED,
        c.sector,
        c.path_bits,
    );
    game.world_for_script().blocking_changed(tree, tree);
    let mut steered = false;
    let mut last = me;
    for tick in 0..60 {
        game.step_once();
        game.frame(VIEWPORT);
        steered |= game.walk_evading();
        let f = game.world().figure(1).unwrap();
        assert!(
            f.job.id != sf_game::JobId::GOTO || f.job.walk_to.1 >= f.cell.y,
            "tick {tick}: the walk aims behind the walker: {:?} from {:?}",
            f.job.walk_to,
            f.cell
        );
        assert!(
            f.cell.y >= last.y,
            "tick {tick}: stepped back {last:?} -> {:?}",
            f.cell
        );
        last = f.cell;
    }
    assert!(
        steered,
        "the tree was never steered round: the fixture proves nothing"
    );
    assert!(
        last.y > tree.y,
        "the walk never got past the tree: {last:?}"
    );
}

/// walkcam29: a view turned while the walk key is held re-aims the running walk job (round 30's
/// rule). Every turn past the line's tolerance used to order a new job, one a tick of mouse look,
/// each replacing the job at the end of the step; only the keys do that, not a right-click walk.
#[test]
fn a_view_turned_under_a_held_key_never_orders_a_new_walk() {
    let mut game = close_up_walker(256, Cell::new(100, 100), 0.0, &[]);
    forward(&mut game, true);
    for _ in 0..12 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    for tick in 0..60 {
        game.camera.yaw += 0.05;
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap();
        assert!(
            f.job.id == sf_game::JobId::GOTO
                && f.next_job.flags & sf_game::job::job_flags::MANUAL_JOB_CHANGE == 0,
            "tick {tick}: a new job {:?} -> {:?}",
            f.job,
            f.next_job
        );
    }
    forward(&mut game, false);
    for _ in 0..12 {
        game.step_once();
        game.frame(VIEWPORT);
    }
    let f = game.world().figure(1).unwrap();
    assert_ne!(f.job.id, sf_game::JobId::GOTO, "the release stops the walk");
}

/// walkcam29: the close-up's pivot stands on the terrain under the drawn avatar (`0x007DD2E0`
/// sets the placement's height with `0x0087BC50`; `0x0086E2F0` reads it), so it does not step
/// when the avatar crosses into another cell. The ramp rises 630 raw per cell, the steepest
/// Greyfell relief near the start (scenario `camera25_slope`, (82,277): 1260 over two cells).
#[test]
fn the_close_up_pivot_does_not_step_at_a_cell_crossing_on_a_steep_slope() {
    const RISE: u16 = 630;
    let mut game = close_up_walker(128, Cell::new(40, 40), 0.0, &[]);
    for y in 0..128u16 {
        for x in 0..128u16 {
            let raw = 1000 + RISE * y.saturating_sub(40).min(60);
            game.live.heights.set_raw(x, y, raw);
        }
    }
    game.frame(VIEWPORT);
    forward(&mut game, true);
    let sample = |game: &Game| {
        let (drawn, _) = drawn_and_curve(game);
        let (_, _, ground) = sf_render::drawn_position(&game.live.heights, drawn);
        (drawn, ground, game.camera.pivot_z)
    };
    let slope = f32::from(RISE) * sf_render::std_camera::HEIGHT_UNIT;
    let mut last = sample(&game);
    let mut crossings = 0;
    let mut cell = game.world().figure(1).unwrap().cell;
    for frame in 0..300 {
        // Three frames a tick, as a window draws them.
        if frame % 3 == 0 {
            game.step_once();
        }
        game.frame(VIEWPORT);
        let now = sample(&game);
        let moved = (now.0[0] - last.0[0]).hypot(now.0[1] - last.0[1]);
        assert!(
            (now.2 - now.1 - 2.0).abs() < 1e-3,
            "frame {frame}: pivot {} over ground {}",
            now.2,
            now.1
        );
        assert!(
            (now.2 - last.2).abs() <= slope * moved * 1.5 + 1e-3,
            "frame {frame}: the pivot jumped {} while the avatar moved {moved} cells",
            now.2 - last.2
        );
        let at = game.world().figure(1).unwrap().cell;
        crossings += u32::from(at != cell);
        cell = at;
        last = now;
    }
    assert!(crossings > 10, "only {crossings} cells crossed");
}

/// An obstacle in the close-up walk's way is steered around, not ground into (ours, the owner's
/// round-33 finding): on contact the leg turns off the obstacle at walk pace - the run clip
/// drops to the walk - and once the obstacle is rounded the walk resumes at run pace along the
/// view. The step check stays the authority: the hero never stands on blocked ground.
#[test]
fn the_close_up_walk_steers_around_an_obstacle_at_walk_pace() {
    let mut game = drill();
    // Whole life, so the low-life retreat clip does not stand in for the walk clip here.
    game.world_for_script()
        .figure_mut(1)
        .unwrap()
        .stats
        .get_mut(sf_game::AttributeId::Life)
        .base = 50;
    // Two trees across the hero's way; it faces +x, so holding W walks it east into them.
    for cell in [Cell::new(37, 32), Cell::new(37, 33)] {
        let c = game.world().grid.cell(cell).copied().unwrap();
        game.world_for_script().grid.set_dynamic(
            cell,
            c.flags | sf_game::map::cell_flags::BLOCKED,
            c.sector,
            c.path_bits,
        );
    }
    game.world_for_script()
        .blocking_changed(Cell::new(37, 31), Cell::new(37, 34));
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    // Due east, so the trees stand dead ahead.
    game.camera.yaw = -std::f32::consts::FRAC_PI_2;
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
    );
    let mut steered = false;
    let mut walked = false;
    let mut resumed = false;
    let mut trace = Vec::new();
    for _ in 0..240 {
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap();
        let blocked = game.world().grid.flags(f.cell) & sf_game::map::cell_flags::BLOCKED != 0;
        assert!(!blocked, "the hero stood on a blocked cell at {:?}", f.cell);
        // The drawn clip follows the job's run flag (FIG-JOB-T4 rule 7): the steer drops it
        // (walk pace, the slower walk animation), the resume brings it back.
        let running = f.job.flags & sf_game::job::job_flags::RUN_MODE != 0;
        trace.push(format!(
            "{:?} ev {} to {:?} run {running} t {}",
            f.cell,
            game.walk_evading(),
            f.job.walk_to,
            game.sim_tick()
        ));
        if game.walk_evading() {
            steered = true;
            walked |= f.job.id == sf_game::JobId::GOTO && !running;
        } else if steered {
            resumed |= f.job.id == sf_game::JobId::GOTO && running;
        }
        if f.cell.x > 37 {
            break;
        }
    }
    let f = game.world().figure(1).unwrap();
    assert!(
        steered && walked,
        "the walk never dropped to the walk clip on contact (cell {:?}, job {})",
        f.cell,
        f.job.id.0
    );
    assert!(
        resumed,
        "the steer never resumed the run along the view {trace:#?}"
    );
    assert!(
        f.cell.x > 37,
        "the hero never got past the trees: {:?}",
        f.cell
    );
}

/// A click reaches at most [`PICK_MAX_METRES`] into the world (ours, the owner's round-33
/// finding): a figure on the far side of the map is not picked however exactly its drawn dot
/// sits under the cursor, while a near one still is.
#[test]
fn a_pick_reaches_at_most_a_hundred_metres() {
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(128, 128),
            ..Figure::default()
        },
    );
    world.insert(
        2,
        Figure {
            owner: 1,
            // Two cells off the avatar's line: the close-up camera stands right behind the
            // avatar, and the pick is a ray (INPUT-01-34), so a figure straight behind the
            // avatar's body is behind it for the pick as it is for the eye.
            cell: Cell::new(131, 130),
            ..Figure::default()
        },
    );
    world.insert(
        3,
        Figure {
            owner: 1,
            cell: Cell::new(208, 128),
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.camera.step = 0;
    for _ in 0..3 {
        send(&mut game, LiveEvent::Wheel(1.0));
    }
    assert!(game.camera.third_person, "the wheel hands over");
    // The view faces +x: figure 2 is 3 cells ahead, figure 3 is 80 cells (112 m) ahead on the
    // same line, drawn near the middle of the close-up window.
    game.camera.yaw = -std::f32::consts::FRAC_PI_2;
    game.refresh_view();
    let far = game
        .screen_of(3, VIEWPORT)
        .expect("the far figure is on screen");
    let near = game
        .screen_of(2, VIEWPORT)
        .expect("the near figure is on screen");
    assert!(
        game.figure_under(far, VIEWPORT).is_none(),
        "the far figure was picked at {far:?}"
    );
    assert_eq!(
        game.figure_under(near, VIEWPORT),
        Some(2),
        "the near figure was not picked at {near:?}"
    );
}

#[test]
fn the_pitch_of_the_look_stays_in_its_range() {
    let mut cam = StdCamera::at_cell(10, 10);
    cam.enter_third_person(HeroPose {
        position: cam.target,
        facing: [1.0, 0.0],
    });
    cam.rotate(0.0, 1.0e6, 1.0);
    assert!((cam.look_pitch - (-85.0f32).to_radians()).abs() < 1e-5);
    cam.rotate(0.0, -1.0e6, 1.0);
    assert!((cam.look_pitch - 20.0f32.to_radians()).abs() < 1e-5);
}

#[test]
fn a_projected_point_is_picked_back_by_its_pixel() {
    let game = drill();
    let px = game
        .view
        .project(
            sf_render::math::Vec3::new(32.0 * 1.4, 32.0 * 1.4, 0.0),
            VIEWPORT.0,
            VIEWPORT.1,
        )
        .unwrap();
    let cell = pick_terrain(
        &game.view,
        &game.live.heights,
        px.0,
        px.1,
        VIEWPORT.0,
        VIEWPORT.1,
    )
    .unwrap();
    assert!(
        cell.0.abs_diff(32) <= 1 && cell.1.abs_diff(32) <= 1,
        "{cell:?}"
    );
}

fn count_colours(frame: &sf_render::gpu::Frame) -> usize {
    frame
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect::<BTreeSet<_>>()
        .len()
}

/// Greyfell offscreen with the install's art: textured terrain, skinned figures posed from
/// their jobs. Writes the PNG under `.openforce-runs/m-a-l4b/`.
/// RENDER-05-I6: the app replaces the map's placements with the world's object table; the scene it
/// builds must still hold the map's scattered ground foliage (bushes, ferns, flowers, mushrooms),
/// which the world's table does not carry.
#[test]
fn the_apps_scene_keeps_the_scattered_ground_foliage() {
    let (Some(install), Some(map)) = (
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        greyfell(),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let loaded = load_world(&map, Some(&install)).unwrap();
    let world = loaded.world;
    let (art, doc) = open_art(&map, Some(&install));
    let (art, doc) = (art.expect("art opens"), doc.unwrap());
    let live_art =
        LiveArt::from_map(&art, &doc).with_world_placements(render_placements(&world), &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let adorn = live
        .scene
        .nodes
        .iter()
        .filter(|n| n.label.starts_with("adorn "))
        .count();
    assert!(adorn > 5_000, "the scene holds {adorn} scattered plants");
    // Every kind the generator places has nodes: none is dropped by a failed mesh load.
    let drawn: std::collections::BTreeSet<u16> = live
        .scene
        .nodes
        .iter()
        .filter_map(|n| {
            n.label
                .strip_prefix("adorn ")?
                .split(' ')
                .next()?
                .parse()
                .ok()
        })
        .collect();
    let placed: std::collections::BTreeSet<u16> = sf_render::objects::scatter_placements(&doc)
        .iter()
        .filter_map(|p| match p.kind {
            sf_render::objects::PlacedKind::Object(id) => Some(id),
            sf_render::objects::PlacedKind::Building(_) => None,
        })
        .collect();
    assert_eq!(drawn, placed, "kinds placed but not drawn");
}

/// BUILD-DOUBLE: after a load every building is drawn by one body, whatever its state, and one
/// that changes hands keeps one (RTS-01-22). A finished building of the player used to stand in
/// the scene twice: once from the map's placements, once from its construction.
#[test]
fn every_loaded_building_is_drawn_once() {
    use sf_game::rts::construction::{building_flags, BuildingRecord};
    let (Some(install), Some(map)) = (
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        greyfell(),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let mut loaded = load_world(&map, Some(&install)).unwrap();
    // What a save brings back, the hut (kind 4) and the smelting works with its moving part (15):
    // finished, half built, damaged; and one nobody owns yet.
    let states = [
        (4u8, 1u16, 0u16, 100u16),
        (4, 1, 30, 100),
        (4, 1, 0, 20),
        (4, 0, 0, 100),
        (15, 1, 0, 100),
    ];
    let mut ours = Vec::new();
    for (n, (kind, owner, build_up, health)) in states.into_iter().enumerate() {
        let index = 900 + n as u16;
        let cell = Cell::new(186 + 6 * n as u16, 262);
        loaded
            .world
            .buildings
            .insert(index, sf_game::buildings::Building { cell, owner, kind });
        loaded.world.rts.records.insert(
            index,
            BuildingRecord {
                cell,
                owner,
                kind,
                health,
                build_up,
                build_max: 60,
                flags: if build_up == 0 {
                    building_flags::COMPLETE
                } else {
                    0
                },
                ..BuildingRecord::default()
            },
        );
        ours.push((index, kind, cell));
    }
    let (art, doc) = open_art(&map, Some(&install));
    let (art, doc) = (art.expect("art opens"), doc.unwrap());
    let live_art =
        LiveArt::from_map(&art, &doc).with_world_placements(render_placements(&loaded.world), &doc);
    let hero = choose_hero(&mut loaded.world, None, loaded.start_point, loaded.avatar).unwrap();
    let live = build_live_scene_with(&loaded.world, Some(hero), Some(&live_art)).unwrap();
    let mut game = Game::new(loaded.world, live, hero, false);
    game.attach_art(Some(art), sf_render::HeroLook::default());
    sf_render::collapse::set_pieces(true);
    let drawn = |game: &Game, kind: u8, cell: Cell| {
        let label = format!("building {kind} at {},{}", cell.x, cell.y);
        let shown = |n: usize| {
            let node = &game.live.scene.nodes[n];
            // A hidden node's transform has a zero first row. The shadow maps draw these same
            // nodes, so one shown body is one shadow.
            let t = game.live.base_transforms[n].0;
            t[0][0] != 0.0
                && (node.label == label
                    || node.label.starts_with("buildup ")
                        && (t[3][0] / 1.4 - f32::from(cell.x)).abs() < 3.0)
        };
        let nodes = game.live.scene.nodes.len();
        let labelled = game.live.scene.nodes.iter().filter(|n| n.label == label);
        ((0..nodes).filter(|n| shown(*n)).count(), labelled.count())
    };
    game.warm_first_buildings();
    game.step_once();
    for (index, kind, cell) in &ours {
        assert_eq!(drawn(&game, *kind, *cell), (1, 1), "building {index}");
        // One click target of the drawn body's height, whatever the parts look has hidden.
        let owned = game.world.rts.records[index].owner != sf_game::buildings::NO_OWNER;
        assert_eq!(
            game.building_at(*cell),
            owned.then_some(*index),
            "picked at building {index}"
        );
        assert!(game.building_height(*kind) > 1.0, "height of {kind}");
    }
    // Taken by the player, lost, and taken again.
    for owner in [1u16, 0, 2, 1] {
        let (index, kind, cell) = ours[3];
        game.world.rts.records.get_mut(&index).unwrap().owner = owner;
        game.step_once();
        assert_eq!(drawn(&game, kind, cell), (1, 1), "in the hands of {owner}");
    }
}

/// Round 23 (`monumentdata23`): the scene draws each map special **once**, at its own cell. The
/// shipped `0x1E` records are unique per cell and off the water (the `sf-game` corpus test
/// `monument_data`), so a monument seen twice — the owner's 2026-11-27 sighting — would be a
/// scene duplication: this pins the two maps the sighting can be: Greyfell's human monument
/// (0x303 at 194,293) and Liannon's hero monument (0x309 at 131,124).
#[test]
fn the_monuments_are_drawn_once_each() {
    let (Some(install), Some(corpus)) = (
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    for (relative, kind, cell) in [
        (
            "map/campaign/000_Greyfell.map",
            0x303u16,
            Cell::new(194, 293),
        ),
        (
            "map/campaign/001_liannon.map",
            0x309u16,
            Cell::new(131, 124),
        ),
    ] {
        let map = corpus.join(relative);
        if !map.is_file() {
            eprintln!("skipped: {relative} absent");
            continue;
        }
        let loaded = load_world(&map, Some(&install)).unwrap();
        let world = loaded.world;
        assert!(
            world
                .rts
                .monuments
                .values()
                .any(|m| m.kind == kind && m.cell == cell),
            "{relative} holds the monument 0x{kind:03X} at {cell:?}"
        );
        let (art, doc) = open_art(&map, Some(&install));
        let (art, doc) = (art.expect("art opens"), doc.unwrap());
        let live_art =
            LiveArt::from_map(&art, &doc).with_world_placements(render_placements(&world), &doc);
        let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        let drawn = live
            .scene
            .nodes
            .iter()
            .filter_map(|n| sf_render::objects::parse_object_label(&n.label))
            .filter(|(k, at)| *k == kind && *at == cell)
            .count();
        assert_eq!(
            drawn, 1,
            "{relative}: monument 0x{kind:03X} at {cell:?} drawn {drawn} times"
        );
    }
}

#[test]
fn greyfell_renders_textured_terrain_and_posed_figures() {
    let (Some(install), Some(map)) = (
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        greyfell(),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let loaded = load_world(&map, Some(&install)).unwrap();
    let mut world = loaded.world;
    let (art, doc) = open_art(&map, Some(&install));
    let (art, doc) = (art.expect("art opens"), doc.unwrap());
    let live_art = LiveArt::from_map(&art, &doc);

    // The hero stands beside the densest cluster of unit figures.
    let units: Vec<(u16, Cell)> = world
        .figures()
        .filter(|(_, f)| f.unit_id != 0)
        .map(|(i, f)| (i, f.cell))
        .collect();
    let crowd = |c: Cell| {
        units
            .iter()
            .filter(|(_, o)| o.x.abs_diff(c.x) <= 6 && o.y.abs_diff(c.y) <= 6)
            .count()
    };
    let centre = units
        .iter()
        .map(|(_, c)| *c)
        .max_by_key(|c| crowd(*c))
        .unwrap();
    let hero = choose_hero(
        &mut world,
        None,
        Some(Cell::new(centre.x + 1, centre.y + 1)),
        loaded.avatar,
    )
    .unwrap();
    let live = build_live_scene_with(&world, Some(hero), Some(&live_art)).unwrap();
    let stats = live.scene.stats.clone();
    assert!(stats.textures >= 4, "terrain textures: {}", stats.textures);
    assert!(
        stats.skinned_figures >= 3,
        "model figures: {}",
        stats.skinned_figures
    );
    let mut game = Game::new(world, live, hero, false);
    for _ in 0..8 {
        game.camera
            .zoom(-sf_config::f32(sf_config::camera::KEY_ZOOM_INPUT));
    }

    let near: Vec<u16> = game
        .live
        .figures
        .iter()
        .filter(|f| f.model.is_some() && f.index != hero)
        .map(|f| f.index)
        .filter(|i| {
            game.world.figure(*i).is_some_and(|f| {
                f.cell.x.abs_diff(centre.x) <= 8 && f.cell.y.abs_diff(centre.y) <= 8
            })
        })
        .take(4)
        .collect();
    assert!(near.len() >= 2, "figures near the crowd: {near:?}");
    let Some(idle) = game.offscreen(960, 540).unwrap() else {
        eprintln!("skipped: no wgpu adapter");
        return;
    };
    // Four model figures get a job each: attack, cast, hit and a run.
    let jobs: [(u16, u16, u16, u16); 4] = [
        (40, 0, 5, 10),
        (43, 0, 6, 12),
        (111, 0, 3, 6),
        (38, 0x20, 4, 4),
    ];
    for (index, (job, flags, countdown, length)) in near.iter().zip(jobs) {
        if let Some(f) = game.world.figure_mut(*index) {
            f.job.id = sf_game::JobId(job);
            f.job.flags = flags;
            f.countdown = countdown;
            f.anim_length = length;
            f.direction = sf_game::Direction::new((job % 8) as u8);
        }
    }
    for index in &near {
        game.poses.remove(index);
    }
    let posed = game.offscreen(960, 540).unwrap().unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.openforce-runs/m-a-l4b");
    std::fs::create_dir_all(&dir).unwrap();
    write_png(&dir.join("greyfell_figures.png"), &posed).unwrap();
    write_png(&dir.join("greyfell_idle.png"), &idle).unwrap();
    println!("wrote {}", dir.join("greyfell_figures.png").display());
    assert!(count_colours(&posed) > 500, "{}", count_colours(&posed));
    assert_ne!(idle.rgba8, posed.rgba8, "jobs change the pose");
}

/// The patrols the scripts spawn at ticks 35..40 (SCRIPT-01-T4) are built from the unit
/// table and get skinned nodes in the live scene once they appear; the renderer is handed
/// the new scene after the burst. Writes `.openforce-runs/m-a-l3/greyfell_patrol.png`.
#[test]
fn script_spawned_patrols_get_model_nodes() {
    let (Some(install), Some(map)) = (
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        greyfell(),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let loaded = load_world(&map, Some(&install)).unwrap();
    let mut world = loaded.world;
    assert!(
        world.units.is_some(),
        "the world builder arms the unit table"
    );
    let (art, doc) = open_art(&map, Some(&install));
    let (art, doc) = (art.expect("art opens"), doc.unwrap());
    // The hero two cells east of the first patrol's point (399, 166).
    let hero = choose_hero(&mut world, None, Some(Cell::new(402, 168)), loaded.avatar).unwrap();
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, Some(hero), Some(&live_art)).unwrap();
    drop(live_art);
    let nodes_before = live.scene.nodes.len();
    let mut game = Game::new(world, live, hero, false);
    game.attach_art(Some(art), sf_render::HeroLook::default());
    game.attach_script(ScriptApi::new(&install, 63).expect("script host"));
    let mut rebuilt = None;
    while game.world.tick < 60 {
        game.step_once();
        if let Some(scene) = game.take_scene_change() {
            rebuilt = Some(scene);
        }
    }
    // The node build is budgeted per tick by wall clock (O2-5, SYNC_FIGURES_BUDGET): a loaded
    // machine builds fewer per tick and finishes the backlog on later ticks. By design, so the
    // test settles the backlog with an unlimited budget instead of depending on the clock.
    game.sync_figures_within(std::time::Duration::MAX);
    if let Some(scene) = game.take_scene_change() {
        rebuilt = Some(scene);
    }
    let patrol: Vec<u16> = game
        .world
        .figures()
        .filter(|(_, f)| {
            f.flags & sf_game::spawn::SPAWN_FLAG != 0 && matches!(f.unit_id, 476 | 481 | 482)
        })
        .map(|(i, _)| i)
        .collect();
    assert_eq!(patrol.len(), 30, "six patrol groups of five");
    for slot in &patrol {
        let f = game.world.figure(*slot).unwrap();
        assert!(f.stats.life.max() > 0, "patrol {slot} has stats");
        let fig = game.live.figures.iter().find(|l| l.index == *slot);
        assert!(
            fig.is_some_and(|l| l.model.is_some()),
            "patrol {slot} has a skinned node"
        );
    }
    let scene = rebuilt.expect("the renderer is given the scene with the new nodes");
    assert!(scene.nodes.len() > nodes_before);
    game.director.stop();
    let Some(frame) = game.offscreen(960, 540).unwrap() else {
        eprintln!("skipped: no wgpu adapter");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.openforce-runs/m-a-l3");
    std::fs::create_dir_all(&dir).unwrap();
    write_png(&dir.join("greyfell_patrol.png"), &frame).unwrap();
    println!("wrote {}", dir.join("greyfell_patrol.png").display());
}

/// The owner's round-35 finding: Ctrl + a click on a race's worker icon selects **every**
/// available worker of that race, where a plain click only adds the next one.
#[test]
fn ctrl_click_selects_every_available_worker_of_the_race() {
    use sf_game::rts::task;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    // The hero is no worker.
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        },
    );
    // Three idle human workers of owner 1 (kind 2, standing in job 1 Nothing: the engine counts
    // a worker idle by its current job, 0x00966B7E).
    for (slot, x) in [(2u16, 30u16), (3, 31), (4, 29)] {
        let mut worker = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(x, 30),
            ..Figure::default()
        };
        worker.job.task = task::WORKER;
        worker.job.id = sf_game::JobId::NOTHING;
        world.insert(slot, worker);
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);

    // A plain pick takes only the first available worker; the hero's selection is replaced
    // (0x00A29340 asks for plain workers of the race), a worker selection is extended.
    game.select_many(vec![1]);
    game.select_next_worker(1);
    assert_eq!(game.selection(), [2], "the hero gives way to the worker");
    game.select_next_worker(1);
    assert_eq!(game.selection(), [2, 3], "a further click adds one");

    // Ctrl + a click takes them all, and drops what was selected.
    game.select_many(vec![1]);
    game.select_all_workers(1);
    assert_eq!(
        game.selection().len(),
        3,
        "Ctrl + click selects every available worker"
    );
    for slot in [2u16, 3, 4] {
        assert!(
            game.selection().contains(&slot),
            "worker {slot} is selected"
        );
    }
}

/// UI-01-322 (0x009F1B60): Shift on a hero portrait toggles that hero, Ctrl takes the whole hero
/// group, Ctrl+Shift toggles it, and the avatar's button groups the avatar with the heroes.
#[test]
fn a_portrait_click_groups_the_party() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    // The avatar at slot 1 and two summoned heroes at slots 2 and 3 (places 0 and 1).
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        },
    );
    for (slot, x) in [(2u16, 30u16), (3, 31)] {
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(x, 30),
            ..Figure::default()
        };
        hero.job.task = sf_game::heroes::KIND_HERO;
        world.insert(slot, hero);
    }
    world.heroes.summoned.insert((1, 0), 2);
    world.heroes.summoned.insert((1, 1), 3);
    // A figure of another owner, for the engine's refusal guard (0x00A28D80).
    world.insert(
        4,
        Figure {
            owner: 0,
            cell: Cell::new(20, 20),
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);

    // Plain: the avatar alone.
    game.avatar_button_click(false, false);
    assert_eq!(game.selection(), [1]);
    // Shift on hero place 0 adds it; a second Shift takes it out again.
    game.hero_slot_click(0, true, false);
    assert_eq!(game.selection(), [1, 2], "Shift adds the hero");
    game.hero_slot_click(0, true, false);
    assert_eq!(game.selection(), [1], "Shift again removes it");
    // Ctrl takes the whole hero group, replacing the selection.
    game.hero_slot_click(0, false, true);
    assert_eq!(game.selection(), [2, 3], "Ctrl takes every hero");
    // Ctrl+Shift toggles the group: any of it selected takes all out.
    game.hero_slot_click(0, true, true);
    assert!(game.selection().is_empty(), "Ctrl+Shift removes the group");
    // Ctrl on the avatar takes the avatar and the heroes.
    game.avatar_button_click(false, true);
    assert_eq!(game.selection(), [1, 2, 3], "the avatar groups the party");
    // Ctrl+Shift on the avatar takes the whole party out.
    game.avatar_button_click(true, true);
    assert!(game.selection().is_empty());
    // Another owner's figure selected: the Shift click is refused (0x00A28D80); Ctrl still takes
    // its group.
    game.select_many(vec![4]);
    game.hero_slot_click(0, true, false);
    assert_eq!(
        game.selection(),
        [4],
        "Shift is refused on another owner's selection"
    );
    game.hero_slot_click(0, false, true);
    assert_eq!(
        game.selection(),
        [2, 3],
        "Ctrl replaces it with the hero group"
    );

    // portraitsel132: a left click never centres (no left arm of 0x009F1B60 calls 0x009A0670);
    // the right click centres on the button's figure and keeps the selection.
    game.camera.target = [0.0, 0.0];
    game.hero_slot_click(1, false, false);
    game.hero_slot_click(1, false, false);
    assert_eq!(game.selection(), [3]);
    assert_eq!(game.camera.target, [0.0, 0.0], "a second left click stays");
    assert!(game.quick_select_right_click(sf_ui::HudAction::HeroSlot(0)));
    let cell = sf_render::std_camera::CELL_SIZE;
    assert_eq!(
        game.camera.target,
        [30.0 * cell, 30.0 * cell],
        "hero 2's cell"
    );
    assert_eq!(
        game.selection(),
        [3],
        "the right click leaves the selection"
    );
    // An empty place: nothing moves.
    assert!(game.quick_select_right_click(sf_ui::HudAction::HeroSlot(4)));
    assert_eq!(game.camera.target, [30.0 * cell, 30.0 * cell]);
}

/// INPUT-01-24: a right-button drag holds the pointer where the press was (the engine clips it to
/// one pixel, 0x00912BC0) and shows the scroll cursor once the mouse has moved; the raw travel
/// of the host, not the pointer's own position, drives the pan; the release frees the pointer.
#[test]
fn a_right_drag_pins_the_pointer_and_takes_its_travel_from_the_raw_mouse() {
    use sf_render::PointerLock;
    let mut game = drill();
    let before = game.camera.target;
    at(&mut game, CENTRE);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Free);
    button(&mut game, LiveButton::Right, true);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Pin);
    send(
        &mut game,
        LiveEvent::Motion {
            dx: 20.0,
            dy: -10.0,
        },
    );
    assert_eq!(
        game.context_cursor(VIEWPORT),
        Some(sf_ui::GameCursor::Scroll),
        "the scroll cursor (0x00A35970) once the drag has moved"
    );
    // CAM-01-06 at the far zoom step (speed 1.5): Move(dx * 0.05, dy * -0.05).
    assert!((game.camera.target[0] - (before[0] + 20.0 * 0.05 * 1.5)).abs() < 1e-3);
    assert!((game.camera.target[1] - (before[1] + 10.0 * 0.05 * 1.5)).abs() < 1e-3);
    // Once the host reports raw travel, the pointer's own position says nothing more.
    let after = game.camera.target;
    at(&mut game, (CENTRE.0 + 300.0, CENTRE.1));
    assert_eq!(game.camera.target, after);
    button(&mut game, LiveButton::Right, false);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Free);
    // The next press may take its travel from the pointer again (a host that cannot hold it).
    button(&mut game, LiveButton::Right, true);
    at(&mut game, (CENTRE.0 + 310.0, CENTRE.1));
    assert_ne!(game.camera.target, after);
}

/// 0x00A35CC0 adds the travel up signed: a drag that goes out and comes back is still a click.
#[test]
fn the_click_test_reads_the_net_travel_of_the_drag() {
    let mut game = drill();
    at(&mut game, CENTRE);
    button(&mut game, LiveButton::Right, true);
    send(&mut game, LiveEvent::Motion { dx: 60.0, dy: 0.0 });
    send(&mut game, LiveEvent::Motion { dx: -58.0, dy: 0.0 });
    let press = game.right.unwrap();
    assert!(press.moved && press.travel.0 == 2.0);
    assert!(press.is_click(0.1), "short and back where it began");
    assert!(!press.is_click(0.5), "held too long");
    send(&mut game, LiveEvent::Motion { dx: 40.0, dy: 0.0 });
    assert!(!game.right.unwrap().is_click(0.1), "42 counts net: a drag");
}

/// The middle button and the right+left chord warp the pointer to the window centre and hold it
/// there (0x00A35AA0, 0x00912D70); the rotate cursor shows from the press.
#[test]
fn a_look_holds_the_pointer_at_the_window_centre_and_shows_the_rotate_cursor() {
    use sf_render::PointerLock;
    let mut game = drill();
    at(&mut game, (100.0, 100.0));
    button(&mut game, LiveButton::Middle, true);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Centre);
    assert_eq!(
        game.context_cursor(VIEWPORT),
        Some(sf_ui::GameCursor::Rotate)
    );
    button(&mut game, LiveButton::Middle, false);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Free);
    // The chord: pinned by the right press, centred by the left press, and still held after the
    // left release (the right button is down).
    button(&mut game, LiveButton::Right, true);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Pin);
    button(&mut game, LiveButton::Left, true);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Centre);
    assert_eq!(
        game.context_cursor(VIEWPORT),
        Some(sf_ui::GameCursor::Rotate)
    );
    button(&mut game, LiveButton::Left, false);
    button(&mut game, LiveButton::Right, false);
    assert_eq!(game.frame(VIEWPORT).pointer_lock, PointerLock::Free);
}

/// CUTSCENE-01-16: a cutscene's begin puts the player's tool state away and clears the pointer;
/// its end brings the standard camera back on the avatar.
#[test]
fn a_cutscene_clears_the_pointer_and_hands_the_camera_back_to_the_avatar() {
    let mut world = World::new(MapGrid::flat(128), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(64, 64), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let hero_at = [64.0 * sf_render::std_camera::CELL_SIZE; 2];
    // The player panned far away, holds a key and a button.
    game.camera.target = [10.0, 10.0];
    game.held.set(LiveKey::W, true);
    game.middle_down = true;
    game.cutscene_begin_safeguards();
    assert!(!game.held.is(LiveKey::W), "no key stays held");
    assert!(!game.middle_down && game.right.is_none());
    assert_eq!(
        game.camera.target, hero_at,
        "a camera a screen away comes back"
    );
    // A camera near the avatar is left where the player put it.
    let near = [hero_at[0] + 5.0, hero_at[1]];
    game.camera.target = near;
    game.cutscene_begin_safeguards();
    assert_eq!(game.camera.target, near);
    // The flights leave the focus elsewhere; the end puts it on the avatar.
    game.camera.target = [300.0, 20.0];
    game.cutscene_end_safeguards();
    assert_eq!(game.camera.target, hero_at);
}

/// pt-lia L9: a scroll key held for minutes, and a drag, left the view's target thousands of cells
/// off the map (y = -7915, a blank view). The target now stops at the map's border.
#[test]
fn the_view_target_never_leaves_the_map() {
    let mut world = World::new(MapGrid::flat(128), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(64, 64), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let side = 128.0 * sf_render::std_camera::CELL_SIZE;
    let inside = |t: [f32; 2]| t.iter().all(|a| (0.0..=side).contains(a));
    // Every pan key, each held for a long time (a minute of frames).
    for key in [
        LiveKey::W,
        LiveKey::S,
        LiveKey::A,
        LiveKey::D,
        LiveKey::Up,
        LiveKey::Down,
    ] {
        game.camera.target = [64.0 * sf_render::std_camera::CELL_SIZE; 2];
        game.held.set(key, true);
        for _ in 0..3600 {
            game.camera_inputs(1.0 / 60.0);
        }
        game.held.set(key, false);
        assert!(
            inside(game.camera.target),
            "{key:?} held: the target {:?} left the map",
            game.camera.target
        );
    }
    // A target that already ran away (a save, a script) comes back at the next input.
    game.camera.target = [-7915.0, 3.0e9];
    game.camera_inputs(1.0 / 60.0);
    assert!(inside(game.camera.target), "{:?}", game.camera.target);
}

/// The menu's crew stops at the site's worker places (`Game::site_workers`, RTS-01-37): the hut
/// (2029 `MaxWorkers` 5) takes five of eight idle workers, a kind without places (the crossbow
/// tower's 0) keeps the owner's continuous fill, and the *selected* workers are the placement's
/// own pick, which the capacity does not cut. The r64 build read **8** for the hut here.
#[test]
fn the_menu_crew_stops_at_the_sites_worker_places() {
    use sf_game::rts::{BuildingDef, RtsCatalog};
    let mut game = drill();
    let mut catalog = RtsCatalog::default();
    catalog.buildings.insert(
        4,
        BuildingDef {
            id: 4,
            max_workers: 5,
            ..BuildingDef::default()
        },
    );
    // The tower's row: `MaxWorkers` 0, `WorkerPlaces` 1 in 2029 (O5-21: a crew of one).
    catalog.buildings.insert(
        13,
        BuildingDef {
            id: 13,
            worker_places: 1,
            ..BuildingDef::default()
        },
    );
    game.world_for_script().rts.catalog = Some(std::sync::Arc::new(catalog));
    // Eight idle workers of the player near the site, nothing selected.
    let mut slots = Vec::new();
    {
        let world = game.world_for_script();
        for k in 0..8u16 {
            let mut f = Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(40 + k, 40),
                ..Figure::default()
            };
            f.job.id = sf_game::JobId::NOTHING;
            f.job.task = sf_game::rts::task::WORKER;
            let slot = world.free_slot().unwrap();
            world.insert(slot, f);
            slots.push(slot);
        }
    }
    let site = Cell::new(40, 44);
    assert_eq!(
        game.site_workers(4, site, false).len(),
        5,
        "the hut's five worker places, not the eight idle workers"
    );
    assert_eq!(
        game.site_workers(13, site, false).len(),
        1,
        "a tower's crew is its WorkerPlaces (O5-21), not every idle worker"
    );
    // An explicit pick goes first and is not cut by the capacity: one selected worker plus the
    // four places left.
    game.select(Some(slots[0]));
    let crew = game.site_workers(4, site, true);
    assert_eq!(crew.len(), 5, "the selected worker and the places left");
    assert_eq!(crew[0], slots[0], "the selection leads the crew");
}

/// UIG-17 / SOUND-01-MSG: a building placed by the build-house tool's own ground click speaks
/// message 103 for the representative of the command's figure list (`0x00A367D0`, the work
/// caller that does not test the lone avatar), and only that click does - a plan the window's
/// queue started is silent.
#[test]
fn a_placement_speaks_the_work_order_for_its_builder() {
    use super::rtsplay::{PlaceIntent, PlaceWhat};
    let mut game = drill();
    let worker = {
        let world = game.world_for_script();
        let mut f = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(40, 40),
            ..Figure::default()
        };
        f.job.id = sf_game::JobId::NOTHING;
        f.job.task = sf_game::rts::task::WORKER;
        let slot = world.free_slot().unwrap();
        world.insert(slot, f);
        slot
    };
    let placed = |site: u16| sf_game::Placement {
        player: 1,
        kind: 4,
        cell: Cell::new(42, 40),
        angle: 0,
        site: Ok(site),
    };
    // The tool's click: the accepted placement's representative answers (message 103).
    game.rts.place_intents.push_back(PlaceIntent {
        what: PlaceWhat::Click { keep_chosen: false },
        crew: 1,
        speaker: Some(worker),
    });
    game.absorb_placed(&placed(0));
    let lines = game.voice_lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    // The line is logged for the listener (the hero); its set is the builder's own: race 1,
    // variant 0, worker category 3 (`a_0103_<set>_<variant>_<category>_<take>`).
    assert_eq!(lines[0].1, game.hero);
    assert!(lines[0].2.starts_with("a_0103_01_0_3_"), "{lines:?}");
    // A queued plan the window started is no tool click: no line (and the queue is drained
    // first, since a waiting line stops the next one).
    let _ = game.take_world_voices();
    game.rts.place_intents.push_back(PlaceIntent {
        what: PlaceWhat::Queued,
        crew: 1,
        speaker: Some(worker),
    });
    game.absorb_placed(&placed(1));
    assert_eq!(game.voice_lines().len(), 1, "the queue stays silent");
}

/// O5-20: a selection bigger than the site's crew keeps the original's "the whole selection
/// builds" while nothing else wants hands, and hands the surplus on (stays idle for the
/// top-up) once a plan waits in the queue; the waiting plans are drawn as numbered flags.
/// RTS-01-104 (ours, owner 11-26), rule 3: a cutscene puts the build tools away and keeps the
/// global queue.
#[test]
fn a_cutscene_keeps_the_queued_plans() {
    use super::rtsplay::QueuedBuild;
    let mut game = drill();
    for x in [50u16, 55] {
        game.rts.build_queue.push_back(QueuedBuild {
            kind: 13,
            cell: Cell::new(x, 44),
            angle: 0,
        });
    }
    let queued = game.build_queue();
    game.rts.placing = Some(13);
    game.rts.build_menu_open = true;
    game.cutscene_begin_safeguards();
    assert_eq!(
        game.build_queue(),
        queued,
        "both plans outlive the cutscene"
    );
    assert_eq!(game.rts_placing(), None, "the armed plan is put away");
    assert!(!game.build_menu_open(), "and the menu is closed");
}

#[test]
fn a_surplus_selection_is_handed_on_and_queued_plans_are_drawn() {
    use super::rtsplay::QueuedBuild;
    use sf_game::rts::{BuildingDef, RtsCatalog};
    let mut game = drill();
    let mut catalog = RtsCatalog::default();
    catalog.buildings.insert(
        13,
        BuildingDef {
            id: 13,
            worker_places: 1,
            ..BuildingDef::default()
        },
    );
    game.world_for_script().rts.catalog = Some(std::sync::Arc::new(catalog));
    let mut slots = Vec::new();
    {
        let world = game.world_for_script();
        for k in 0..3u16 {
            let mut f = Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(40 + k, 40),
                ..Figure::default()
            };
            f.job.id = sf_game::JobId::NOTHING;
            f.job.task = sf_game::rts::task::WORKER;
            let slot = world.free_slot().unwrap();
            world.insert(slot, f);
            slots.push(slot);
        }
    }
    game.select_many(slots.clone());
    let site = Cell::new(40, 44);
    assert_eq!(
        game.site_workers(13, site, true).len(),
        3,
        "nobody else wants hands: the whole selection builds (the original)"
    );
    game.rts.build_queue.push_back(QueuedBuild {
        kind: 13,
        cell: Cell::new(50, 44),
        angle: 0,
    });
    assert_eq!(
        game.site_workers(13, site, true).len(),
        1,
        "a plan waits: only the tower's crew goes, the rest is handed on"
    );
    game.rts.build_queue.push_back(QueuedBuild {
        kind: 13,
        cell: Cell::new(55, 44),
        angle: 0,
    });
    let flags: Vec<usize> = game.trail_summary().iter().map(|t| t.0).collect();
    assert!(
        flags.contains(&2),
        "the two queued plans are two flags: {flags:?}"
    );
}

#[test]
fn the_difficulty_row_sets_the_campaign_worlds_byte() {
    // Owner 2026-11-15 (docs/PARITY.md "Campaign difficulty"; the original has none, 0x00591010):
    // the Game page's Difficulty row (Normal, Low, High) is the campaign's difficulty byte, the
    // engine's bytes of RACE-01-18. On the base `World::difficulty` stays 0 whatever the row says.
    let mut game = drill();
    assert!(!game.world.is_free_game(), "the drill is a campaign world");
    for (row, byte) in [(0, 0u8), (1, 1), (2, 2), (1, 1), (0, 0)] {
        let mut s = game.settings.clone();
        s.set("UserInterface", "GameMode", row);
        game.apply_settings(&s, &sf_game::Rules::default());
        assert_eq!(game.world.difficulty, byte, "row {row}");
    }
    // A free game keeps its lobby's level.
    game.world.set_free_game(true);
    game.world.set_difficulty(2);
    let mut s = game.settings.clone();
    s.set("UserInterface", "GameMode", 1);
    game.apply_settings(&s, &sf_game::Rules::default());
    assert_eq!(game.world.difficulty, 2);
}

/// texswap36: Texture quality acts in play. The first settings of a game only note the tier the
/// scene was made for; a later change of the level (High, Medium, Low) marks the scene for a
/// re-shape and a whole-scene hand-over, and a repeated apply of the same level does not.
#[test]
fn a_texture_quality_change_marks_the_scene_for_a_re_shape() {
    let mut game = drill();
    let rules = sf_game::Rules::default();
    let base = game.settings.clone();
    let level = |value: i32| {
        let mut s = base.clone();
        s.set("Graphic", "TextureLevel", value);
        s
    };
    // The first apply only records the tier.
    game.apply_settings(&level(2), &rules);
    assert!(!game.retier_due, "the first settings re-shape nothing");
    game.apply_settings(&level(2), &rules);
    assert!(!game.retier_due, "the same level changes nothing");
    // Medium: HD off, Low: HD off and the top mip dropped.
    game.apply_settings(&level(1), &rules);
    assert!(game.retier_due, "High -> Medium changes the files");
    game.retier_due = false;
    game.apply_settings(&level(0), &rules);
    assert!(game.retier_due, "Medium -> Low changes the sampler");
    game.retier_due = false;
    game.apply_settings(&level(2), &rules);
    assert!(game.retier_due, "Low -> High changes both");
    // The switch is handed over as a whole scene the old renderer draws through, and ends when
    // its upload is reported (a game without art has only the sampler to change).
    assert!(game.retier_busy());
    let scene = game.take_scene_growth().expect("a scene for the switch");
    assert!(scene.tier_switch && scene.delta_base.is_none());
    assert!(game.retier_busy(), "the batch is on its way to the GPU");
    sf_render::LiveApp::scene_uploaded(&mut game, scene.textures.len());
    assert!(!game.retier_busy(), "the upload ended the switch");
    assert!(
        game.take_scene_growth().is_none(),
        "nothing more to hand over"
    );
}

/// The order-stagger row is world state, so it travels as a command like every other world write
/// (MP-01-17): `apply_settings` queues `Command::SetOrderStagger`, and a single game applies it on
/// the spot - the world has the row before the next tick.
#[test]
fn the_order_stagger_row_reaches_the_world_as_a_command() {
    let mut game = drill();
    let mut s = game.settings.clone();
    s.set("Game", "OrderStagger", 1);
    game.apply_settings(&s, &sf_game::Rules::default());
    assert!(game.world.order_stagger(), "row 1: the world spreads plans");
    s.set("Game", "OrderStagger", 0);
    game.apply_settings(&s, &sf_game::Rules::default());
    assert!(
        !game.world.order_stagger(),
        "row 0: the engine's rule, plans at once"
    );
}

/// The `openforce play` setup gives the opening hero the spell bar the creation left with it
/// (SPELL-01-03) before the window opens: session setup, not a click (MP-01-17).
#[test]
fn the_play_setup_gives_the_opening_hero_its_spell_book() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = choose_hero_with_book(
        &mut world,
        None,
        Some(Cell::new(20, 20)),
        None,
        &[14, 19, 2001],
    )
    .unwrap();
    assert_eq!(world.spellbook(hero), &[14u16, 19, 2001][..]);
}

/// The owner's finding (2026-11-15): Ctrl + a click on a worker selected the workers **and the
/// artisans** (workers that took up a trade at a building) - they share unit row 0. The engine's
/// worker test is the figure's kind alone (0x006C4DD0 == 2; the race buttons count the same way,
/// 0x009E5380), so a type grab off a worker takes workers only, and the selected label counts
/// workers only. Base value: the grab returned all five figures, the label 5.
#[test]
fn a_type_grab_off_a_worker_leaves_the_artisans_out() {
    use sf_game::rts::task;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        },
    );
    // Three plain workers and two artisans (tasks 3 and 5: employed workers) side by side.
    for (slot, x, kind) in [
        (2u16, 30u16, task::WORKER),
        (3, 31, task::WORKER),
        (4, 29, task::WORKER),
        (5, 28, 3),
        (6, 27, 5),
    ] {
        let mut f = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(x, 30),
            ..Figure::default()
        };
        f.job.task = kind;
        world.insert(slot, f);
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.select_unit_near(2);
    let mut got = game.selection().to_vec();
    got.sort_unstable();
    assert_eq!(got, vec![2, 3, 4], "workers only, no artisans");
    let slots = game.worker_slots();
    let human = slots.iter().flatten().find(|s| s.race == 1).unwrap();
    assert_eq!(human.selected, 3, "the selected label counts the workers");
    // An artisan grab takes the artisans of its own trade.
    game.select_unit_near(5);
    assert_eq!(game.selection().to_vec(), vec![5]);
}

/// INPUT-01-12 (0x0096A842, 0x00967331): the Ctrl click's group. On the avatar the avatar and the
/// living heroes, on a hero the heroes, else the own figures of the same unit row within 30 cells
/// of the view's centre, wherever the clicked one stands; Alt leaves the waiting ones out.
#[test]
fn a_ctrl_click_takes_the_party_or_the_type_around_the_view() {
    use sf_game::figure::{figure_flags, KIND_AVATAR, KIND_UNIT};
    let mut world = World::new(MapGrid::flat(128), JobTable::from_millis(&[]));
    let mut put = |slot: u16, owner: u16, unit: u16, kind: u8, x: u16| {
        let mut f = Figure {
            owner,
            unit_id: unit,
            cell: Cell::new(x, 60),
            ..Figure::default()
        };
        f.job.task = kind;
        f.job.id = sf_game::JobId(if slot == 8 { 14 } else { 1 });
        world.insert(slot, f);
    };
    put(1, 1, 0, KIND_AVATAR, 60);
    put(2, 1, 0, sf_game::heroes::KIND_HERO, 61);
    put(3, 1, 0, sf_game::heroes::KIND_HERO, 62);
    put(4, 1, 0, sf_game::heroes::KIND_HERO, 63);
    // The clicked unit, one 30 cells from the view, one 31 cells away, another row, an enemy.
    put(5, 1, 540, KIND_UNIT, 64);
    put(6, 1, 540, KIND_UNIT, 90);
    put(7, 1, 540, KIND_UNIT, 91);
    put(8, 1, 540, KIND_UNIT, 40);
    put(9, 1, 541, KIND_UNIT, 65);
    put(10, 2, 540, KIND_UNIT, 66);
    for (place, figure) in [(0u8, 2u16), (1, 3), (4, 4)] {
        world.heroes.summoned.insert((1, place), figure);
    }
    world.figure_mut(3).unwrap().flags |= figure_flags::DEAD;
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    let cell = sf_render::std_camera::CELL_SIZE;
    game.camera.target = [60.5 * cell, 60.5 * cell];
    let sorted = |game: &Game| {
        let mut s = game.selection().to_vec();
        s.sort_unstable();
        s
    };
    game.select_with_group(&[1], false);
    assert_eq!(
        sorted(&game),
        vec![1, 2, 4],
        "the avatar and its living heroes"
    );
    game.select_with_group(&[2], false);
    assert_eq!(sorted(&game), vec![2, 4], "the heroes without the avatar");
    game.select_with_group(&[5], true);
    assert_eq!(
        sorted(&game),
        vec![2, 4, 5, 6, 8],
        "Ctrl+Shift adds the type"
    );
    game.select_with_group(&[7], false);
    assert_eq!(
        sorted(&game),
        vec![5, 6, 7, 8],
        "the clicked figure is always taken, the search stays around the view"
    );
    game.held.set(LiveKey::Alt, true);
    game.select_with_group(&[5], false);
    assert_eq!(
        sorted(&game),
        vec![5, 8],
        "with Alt the waiting ones stay out"
    );
}

/// The owner's findings of 2026-11-24 (REGRESS hudreg19): "idle artisans are counted as idle
/// workers" in the race button's available label, and "artisan portraits still show the worker
/// portraits". The label counts what the button would select (RTS-01-10's idle worker: the plain
/// worker kind, no workplace, alive), and the selection cell's worker test is the kind byte alone
/// (0x00A48170 through 0x006C4DD0): an artisan is any other figure and gets the advanced picture.
/// Base value: the label counted all five, and every cell showed the plain worker's picture.
#[test]
fn an_idle_artisan_is_no_idle_worker_and_has_the_advanced_picture() {
    use sf_game::rts::task;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        },
    );
    // Slot 7 is a plain worker on its way to a site (job 17), slot 8 one standing in the
    // battle sleep (140): the engine counts by the current job (0x00966B7E).
    for (slot, x, kind, job) in [
        (2u16, 30u16, task::WORKER, 1u16),
        (3, 31, task::WORKER, 1),
        (4, 29, task::WORKER, 2),
        (5, 28, 3, 1),
        (6, 27, 5, 1),
        (7, 26, task::WORKER, 17),
        (8, 25, task::WORKER, 140),
    ] {
        let mut f = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(x, 30),
            ..Figure::default()
        };
        f.job.task = kind;
        f.job.id = sf_game::JobId(job);
        world.insert(slot, f);
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    let game = Game::new(world, live, 1, false);
    let slots = game.worker_slots();
    let human = slots.iter().flatten().find(|s| s.race == 1).unwrap();
    assert_eq!(
        human.available, 4,
        "the plain workers standing in an idle job (1, 2, 140): not an artisan, not a walker"
    );
    let worker = game.picture_figure(2).unwrap();
    let artisan = game.picture_figure(5).unwrap();
    assert!(worker.worker && !artisan.worker);
    assert_eq!(
        sf_ui::rtspanel::unit_picture(worker),
        Some(sf_ui::rtspanel::UnitPicture::Unit("human_worker"))
    );
    assert_eq!(
        sf_ui::rtspanel::unit_picture(artisan),
        Some(sf_ui::rtspanel::UnitPicture::Unit("human_worker_advanced"))
    );
}

/// 0x0096764F's free-worker test (UI-01-105), as the empty worker slot asks it: the player's
/// plain worker of the building's race whose current job is the idle one (job 1), and not one
/// already in the selection. A workplace is no part of the test - the engine counts a worker by
/// what it is doing (UI-01-183) - so a worker standing idle at a building is a free worker too.
#[test]
fn a_free_worker_is_an_idle_plain_worker_of_the_race_and_not_a_selected_one() {
    use sf_game::rts::task;

    fn figure(race: u8, kind: u8, job: u16) -> Figure {
        let mut f = Figure {
            owner: 1,
            race,
            ..Figure::default()
        };
        f.job.task = kind;
        f.job.id = sf_game::JobId(job);
        f
    }
    let idle_human = figure(1, task::WORKER, 1);
    let selected_human = figure(1, task::WORKER, 1);
    let walking_human = figure(1, task::WORKER, 38);
    let artisan = figure(1, 3, 1);
    let other_race = figure(2, task::WORKER, 1);
    let other_owner = {
        let mut f = figure(1, task::WORKER, 1);
        f.owner = 2;
        f
    };
    let dead = {
        let mut f = figure(1, task::WORKER, 1);
        f.flags |= sf_game::figure::figure_flags::DEAD;
        f
    };
    let selected = [7u16];
    assert!(super::groups::free_worker_for(
        &idle_human,
        2,
        1,
        1,
        &selected
    ));
    // A worker standing idle at a workplace counts: the search never reads the building.
    let mut at_work = figure(1, task::WORKER, 1);
    at_work.building = 4;
    assert!(super::groups::free_worker_for(&at_work, 3, 1, 1, &selected));
    assert!(!super::groups::free_worker_for(
        &selected_human,
        7,
        1,
        1,
        &selected
    ));
    assert!(
        !super::groups::free_worker_for(&walking_human, 4, 1, 1, &selected),
        "a worker on its way is no free one"
    );
    assert!(!super::groups::free_worker_for(
        &artisan, 5, 1, 1, &selected
    ));
    assert!(!super::groups::free_worker_for(
        &other_race,
        6,
        1,
        1,
        &selected
    ));
    assert!(
        super::groups::free_worker_for(&other_race, 6, 1, 0, &selected),
        "race 0 in the record takes any race"
    );
    assert!(!super::groups::free_worker_for(
        &other_owner,
        8,
        1,
        1,
        &selected
    ));
    assert!(!super::groups::free_worker_for(&dead, 9, 1, 1, &selected));
}

/// A bindstone stands on one cell (a script's `AddBindPoint` spawns it with no outline,
/// `World::object_cells`), so the pick box of its drawn model must still have an area: the point
/// on the stone's own cell is inside it. Before, the box was the projection of one anchor point,
/// a vertical line no pointer could be inside, and a bindstone could be neither selected nor
/// claimed with a click (scenarios object_rings, selection_depth; regression of 5f534c9db).
#[test]
fn a_one_cell_bindstone_is_picked_at_its_own_cell() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;

    let mut game = drill();
    let stone = Monument::placed(&SpecialObject {
        id: 9,
        kind: 0x301,
        cell: Cell::new(34, 32),
        angle: 0,
        capacity: 1,
    });
    assert!(stone.is_bindstone());
    game.world_for_script().rts.monuments.insert(9, stone);
    // A few pixels beside the stone's anchor and above its foot: on the drawn model, off the
    // anchor's own vertical line.
    let px = ground(&game, Cell::new(34, 32));
    at(&mut game, (px.0 + 4.0, px.1 - 12.0));
    assert_eq!(game.stone_under(Cell::new(34, 32)), Some(9));
}

/// U2/U2b/U6/U13 (pt-tut2): walking beside a free stone took it without a click, because a right
/// click on a free monument armed the claim. Taking a stone is the monument window's own action -
/// the player selects the stone and clicks its claim symbol (the tutorial's tip "select it and
/// click the rune symbol", UI-01-55; RTS-01-15) - so a right click on a free stone is an ordinary
/// walk order and leaves the stone free; the window's Claim still arms the claim.
#[test]
fn a_right_click_on_a_free_stone_does_not_claim_it() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;
    use sf_ui::rtspanel::RtsAction;

    let mut game = drill();
    // The drill's hero is the player's avatar (the claim's range test addresses him).
    game.world_for_script().figure_mut(1).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    // The human worker rune on the player's board: a filled rune place offers the Claim
    // (0x00A4FBB0); an empty one opens the rune board (ui218).
    {
        let w = game.world_for_script();
        let mut catalog = sf_game::heroes::HeroCatalog::default();
        catalog.items.insert(
            796,
            sf_game::heroes::RuneItem {
                id: 796,
                kind: sf_game::heroes::item_type::BOARD,
                race: 1,
                creo: 0,
                name: "Human Worker Rune".into(),
            },
        );
        w.heroes.catalog = Some(std::sync::Arc::new(catalog));
        w.heroes.boards.insert(
            1,
            sf_game::heroes::RuneBoard {
                workers: [796, 0, 0, 0, 0, 0],
                ..Default::default()
            },
        );
    }
    // A stone out of the avatar's reach (the drill's hero stands at (32, 32)).
    let stone = Monument::placed(&SpecialObject {
        id: 7,
        kind: 0x303,
        cell: Cell::new(50, 50),
        angle: 0,
        capacity: 1,
    });
    game.world_for_script().rts.monuments.insert(7, stone);
    assert_eq!(game.world_for_script().rts.monuments[&7].owner, 0);

    // A right click on it: no claim, nothing armed - the click is an ordinary walk order.
    game.rts_right_click(Cell::new(50, 50), None);
    assert!(
        game.rts.pending_claim.is_none(),
        "a right click on a stone out of reach arms no claim"
    );
    assert_eq!(
        game.world_for_script().rts.monuments[&7].owner,
        0,
        "walking to a free stone does not take it"
    );

    // The window's Claim button is the way (select the stone, click its symbol); out of reach it
    // is disabled, so no walk-and-claim can be started towards a stone the avatar cannot reach.
    game.select_monument(Some(7));
    let view = game.rts_view();
    let claim = view
        .buttons
        .iter()
        .find(|b| b.action == RtsAction::Claim)
        .expect("a free stone offers the claim");
    assert!(
        !claim.enabled,
        "the claim is refused out of the avatar's reach"
    );

    // A stone within reach answers the right click at once (`0xFC9`'s instant try).
    let near = Monument::placed(&SpecialObject {
        id: 8,
        kind: 0x303,
        cell: Cell::new(34, 32),
        angle: 0,
        capacity: 1,
    });
    game.world_for_script().rts.monuments.insert(8, near);
    game.rts_right_click(Cell::new(34, 32), None);
    assert_eq!(
        game.world_for_script().rts.monuments[&8].owner,
        1,
        "a right click on a stone in reach claims it (the tutorial's own step)"
    );
}

/// CAMPAIGN-01-13/-14: a bindstone's window has the Bind and the Travel button and no claim,
/// whoever holds the stone; Bind wants the living avatar within 10 cells, Travel the player's own
/// stone too. Bind on another clan's stone sets the active point and leaves the owner.
#[test]
fn a_bindstone_offers_bind_and_travel_and_no_claim() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;
    use sf_ui::rtspanel::RtsAction;

    let mut game = drill();
    game.world_for_script().figure_mut(1).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    game.world_for_script().platform = 63;
    let player = game.world_for_script().figure(1).unwrap().owner;
    for (id, cell, owner) in [
        (7, Cell::new(34, 32), 2),
        (8, Cell::new(50, 50), 0),
        (9, Cell::new(32, 34), player),
    ] {
        let mut stone = Monument::placed(&SpecialObject {
            id,
            kind: 0x301,
            cell,
            angle: 0,
            capacity: 0,
        });
        stone.owner = owner;
        game.world_for_script().rts.monuments.insert(id, stone);
    }
    // Stone 7 is another clan's held bindstone: like a claimed stone it carries the running
    // 0x15 slot effect, the one gate 0x006BAFB0 tests (RTS-01-04, CAMPAIGN-01-15), so Bind
    // leaves its owner and power pair alone.
    {
        let at = sf_game::effects::EffectAt::Cell(Cell::new(34, 32));
        game.world_for_script().add_visual_effect(
            sf_game::effects::kind::MONUMENT_CLAIMED,
            0,
            at,
            at,
            0,
        );
    }
    let enabled = |game: &mut Game, object: u16| {
        game.select_monument(Some(object));
        game.rts_view()
            .buttons
            .iter()
            .map(|b| (b.action, b.enabled))
            .collect::<Vec<_>>()
    };
    let row = |bind, travel| {
        vec![
            (RtsAction::BindStone, bind),
            (RtsAction::BindPoints, travel),
        ]
    };
    assert_eq!(enabled(&mut game, 7), row(true, false));
    assert_eq!(enabled(&mut game, 8), row(false, false));
    assert_eq!(enabled(&mut game, 9), row(true, true));
    // The Bind on the other clan's stone.
    game.select_monument(Some(7));
    game.rts_action(RtsAction::BindStone);
    let world = game.world_for_script();
    assert_eq!(
        world.active_bind_point_for(player),
        Some(sf_game::BindPoint::at(63, Cell::new(34, 32)))
    );
    assert_eq!(world.rts.monuments[&7].owner, 2);
    // A dead avatar binds nowhere.
    let flags = sf_game::figure::figure_flags::DEAD;
    game.world_for_script().figure_mut(1).unwrap().flags |= flags;
    assert_eq!(enabled(&mut game, 9), row(false, false));
}

/// A stone **another player holds** is shown with its holder and power pair but is **not
/// claimed**: the validator's first test is the slot's owner (0x006B8D60, answer 0 with no error
/// byte), and the window's claim state stays 0 (0x00A4FBB0 sets 5 only on a pass), so its place
/// button is not enabled (0x00A4EDD0 sends the claim from the enabled state). Once blows empty
/// the slot, the reset makes it nobody's and the claim takes it. FACTION-02-R4 (corrected
/// 2026-12-22; the former test here expected the take, RTS-01-50's misreading).
#[test]
fn a_held_stone_is_shown_but_not_claimed_until_it_is_freed() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;
    use sf_ui::rtspanel::RtsAction;

    let mut game = drill();
    // The drill's hero is the player's avatar (the claim's range test addresses him).
    game.world_for_script().figure_mut(1).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    // The human worker rune on the player's board: a filled rune place claims the stone
    // (0x00A4FBB0); an empty one opens the rune board (ui218).
    {
        let w = game.world_for_script();
        let mut catalog = sf_game::heroes::HeroCatalog::default();
        catalog.items.insert(
            796,
            sf_game::heroes::RuneItem {
                id: 796,
                kind: sf_game::heroes::item_type::BOARD,
                race: 1,
                creo: 0,
                name: "Human Worker Rune".into(),
            },
        );
        w.heroes.catalog = Some(std::sync::Arc::new(catalog));
        w.heroes.boards.insert(
            1,
            sf_game::heroes::RuneBoard {
                workers: [796, 0, 0, 0, 0, 0],
                ..Default::default()
            },
        );
    }
    let mut stone = Monument::placed(&SpecialObject {
        id: 7,
        kind: 0x303,
        cell: Cell::new(34, 32),
        angle: 0,
        capacity: 1,
    });
    stone.owner = 2;
    stone.power = 900;
    stone.power_max = 1000;
    game.world_for_script().rts.monuments.insert(7, stone);
    game.select_monument(Some(7));
    let view = game.rts_view();
    assert!(
        view.lines.iter().any(|l| l == "Held by another player"),
        "{:?}",
        view.lines
    );
    assert!(
        view.lines.iter().any(|l| l == "Power 900/1000"),
        "the window shows the slot's power pair: {:?}",
        view.lines
    );
    let claim = view
        .buttons
        .iter()
        .find(|b| b.action == RtsAction::Claim)
        .expect("the place button of a stone another player holds");
    assert!(
        !claim.enabled,
        "a held stone offers no claim, two cells away or not"
    );
    game.rts_action(RtsAction::Claim);
    assert_eq!(
        game.world_for_script().rts.monuments[&7].owner,
        2,
        "the claim of a held stone is refused"
    );
    assert!(
        game.rts_view()
            .lines
            .iter()
            .any(|l| l == "Another player holds the monument"),
        "the refusal is named in the window"
    );
    // The blows' reset (0x006BB6E0) leaves it nobody's with its current power at 0: now the
    // claim is offered and takes it.
    {
        let m = game.world_for_script().rts.monuments.get_mut(&7).unwrap();
        m.owner = 0;
        m.power = 0;
    }
    let view = game.rts_view();
    let claim = view
        .buttons
        .iter()
        .find(|b| b.action == RtsAction::Claim)
        .expect("the claim button of a free stone");
    assert!(claim.enabled, "a free stone in reach is claimable");
    game.rts_action(RtsAction::Claim);
    assert_eq!(
        game.world_for_script().rts.monuments[&7].owner,
        1,
        "the freed stone is claimed"
    );
}

/// RTS-01-66 (owner 2026-12-02: "activating bindstones and monuments now triggers their burn
/// animation"): **taking** a stone never lights its flame. `Monument::power` is the rune power a
/// claim writes and a production spends as well as the slot's wound, so a freshly claimed stone
/// sits "a quarter down" the bar with nothing ever hitting it; the flame reads the blows the
/// `MonumentHit` events report instead, so the claim, the slot's healing and a production are all
/// dark and only a blow lights it.
#[test]
fn claiming_or_working_a_stone_never_lights_its_flame() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;

    let mut game = drill();
    game.world_for_script().figure_mut(1).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    // A stone of the player's, its bar below its maximum: the state every claim leaves - the
    // map's 1000 current against the claim's 2250 maximum is "44 % left", far past the 25 % line.
    let mut stone = Monument::placed(&SpecialObject {
        id: 7,
        kind: 0x303,
        cell: Cell::new(34, 32),
        angle: 0,
        capacity: 1,
    });
    stone.owner = 1;
    stone.power = 1000;
    stone.power_max = 2250;
    game.world_for_script().rts.monuments.insert(7, stone);
    game.note_rts_events();
    assert_eq!(
        game.monument_flames().len(),
        0,
        "a bar under its maximum is no wound: the claim lights nothing"
    );

    // The slot's healing (0x006BE750) puts the bar back up and still lights nothing.
    {
        let m = game.world_for_script().rts.monuments.get_mut(&7).unwrap();
        m.power = m.power_max;
    }
    game.note_rts_events();
    assert_eq!(game.monument_flames().len(), 0);

    // A blow is: the sim posts `RtsEvent::MonumentHit` for it (0x006B7D70) and the render side
    // counts the loss against the maximum.
    game.world_for_script().damage_monument(7, 1800);
    game.note_rts_events();
    let flames = game.monument_flames();
    assert_eq!(flames.len(), 1, "a stone 80 % down burns: {flames:?}");
    assert!((flames[0].power - 0.8).abs() < 1e-6, "{:?}", flames[0]);
    assert_eq!(flames[0].cell, Cell::new(34, 32));

    // The bar heals (2 % a step) but the blows stay: the flame goes out only with the wound the
    // blows made, which is the buildings' own rule for a life half back.
    let m = game.world_for_script().rts.monuments.get_mut(&7).unwrap();
    m.power = m.power_max;
    game.note_rts_events();
    assert_eq!(
        game.monument_flames().len(),
        1,
        "a healed bar leaves the wound and its flame"
    );

    // A reset (the stone given up) clears it.
    game.world_for_script().release_monument(1, 7);
    game.note_rts_events();
    assert_eq!(game.monument_flames().len(), 0, "no flame on a free stone");
}

/// LOOT-01-10 / FIG-JOB-14 (owner 2026-12-02: "loot lights are not aligned with the corpses
/// anymore"): the effect anchor copies the pose **the scene drew** - the yaw and rest `pose_updates`
/// laid on the held die frame - and never recomputes a rest of its own. The base did recompute it
/// from `Figure::corpse_pose()`, which every dead figure answers while the scene lays a rest only
/// for a ragdoll, so with the ragdolls off the shimmer was lifted and turned off a body drawn as
/// the plain die frame.
#[test]
fn the_loot_anchor_copies_the_pose_the_scene_drew() {
    use crate::play::figures::{anchor_pose, DrawnPose};

    // A body drawn as the plain die frame: no rest, the drawn yaw only. A recomputed corpse rest
    // (a roll and a slide) would have moved the shimmer off it.
    let plank = DrawnPose {
        to: (sf_render::ClipKind::Die, 0, 1.0),
        outgoing: None,
        yaw: 1.25,
        carry: None,
        rest: sf_render::RestPose::default(),
    };
    let (turn, rest) = anchor_pose(0.0, Some(plank));
    assert!((turn - (1.25 - sf_render::figure_model::MESH_FORWARD_YAW)).abs() < 1e-6);
    assert_eq!(
        rest,
        sf_render::RestPose::default(),
        "the shimmer stays on the plank"
    );

    // A ragdoll the scene did lay a rest on: the anchor takes exactly that rest and yaw.
    let laid = sf_render::RestPose {
        roll: 0.4,
        slide: [0.12, -0.07],
        ground: true,
        lift: 0.02,
        ..sf_render::RestPose::default()
    };
    let ragdoll = DrawnPose {
        to: (sf_render::ClipKind::Die, 0, 1.0),
        outgoing: None,
        yaw: -0.5,
        carry: None,
        rest: laid,
    };
    let (turn, rest) = anchor_pose(9.9, Some(ragdoll));
    assert_eq!(rest, laid, "the shimmer rides the drawn rest");
    assert!((turn - (-0.5 - sf_render::figure_model::MESH_FORWARD_YAW)).abs() < 1e-6);

    // A figure no frame has posed yet keeps the scene's facing and no rest.
    let (turn, rest) = anchor_pose(0.75, None);
    assert!((turn - 0.75).abs() < 1e-6);
    assert_eq!(rest, sf_render::RestPose::default());
}

/// T10: a rune hero's selection cell shows its **face**, not the red-X dummy. The engine's cell
/// picture (0x00A48170, UI-01-110) tests the record's unit id and then the **kind byte**: 10 (the
/// avatar) and 9 (a rune hero) call back to the owner's hero face; only a unit-less figure of
/// another kind takes a race's worker picture. Our test read the hero record instead, and a loaded
/// game's summoned map may not know the figure, so the cell fell through to the dummy.
#[test]
fn a_rune_heros_cell_shows_the_face_not_the_dummy_picture() {
    let mut game = drill();
    {
        let world = game.world_for_script();
        let mut f = Figure {
            owner: 1,
            cell: Cell::new(34, 32),
            unit_id: 0,
            race: 0,
            ..Figure::default()
        };
        f.job.task = sf_game::figure::KIND_HERO;
        world.insert(2, f);
    }
    assert!(
        game.world_ref().hero_record_of(2).is_none(),
        "the loaded state the finding saw: a rune hero without a hero record"
    );
    let picture = game.picture_figure(2).expect("the rune hero");
    assert!(picture.hero, "kind 9 is a hero's cell");
    assert!(
        sf_ui::rtspanel::unit_picture(picture).is_none(),
        "a hero's cell has no 2-D picture: it shows the face"
    );
}

/// Whether a figure has a walk goal other than the cell it stands on (a walk order, current or next).
fn walks(game: &Game, slot: u16) -> bool {
    let f = game.world().figure(slot).unwrap();
    [f.job.walk_to, f.next_job.walk_to]
        .iter()
        .any(|&(x, y)| (x, y) != (0, 0) && (x, y) != (f.cell.x, f.cell.y))
}

/// ITEM-01-8 (ours, owner 2026-12-30): a click on a merchant out of reach walks the hero up to
/// him, and the walk ends beside him - from every side, with company around him - without
/// swapping places with him.
#[test]
fn the_walk_to_a_far_merchant_never_pushes_him_aside() {
    use std::sync::Arc;
    let stall = Cell::new(30, 30);
    for from in [
        Cell::new(10, 30),
        Cell::new(50, 30),
        Cell::new(30, 10),
        Cell::new(48, 49),
        Cell::new(12, 21),
    ] {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let hero = world.spawn_figure(0, from, 1).unwrap();
        let merchant = world.spawn_figure(928, stall, 0).unwrap();
        world.figure_mut(merchant).unwrap().job.task = sf_game::figure::KIND_MERCHANT;
        // A customer stands on the cell the hero would take from the left.
        let customer = world.spawn_figure(0, Cell::new(28, 30), 0).unwrap();
        let mut catalog = sf_game::TradeCatalog::default();
        catalog.insert_merchant(928, 16);
        world.trade.install(Arc::new(catalog));
        let live = build_live_scene(&world, Some(hero)).unwrap();
        let mut game = Game::new(world, live, hero, false);
        game.click_merchant(merchant);
        assert!(game.trade_order.is_some(), "{from:?}: a walk up to him");
        let cell = |game: &Game, slot| game.world().figure(slot).unwrap().cell;
        for _ in 0..1500 {
            game.step_once();
            assert_eq!(cell(&game, merchant), stall, "{from:?}: he was pushed");
            assert_eq!(cell(&game, customer), Cell::new(28, 30), "{from:?}: pushed");
        }
        let at = cell(&game, hero);
        assert_eq!(
            at.x.abs_diff(stall.x).max(at.y.abs_diff(stall.y)),
            2,
            "{from:?}: the hero stands beside him, at {at:?}"
        );
        assert!(game.trade_order.is_none(), "{from:?}: he arrived");
    }
}

/// INPUT-01-18b: in the close-up view both walk clicks (ground `0x00A3F780`, minimap's right
/// button `0x00A2F0F0`) take the avatar out of the order list (`0x00A27C70` removes the packed
/// avatar reference): the rest of the selection walks, the avatar stands; the avatar alone
/// orders nobody. The standard camera keeps the avatar in the group.
#[test]
fn the_close_up_walk_click_leaves_the_avatar_out_of_the_group() {
    let make = || {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
        let soldier = world.spawn_figure(0, Cell::new(11, 10), 1).unwrap();
        let live = build_live_scene(&world, Some(hero)).unwrap();
        (Game::new(world, live, hero, false), hero, soldier)
    };
    // Ground click, avatar and a soldier selected: the soldier walks, the avatar stays.
    let (mut game, hero, soldier) = make();
    game.camera.third_person = true;
    game.select_many(vec![hero, soldier]);
    game.world_click(Cell::new(30, 30), None);
    game.step_once();
    assert!(walks(&game, soldier), "the soldier of the group walks");
    assert!(
        !walks(&game, hero),
        "the avatar is taken out of the walk order"
    );
    // The minimap's right button (the same walk sender) leaves it out too.
    let (mut game, hero, soldier) = make();
    game.camera.third_person = true;
    game.select_many(vec![hero, soldier]);
    game.order_selection_walk(Cell::new(30, 30));
    game.step_once();
    assert!(walks(&game, soldier), "the soldier walks from the minimap");
    assert!(
        !walks(&game, hero),
        "the avatar stays out of the minimap walk"
    );
    // The avatar alone: the list is empty and nothing is ordered.
    let (mut game, hero, soldier) = make();
    game.camera.third_person = true;
    game.select_many(vec![hero]);
    game.world_click(Cell::new(30, 30), None);
    game.order_selection_walk(Cell::new(20, 20));
    game.step_once();
    assert!(
        !walks(&game, hero),
        "nothing is ordered for the avatar alone"
    );
    assert!(!walks(&game, soldier), "an unselected figure gets no order");
    // The standard camera walks the avatar as before.
    let (mut game, hero, _) = make();
    game.select_many(vec![hero]);
    game.world_click(Cell::new(30, 30), None);
    game.step_once();
    assert!(
        walks(&game, hero),
        "the standard view still walks the avatar"
    );
}

/// O2-2 / LOOT-01-17: the click on a corpse loots it with ANY live figure of the player inside
/// the reach, at once and with no walk; with none inside the reach nothing walks and nothing opens.
#[test]
fn a_corpse_click_opens_the_loot_for_any_own_unit_in_reach_with_no_walk() {
    use sf_game::figure::figure_flags::{DEAD, HAS_LOOT};
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    // A soldier of the same player stands beside the corpse; the hero is far away.
    let soldier = world.spawn_figure(0, Cell::new(44, 40), 1).unwrap();
    let corpse = world.spawn_figure(0, Cell::new(46, 40), 0).unwrap();
    world.figure_mut(corpse).unwrap().flags |= DEAD | HAS_LOOT;
    world.loot.window_mode = true;
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let soldier_job = game.world().figure(soldier).unwrap().job.id;
    game.world_click(Cell::new(46, 40), Some(corpse));
    game.step_once();
    assert_eq!(
        game.world().loot.opened_loot(),
        &[(soldier, corpse)],
        "the soldier loots it at once"
    );
    assert_eq!(
        game.world().figure(soldier).unwrap().cell,
        Cell::new(44, 40)
    );
    assert_eq!(game.world().figure(hero).unwrap().cell, Cell::new(10, 10));
    assert_eq!(game.world().loot.loot_orders().count(), 0, "no walk order");
    // In reach: nothing walks - no figure's job changed either (O5-28 owner clarification).
    for slot in [hero, soldier] {
        assert!(!walks(&game, slot), "figure {slot} was given no walk");
    }
    assert_eq!(
        game.world().figure(soldier).unwrap().job.id,
        soldier_job,
        "the soldier's job is unchanged"
    );
}

/// O5-28 / LOOT-01-20 (owner 2026-11-22, supersedes the O2-2 no-walk): out of every own figure's
/// reach the nearest SELECTED figure walks to the corpse and the loot opens on arrival; with no
/// selection the "too far" notice stays and nothing walks.
#[test]
fn a_corpse_out_of_reach_makes_the_nearest_selected_figure_walk_and_open_it() {
    use sf_game::figure::figure_flags::{DEAD, HAS_LOOT};
    let make = || {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
        // A second own figure, nearer the corpse but not in reach (octile 16).
        let soldier = world.spawn_figure(0, Cell::new(30, 40), 1).unwrap();
        let corpse = world.spawn_figure(0, Cell::new(46, 40), 0).unwrap();
        world.figure_mut(corpse).unwrap().flags |= DEAD | HAS_LOOT;
        world.loot.window_mode = true;
        let live = build_live_scene(&world, Some(hero)).unwrap();
        (Game::new(world, live, hero, false), hero, soldier, corpse)
    };
    // The hero and the soldier are both selected: the soldier (nearer) walks, the hero stays.
    let (mut game, hero, soldier, corpse) = make();
    game.select_many(vec![hero, soldier]);
    game.world_click(Cell::new(46, 40), Some(corpse));
    game.step_once();
    assert!(game.world().loot.opened_loot().is_empty(), "not at once");
    assert!(walks(&game, soldier), "the nearest selected figure walks");
    assert!(!walks(&game, hero), "the other selected figure stays");
    for _ in 0..4000 {
        game.step_once();
        if !game.world().loot.opened_loot().is_empty() {
            break;
        }
    }
    assert_eq!(
        game.world().loot.opened_loot(),
        &[(soldier, corpse)],
        "the loot opens for the walker on arrival"
    );
    let at = game.world().figure(soldier).unwrap().cell;
    assert!(
        looting::octile(at, Cell::new(46, 40)) < looting::CHEST_REACH,
        "it stands at the corpse: {at:?}"
    );

    // Only a figure that is NOT selected is in the field: nothing walks, the notice stays.
    let (mut game, _hero, soldier, corpse) = make();
    game.select_many(Vec::new());
    game.world_click(Cell::new(46, 40), Some(corpse));
    for _ in 0..5 {
        game.step_once();
    }
    assert!(game.world().loot.opened_loot().is_empty());
    assert!(!walks(&game, soldier), "no selection: nothing walks");
}

/// INPUT-01-41: the attack cursor is taken only while some selected figure passes the
/// validator (`0x00A3A880` over `0x006F85B2`). A monster race 0 is at war with, clicked with a
/// selection that is neutral to it, is a move order for that selection (`0x00A3F780`); with one
/// figure that may attack in the selection it is the attack, and the refused one is given nothing.
#[test]
fn a_click_on_a_monster_no_selected_figure_may_attack_walks_the_selection() {
    use sf_game::battle::RaceBattle;
    let make = || {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let row = |faction| RaceBattle {
            faction,
            ..RaceBattle::default()
        };
        // Race 0 is at war with the beast's race 110; race 100 is neutral to it.
        world.set_battle_rules(sf_game::BattleRules::from_rows(
            &[(0, row(1)), (100, row(2)), (110, row(3))],
            &[((1, 3), -100)],
        ));
        let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
        let soldier = world.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
        let beast = world.spawn_figure(0, Cell::new(30, 20), 0).unwrap();
        for (slot, race) in [(hero, 0), (soldier, 100), (beast, 110)] {
            let f = world.figure_mut(slot).unwrap();
            f.race = race;
            f.melee.min_range = 1;
            f.melee.max_range = 1;
        }
        let live = build_live_scene(&world, Some(hero)).unwrap();
        (Game::new(world, live, hero, false), hero, soldier, beast)
    };
    // The soldier alone: no selected figure may attack, so the click is its walk.
    let (mut game, hero, soldier, beast) = make();
    game.select_many(vec![soldier]);
    game.world_click(Cell::new(30, 20), Some(beast));
    game.step_once();
    assert!(walks(&game, soldier), "the refused selection walks");
    assert!(game.world().figure(soldier).unwrap().manual.is_none());
    assert!(
        !walks(&game, hero),
        "the unselected avatar is given nothing"
    );

    // With the avatar in the selection the cursor is the attack: the avatar attacks and the
    // refused soldier keeps its job.
    let (mut game, hero, soldier, beast) = make();
    game.select_many(vec![hero, soldier]);
    game.world_click(Cell::new(30, 20), Some(beast));
    game.step_once();
    assert_eq!(
        game.world().figure(hero).unwrap().manual.map(|m| m.target),
        Some(beast)
    );
    assert!(
        !walks(&game, soldier),
        "the refused figure of an attack is not walked"
    );
    assert!(game.world().figure(soldier).unwrap().manual.is_none());
}

/// The UI samples asked for since the last call.
fn heard(game: &mut Game) -> Vec<sf_sound::UiCue> {
    std::mem::take(&mut game.sound_fx.asked)
}

/// SOUND-01-55: an order click is answered once, however many figures it orders; with nobody
/// selected and for a waypoint put behind an order (Shift) nothing plays.
#[test]
fn an_order_click_is_answered_once_whatever_the_selection() {
    use sf_sound::UiCue;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let army: Vec<u16> = (0..20u16)
        .map(|i| {
            let at = Cell::new(12 + i % 5, 12 + i / 5);
            world.spawn_figure(0, at, 1).unwrap()
        })
        .collect();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let _ = heard(&mut game);
    // The avatar alone.
    game.select_many(vec![hero]);
    game.world_click(Cell::new(30, 30), None);
    assert_eq!(heard(&mut game), [UiCue::GotoSuccess]);
    // Twenty soldiers: still one.
    game.select_many(army.clone());
    game.world_click(Cell::new(32, 30), None);
    assert_eq!(heard(&mut game), [UiCue::GotoSuccess]);
    // The minimap.
    game.order_selection_walk(Cell::new(20, 30));
    assert_eq!(heard(&mut game), [UiCue::GotoSuccess]);
    // Following one's own avatar; the avatar cannot follow itself. Follow is Shift + right click
    // on one of the player's own figures (INPUT-01-06, 0x00A38C30, command 0xFB9); a plain right
    // click on it is the walk to its cell (0x00A3F780).
    game.held.set(sf_render::LiveKey::Shift, true);
    game.world_click(Cell::new(10, 10), Some(hero));
    game.held.set(sf_render::LiveKey::Shift, false);
    assert_eq!(heard(&mut game), [UiCue::FollowSuccess]);
    game.held.set(sf_render::LiveKey::Shift, true);
    game.world_click(Cell::new(25, 25), None);
    game.held.set(sf_render::LiveKey::Shift, false);
    assert!(heard(&mut game).is_empty(), "a waypoint is silent");
    game.select_many(Vec::new());
    game.world_click(Cell::new(30, 34), None);
    game.order_selection_walk(Cell::new(20, 34));
    assert!(heard(&mut game).is_empty(), "nobody is ordered");
}

/// SOUND-01-59: the ambience share follows the terrain drawn in the frame: the map-load shares
/// hold until the first ambience tick, then the 2x2 blocks in view set them. A flat map of one
/// tile type naming grass gives grass every triangle in the frame, so the snow block that held
/// half the map-load share falls to 0; the tick still runs and the share is the frame's.
#[test]
fn the_ambience_share_follows_the_terrain_in_the_frame() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(32, 32), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let numbers = [0u8, 0, 2];
    let slots = sf_sound::ambience::TerrainSlots::new(&numbers, |t| {
        let mut entry = [0u8; 14];
        if t == 1 {
            entry[0] = 2;
        }
        entry
    });
    let row = |stem: &str, category: &str| sf_sound::ambience::EnvSound {
        stem: stem.to_string(),
        volume: 1.0,
        probability: 0.3,
        codec: 0,
        category: category.to_string(),
    };
    let sounds = vec![
        row("atmo_grass_one_bird_01", "grass"),
        row("atmo_snow_one_crow_01", "snow"),
    ];
    game.set_map_ambience(
        Some("grass".to_string()),
        1,
        vec![("grass".to_string(), 50), ("snow".to_string(), 50)],
        vec![
            (2u16, "grass".to_string(), 50u32),
            (19, "snow".to_string(), 50),
        ],
        sounds,
        slots,
    );
    assert!(
        (game.map_ambience_share() - 50.0).abs() < 1e-4,
        "map load: half grass"
    );
    game.sound_tick();
    let counts = game.ambience_view_counts().unwrap();
    assert_eq!(
        counts,
        vec![(2, counts[0].1)],
        "only the grass landscape is in view"
    );
    assert!(counts[0].1 > 0, "the flat map's terrain is in view");
    assert!(
        (game.map_ambience_share() - 100.0).abs() < 1e-4,
        "the frame: grass all of it"
    );
    // Without the terrain table the map-load shares stay.
    let mut plain_world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let other = plain_world.spawn_figure(0, Cell::new(32, 32), 1).unwrap();
    let plain_live = build_live_scene(&plain_world, Some(other)).unwrap();
    let mut plain = Game::new(plain_world, plain_live, other, false);
    plain.set_map_ambience(
        Some("grass".to_string()),
        1,
        vec![("grass".to_string(), 50), ("snow".to_string(), 50)],
        vec![
            (2u16, "grass".to_string(), 50u32),
            (19, "snow".to_string(), 50),
        ],
        vec![
            row("atmo_grass_one_bird_01", "grass"),
            row("atmo_snow_one_crow_01", "snow"),
        ],
        sf_sound::ambience::TerrainSlots::default(),
    );
    plain.sound_tick();
    assert!(plain.ambience_view_counts().is_none());
    assert!(
        (plain.map_ambience_share() - 50.0).abs() < 1e-4,
        "the map-load share stays"
    );
}

/// SOUND-01-55: the attack's own sample, once for the group, and the corpse's two answers.
#[test]
fn an_attack_and_a_corpse_click_play_their_own_answers() {
    use sf_game::battle::RaceBattle;
    use sf_game::figure::figure_flags::{DEAD, HAS_LOOT};
    use sf_sound::UiCue;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let row = |faction| RaceBattle {
        faction,
        ..RaceBattle::default()
    };
    world.set_battle_rules(sf_game::BattleRules::from_rows(
        &[(0, row(1)), (110, row(3))],
        &[((1, 3), -100)],
    ));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let soldier = world.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
    // Far enough from the near corpse that looting is allowed: no live enemy within 12 steps
    // of it (0x006F98FC, LOOT-01-7); 18 steps away.
    let beast = world.spawn_figure(0, Cell::new(40, 20), 0).unwrap();
    let near = world.spawn_figure(0, Cell::new(22, 20), 0).unwrap();
    let far = world.spawn_figure(0, Cell::new(50, 50), 0).unwrap();
    for (slot, race) in [(hero, 0), (soldier, 0), (beast, 110)] {
        let f = world.figure_mut(slot).unwrap();
        f.race = race;
        f.melee.min_range = 1;
        f.melee.max_range = 1;
    }
    for slot in [near, far] {
        world.figure_mut(slot).unwrap().flags |= DEAD | HAS_LOOT;
    }
    world.loot.window_mode = true;
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    game.select_many(vec![hero, soldier]);
    let _ = heard(&mut game);
    game.world_click(Cell::new(40, 20), Some(beast));
    assert_eq!(heard(&mut game), [UiCue::AttackSuccess]);
    game.world_click(Cell::new(22, 20), Some(near));
    assert_eq!(heard(&mut game), [UiCue::LootSuccess]);
    // Out of reach with nobody selected to walk there: refused.
    game.select_many(Vec::new());
    game.world_click(Cell::new(50, 50), Some(far));
    assert_eq!(heard(&mut game), [UiCue::LootFailed]);
}

/// SOUND-01-55, INPUT-01-41: another side's building or stone is attacked, with the attack's
/// sample, when one selected figure may; workers alone walk there with the walk's click. The
/// answer follows the order's own validator.
#[test]
fn a_building_or_stone_nobody_may_attack_is_walked_to_and_sounds_so() {
    use sf_game::rts::construction::building_flags;
    use sf_sound::UiCue;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let worker = world.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
    let soldier = world.spawn_figure(0, Cell::new(20, 22), 1).unwrap();
    let f = world.figure_mut(soldier).unwrap();
    f.melee.min_range = 1;
    f.melee.max_range = 1;
    let site = Cell::new(30, 20);
    world.rts.records.insert(
        2,
        sf_game::rts::BuildingRecord {
            cell: site,
            owner: 2,
            flags: building_flags::COMPLETE | building_flags::STANDING,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..Default::default()
        },
    );
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let _ = heard(&mut game);
    game.select_many(vec![worker]);
    game.world_click(site, None);
    assert_eq!(heard(&mut game), [UiCue::GotoSuccess], "the worker walks");
    game.step_once();
    assert!(walks(&game, worker));
    game.select_many(vec![worker, soldier]);
    game.world_click(site, None);
    assert_eq!(heard(&mut game), [UiCue::AttackBuildingSuccess]);
    game.step_once();
    let order = game.world().figure(soldier).unwrap();
    assert!(
        [&order.job, &order.next_job]
            .iter()
            .any(|j| (j.target.kind, j.target.index) == (2, 2)),
        "the soldier has the order the sound told of"
    );
    // The held stone: the click is the stone's only with a fighter in the selection.
    game.world_for_script().rts.records.clear();
    game.world_for_script()
        .rts
        .monuments
        .insert(9, held_stone(Cell::new(30, 24), 2));
    game.select_many(vec![worker]);
    assert!(!game.rts_right_click(Cell::new(30, 24), None));
    assert!(heard(&mut game).is_empty(), "left to the walk");
    game.select_many(vec![worker, soldier]);
    assert!(game.rts_right_click(Cell::new(30, 24), None));
    assert_eq!(heard(&mut game), [UiCue::AttackBuildingSuccess]);
}

/// A race stone of full power that `owner` holds.
fn held_stone(cell: Cell, owner: u16) -> sf_game::rts::monument::Monument {
    sf_game::rts::monument::Monument {
        object: 9,
        kind: 0x303,
        cell,
        angle: 0,
        owner,
        capacity: 0,
        timer: 0,
        exit: None,
        progress: 0,
        duration: 0,
        power: 100,
        power_max: 100,
        queue: std::collections::VecDeque::new(),
    }
}

/// SOUND-01-53: the music hears the end of the cutscene screen; a camera program that runs
/// without one (a dialog's camera) ends without a word.
#[test]
fn a_camera_program_without_the_cutscene_screen_tells_the_music_nothing() {
    let mut game = drill();
    let program = "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,10,1,\"script\\\\x.lua\")\nCamera:ScriptStart()";
    let spline = |_: &str| {
        let point =
            |t: u8| format!("Camera:MotionSpline_AddSplinePoint( {t} , 0 , 10 , 1 , [[]] )\n");
        Some(format!(
            "Camera:MotionSpline_Reset()\n{}{}{}{}Camera:MotionSpline_SetMovementLength( 10.0 )\n",
            point(0),
            point(10),
            point(20),
            point(30)
        ))
    };
    game.director.program(0, program, &spline);
    assert!(game.in_cutscene(), "the program holds the camera");
    game.sound_tick();
    game.director.stop();
    game.sound_tick();
    assert!(!game.in_cutscene());
    assert!(game.sound_fx.music.events.is_empty());
}

/// SOUND-01-24, SOUND-01-56: a memory move and a destroyed item sound with the sim's answer, and
/// a refused one is not told as done: the move has the error's sample, the destroy none.
#[test]
fn a_spell_move_and_a_destroyed_item_sound_with_the_answer() {
    use sf_game::Command;
    use sf_sound::UiCue;
    let mut game = drill();
    let mut bag = sf_game::loot::Inventory::default();
    bag.entries.push(sf_game::loot::InventoryEntry {
        item: 1,
        count: 1,
        ..Default::default()
    });
    game.world_for_script().loot.set_inventory(1, bag);
    let _ = heard(&mut game);
    let mut told = |command: Command| {
        game.queue(command);
        game.step_once();
        heard(&mut game)
    };
    let to = |to| Command::MoveMemory {
        owner: 1,
        hero: 1,
        from: 0,
        to,
    };
    assert_eq!(told(to(1)), [UiCue::SpellMem]);
    assert_eq!(told(to(200)), [UiCue::Error], "no such place");
    let destroy = || Command::DestroyItem { owner: 1, index: 0 };
    assert_eq!(told(destroy()), [UiCue::ItemDestroy]);
    assert!(told(destroy()).is_empty(), "it is gone already");
}

/// SOUND-01-55: a placed building is answered at its click - accepted or refused - and a plan
/// the queue starts later is silent.
#[test]
fn a_placed_building_is_answered_at_the_click_only() {
    use super::rtsplay::{PlaceIntent, PlaceWhat};
    use sf_sound::UiCue;
    let mut game = drill();
    let _ = heard(&mut game);
    let mut answer = |what: PlaceWhat, site: Result<u16, sf_game::rts::PlaceError>| {
        game.rts.place_intents.push_back(PlaceIntent {
            what,
            crew: 1,
            speaker: None,
        });
        game.absorb_placed(&sf_game::Placement {
            player: 1,
            kind: 4,
            cell: Cell::new(42, 40),
            angle: 0,
            site,
        });
        heard(&mut game)
    };
    let click = || PlaceWhat::Click { keep_chosen: false };
    assert_eq!(answer(click(), Ok(0)), [UiCue::BuildHouseSuccess]);
    assert_eq!(
        answer(click(), Err(sf_game::rts::PlaceError::Blocked)),
        [UiCue::BuildHouseFailed]
    );
    assert!(answer(PlaceWhat::Queued, Ok(1)).is_empty());
}

/// SOUND-01-56: a blow at the player's own figure warns, the one that kills it too; one at a
/// stranger does not. (How often it may ring is the ping list's own rule, tested there.)
#[test]
fn a_blow_at_the_players_own_figure_plays_the_attack_jingle() {
    use sf_game::handlers::GameEvent;
    use sf_sound::UiCue;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let soldier = world.spawn_figure(0, Cell::new(20, 20), 1).unwrap();
    let stranger = world.spawn_figure(0, Cell::new(30, 20), 0).unwrap();
    let fallen = world.spawn_figure(0, Cell::new(31, 20), 1).unwrap();
    world.figure_mut(fallen).unwrap().flags |= sf_game::figure::figure_flags::DEAD;
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let _ = heard(&mut game);
    game.attack_warning(&[GameEvent::FigureHurt {
        attacker: 0,
        figure: stranger,
        damage: 1,
        lasting: false,
    }]);
    assert!(heard(&mut game).is_empty());
    for victim in [soldier, fallen] {
        game.attack_warning(&[GameEvent::FigureHurt {
            attacker: 0,
            figure: victim,
            damage: 1,
            lasting: false,
        }]);
        assert_eq!(heard(&mut game), [UiCue::JingleAttack]);
    }
}

/// O5-26: a right click on the ground orders the WHOLE selection (the avatar, a hero, units),
/// and a click on a blocked block (a building, water, a cliff) gives each a standable cell near it.
#[test]
fn a_ground_click_orders_the_whole_mixed_selection_to_cells_near_a_blocked_target() {
    use sf_game::map::cell_flags;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let a = world.spawn_figure(0, Cell::new(11, 10), 1).unwrap();
    let b = world.spawn_figure(0, Cell::new(12, 10), 1).unwrap();
    for y in 28..=32 {
        for x in 28..=32 {
            let c = world.grid.cell(Cell::new(x, y)).unwrap();
            let (flags, sector) = (c.flags, c.sector);
            world
                .grid
                .set_dynamic(Cell::new(x, y), flags | cell_flags::BLOCKED, sector, 0);
        }
    }
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    game.select_many(vec![hero, a, b]);
    game.world_click(Cell::new(30, 30), None);
    game.step_once();
    let mut goals = std::collections::BTreeSet::new();
    for slot in [hero, a, b] {
        let f = game.world().figure(slot).unwrap();
        let to = if f.next_job.walk_to != (0, 0) {
            f.next_job.walk_to
        } else {
            f.job.walk_to
        };
        let cell = Cell::new(to.0, to.1);
        assert_eq!(
            game.world().grid.flags(cell) & cell_flags::BLOCKED,
            0,
            "figure {slot} was sent into the block at {to:?}"
        );
        assert!(
            cell.x.abs_diff(30).max(cell.y.abs_diff(30)) <= 6,
            "figure {slot} goes near the click, not to {to:?}"
        );
        goals.insert(to);
    }
    assert_eq!(goals.len(), 3, "each figure has its own cell");
}

/// EFFECT-02-16: the move tool's ground click records its `Cursor` dust puff at the clicked
/// cell (0x00A3F780 -> 0x007A58F0), and the puff expires after its 1.0 s window (10 ticks).
/// An empty selection sends no order and puffs nothing.
#[test]
fn a_ground_click_puffs_cursor_dust_that_expires() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    // Nothing selected: no order, no puff.
    game.world_click(Cell::new(20, 20), None);
    assert!(game.rts.click_dusts.is_empty(), "no selection, no puff");
    game.select_many(vec![hero]);
    let tick = game.sim_tick();
    game.world_click(Cell::new(20, 20), None);
    assert_eq!(
        game.rts.click_dusts,
        vec![(Cell::new(20, 20), tick)],
        "the puff stands at the clicked cell from the click tick"
    );
    // Still playing inside the window, gone once it passes (10 ticks = 1.0 s).
    for _ in 0..5 {
        game.step_once();
    }
    assert_eq!(game.rts.click_dusts.len(), 1, "the puff still plays");
    for _ in 0..10 {
        game.step_once();
    }
    assert!(
        game.rts.click_dusts.is_empty(),
        "the puff expires after its window"
    );
    // clickdust131: the minimap's walk (0x00A2F0F0) never puffs, and with Shift held the move
    // tool neither walks nor puffs (0x00A3F780), so our queued waypoint has no puff either.
    game.order_selection_walk(Cell::new(30, 30));
    assert!(
        game.rts.click_dusts.is_empty(),
        "the minimap walk puffs nothing"
    );
    game.held.set(sf_render::LiveKey::Shift, true);
    game.world_click(Cell::new(25, 25), None);
    game.held.set(sf_render::LiveKey::Shift, false);
    assert!(
        game.rts.click_dusts.is_empty(),
        "a Shift click puffs nothing"
    );
}

/// O2-5: a wave of figures arriving in one tick is built over several ticks - each tick builds
/// nodes while its budget lasts (at least one figure), the rest wait - so no frame carries all
/// the model loads at once; every figure is drawn in the end.
#[test]
fn a_spawned_wave_gets_its_nodes_over_several_ticks_within_the_budget() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let live = build_live_scene(&world, Some(hero)).unwrap();
    let mut game = Game::new(world, live, hero, false);
    let wave: Vec<u16> = (0..24u16)
        .filter_map(|i| {
            game.world_for_script()
                .spawn_figure(1402, Cell::new(20 + i % 6, 20 + i / 6), 0)
        })
        .collect();
    assert_eq!(wave.len(), 24);
    let drawn = |game: &Game| {
        wave.iter()
            .filter(|s| game.drawn_as.contains_key(s))
            .count()
    };
    assert_eq!(drawn(&game), 0);
    // An exhausted budget still builds one figure per tick: progress, one at a time.
    for tick in 1..=wave.len() {
        game.sync_figures_within(std::time::Duration::ZERO);
        assert_eq!(drawn(&game), tick, "tick {tick}");
    }
    // With the tick's own budget a wave of cheap figures is done at once.
    let more = game
        .world_for_script()
        .spawn_figure(1402, Cell::new(40, 40), 0)
        .unwrap();
    game.sync_figures();
    assert!(game.drawn_as.contains_key(&more));
}

/// INPUT-02-07 (FEATURE-006): Numpad 0 locks the shoulder view's forward walk on (0x0099FEA0 KC 0x51
/// sets the forward flag and takes a latch); pressing it again, or releasing a forward/back key
/// (0x009A01B0), lets it go; in the standard view it does nothing.
#[test]
fn numpad_zero_locks_the_shoulder_view_forward_walk() {
    let mut game = drill();
    let key = |game: &mut Game, key: LiveKey, pressed: bool| {
        send(game, LiveEvent::Key { key, pressed });
    };
    // The standard view: the key does nothing.
    key(&mut game, LiveKey::Numpad(0), true);
    key(&mut game, LiveKey::Numpad(0), false);
    assert_eq!(game.walk_axis(), 0.0);
    // The shoulder view: the lock holds forward with no key down, through the key's release.
    game.camera.third_person = true;
    key(&mut game, LiveKey::Numpad(0), true);
    key(&mut game, LiveKey::Numpad(0), false);
    assert_eq!(game.walk_axis(), 1.0, "locked forward with nothing held");
    // Pressing it again unlocks.
    key(&mut game, LiveKey::Numpad(0), true);
    key(&mut game, LiveKey::Numpad(0), false);
    assert_eq!(game.walk_axis(), 0.0);
    // A released back key lets a lock go too (key-up clears the latch with W/S).
    key(&mut game, LiveKey::Numpad(0), true);
    assert_eq!(game.walk_axis(), 1.0);
    key(&mut game, LiveKey::S, true);
    assert_eq!(game.walk_axis(), 1.0, "forward wins over back");
    key(&mut game, LiveKey::S, false);
    assert_eq!(game.walk_axis(), 0.0, "the back key's release unlocks");
    // Leaving the shoulder view drops the lock at the next walk step.
    key(&mut game, LiveKey::Numpad(0), true);
    game.camera.third_person = false;
    game.third_person_walk();
    assert_eq!(game.walk_axis(), 0.0);
}

/// FEATURE-007: Ctrl+Shift+L asks the shell for the shortcut list, which names the new lock key.
#[test]
fn the_shortcut_list_chord_asks_for_the_list_and_names_every_action() {
    let mut game = drill();
    game.key_action(sf_ui::Action::DebugSaveShortcutList);
    assert_eq!(game.take_quick_action(), Some(QuickAction::ShortcutList));
    let text = game.shortcut_list_text();
    assert!(text.contains("CameraWalkLock\tNumpad 0"), "{text}");
    assert!(text.contains("CameraPanForward"), "{text}");
    assert!(
        text.contains("CameraNorth\tT, Home"),
        "every key of an action: {text}"
    );
}

// ---- O5-17: a second tap on a group's number centres the view on it ------------------------

fn tap_digit(game: &mut Game, digit: u8, ctrl: bool) {
    if ctrl {
        send(
            game,
            LiveEvent::Key {
                key: LiveKey::Ctrl,
                pressed: true,
            },
        );
    }
    let key = LiveKey::Digit(digit);
    send(game, LiveEvent::Key { key, pressed: true });
    send(
        game,
        LiveEvent::Key {
            key,
            pressed: false,
        },
    );
    if ctrl {
        send(
            game,
            LiveEvent::Key {
                key: LiveKey::Ctrl,
                pressed: false,
            },
        );
    }
}

#[test]
fn a_second_tap_on_a_group_number_centres_the_view_even_after_a_member_died() {
    use sf_game::figure::figure_flags::DEAD;
    let mut game = drill_group();
    game.select_many(vec![1, 2]);
    tap_digit(&mut game, 1, true);
    assert_eq!(game.last_group_key(), Some((0, GroupKeyEffect::Stored)));
    // Look elsewhere, then recall: the first tap selects, the second centres.
    game.select(None);
    game.camera.target = [5.0, 5.0];
    tap_digit(&mut game, 1, false);
    assert_eq!(game.last_group_key(), Some((0, GroupKeyEffect::Selected)));
    assert_eq!(game.selection(), [1, 2]);
    tap_digit(&mut game, 1, false);
    assert_eq!(game.last_group_key(), Some((0, GroupKeyEffect::Centred)));
    let (cx, cy) = game.camera_cell();
    assert!((cx - 33).abs() <= 1 && (cy - 32).abs() <= 1, "{cx},{cy}");
    // A member dies: the group's live members are what the tap selects, and the next tap
    // still centres (the stored list used to be longer than the selection for ever).
    game.world_for_script().figure_mut(2).unwrap().flags |= DEAD;
    game.camera.target = [5.0, 5.0];
    game.select(None);
    tap_digit(&mut game, 1, false);
    assert_eq!(game.selection(), [1]);
    tap_digit(&mut game, 1, false);
    assert_eq!(game.last_group_key(), Some((0, GroupKeyEffect::Centred)));
    assert!(game.camera_cell().0 > 20, "{:?}", game.camera_cell());
}

/// Five own figures plus an enemy, for the selection rows (select12).
fn crowd_game() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    for (slot, owner, cell) in [
        (1u16, 1u16, Cell::new(32, 32)),
        (2, 1, Cell::new(34, 32)),
        (4, 1, Cell::new(34, 34)),
        (5, 1, Cell::new(36, 32)),
        (6, 1, Cell::new(36, 34)),
        (3, 0, Cell::new(33, 36)),
    ] {
        world.insert(
            slot,
            Figure {
                owner,
                cell,
                ..Figure::default()
            },
        );
    }
    let live = build_live_scene(&world, Some(1)).unwrap();
    Game::new(world, live, 1, false)
}

/// select12 (c): K destroys the selected own figures; they leave the selection, the portrait
/// groups and the control groups instead of staying behind as error portraits.
#[test]
fn killing_the_selection_with_k_empties_its_groups() {
    let mut game = crowd_game();
    game.select_many(vec![1, 2, 4, 5, 6]);
    // Ctrl + 1 stores the selection as control group 1, then it is recalled.
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::Ctrl,
            pressed: true,
        },
    );
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::Digit(1),
            pressed: true,
        },
    );
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::Digit(1),
            pressed: false,
        },
    );
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::Ctrl,
            pressed: false,
        },
    );
    assert_eq!(game.control_group(0).len(), 5);
    // K with the hero selected as well: the avatar is spared, the others die.
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::K,
            pressed: true,
        },
    );
    send(
        &mut game,
        LiveEvent::Key {
            key: LiveKey::K,
            pressed: false,
        },
    );
    // Until ui218 the key killed at once and left the avatar selected; the original asks first
    // (0x009EF000 kind 7) and its OK clears the selection (0x009F03A0 -> 0x00A27990).
    assert_eq!(game.rts.asked, Some(rtsplay::Asked::KillFigures));
    for _ in 0..40 {
        game.step_once();
    }
    assert!(
        [2u16, 4, 5, 6].iter().all(|s| game
            .world()
            .figure(*s)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))),
        "nobody dies before the OK"
    );
    game.answer_confirm(true);
    for _ in 0..40 {
        game.step_once();
    }
    let dead: Vec<u16> = [2u16, 4, 5, 6]
        .into_iter()
        .filter(|s| {
            game.world()
                .figure(*s)
                .is_none_or(|f| f.is_free() || f.has_flag(sf_game::figure::figure_flags::DEAD))
        })
        .collect();
    assert_eq!(dead, vec![2, 4, 5, 6], "K destroyed the others");
    assert!(
        game.world()
            .figure(1)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the avatar is spared"
    );
    assert!(game.selection().is_empty(), "the OK clears the selection");
    assert_eq!(game.group_count(), 0, "one figure has no portrait panel");
}

/// UI-01-370: the avatar alone and a figure of somebody else ask nothing (0x009EF000).
#[test]
fn k_asks_only_for_own_figures_besides_the_avatar() {
    let mut game = drill_group();
    for selection in [vec![1], vec![3], vec![]] {
        game.select_many(selection.clone());
        press(&mut game, LiveKey::K);
        assert_eq!(game.rts.asked, None, "{selection:?}");
    }
    game.select_many(vec![1, 2]);
    press(&mut game, LiveKey::K);
    assert_eq!(game.rts.asked, Some(rtsplay::Asked::KillFigures));
}

/// UI-01-370: the box has the keys and the clicks while it is up. A click beside its buttons and
/// a key do nothing, Escape and Cancel only take it down, OK carries it out for the figures that
/// are selected then. Reads the HUD's art; skips without the corpus.
#[test]
fn the_confirm_box_holds_the_input_until_it_is_answered() {
    let Some((ui, _)) = crate::ingame::tests::verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut game = drill_group();
    game.attach_ui(ui);
    // The canvas is 1024 x 768: at that size a canvas position is a window position.
    let view = (sf_ui::CANVAS_WIDTH, sf_ui::CANVAS_HEIGHT);
    let point = |ok: bool| {
        let a = sf_ui::rtspanel::confirm_area(ok);
        ((a.0 + 5) as f32, (a.1 + 5) as f32)
    };
    let press_at = |game: &mut Game, (x, y): (f32, f32)| {
        game.event(LiveEvent::Cursor { x, y }, view);
        for pressed in [true, false] {
            let button = LiveButton::Left;
            game.event(LiveEvent::Button { button, pressed }, view);
        }
    };
    let key = |game: &mut Game, key: LiveKey| {
        for pressed in [true, false] {
            game.event(LiveEvent::Key { key, pressed }, view);
        }
    };
    let up = |game: &Game| game.ui().is_some_and(|ui| ui.confirm_text().is_some());
    let asked = Some(rtsplay::Asked::KillFigures);

    game.select_many(vec![1, 2]);
    key(&mut game, LiveKey::K);
    assert!(up(&game) && game.rts.asked == asked);
    assert!(
        game.escape_is_mine(),
        "the confirm box takes Escape through the shell, not the menu"
    );
    // The world under the box takes no order and no selection.
    press_at(&mut game, (20.0, 300.0));
    key(&mut game, LiveKey::K);
    assert!(up(&game) && game.rts.asked == asked);
    assert_eq!(game.selection(), [1, 2]);
    // Escape is Cancel, and does not open the menu.
    key(&mut game, LiveKey::Escape);
    assert!(!up(&game) && game.rts.asked.is_none() && !game.menu_open());
    key(&mut game, LiveKey::K);
    press_at(&mut game, point(false));
    assert!(!up(&game) && game.rts.asked.is_none());
    assert_eq!(game.selection(), [1, 2], "Cancel keeps the selection");
    // The figures are the ones selected when OK is clicked, not when the key was pressed.
    key(&mut game, LiveKey::K);
    game.select_many(vec![1]);
    assert!(up(&game), "a changed selection leaves the box up");
    press_at(&mut game, point(true));
    for _ in 0..40 {
        game.step_once();
    }
    assert!(!up(&game));
    assert!(
        game.world()
            .figure(2)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "figure 2 was no longer selected"
    );
}

/// select12 (b): a dragged rectangle takes no summon; a click on it still selects it.
#[test]
fn a_rectangle_never_takes_a_summon() {
    let mut game = crowd_game();
    if let Some(f) = game.world.figure_mut(2) {
        f.job.task = sf_game::figure::KIND_PET;
    }
    let (a, b) = (body(&game, 1), body(&game, 2));
    let (x0, y0) = (a.0.min(b.0) - 40.0, a.1.min(b.1) - 40.0);
    let (x1, y1) = (a.0.max(b.0) + 40.0, a.1.max(b.1) + 40.0);
    at(&mut game, (x0, y0));
    button(&mut game, LiveButton::Left, true);
    at(&mut game, (x1, y1));
    button(&mut game, LiveButton::Left, false);
    assert!(game.selection().contains(&1));
    assert!(!game.selection().contains(&2), "the summon stays out");
    // A click on it selects it (K dismisses it).
    let on_pet = body(&game, 2);
    at(&mut game, on_pet);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.selection(), [2]);
}

/// INPUT-01-37: the open rectangle starts at the ground point under the press. A camera that
/// moves under a resting pointer stretches the rectangle; the start does not travel with the
/// screen.
#[test]
fn a_panned_camera_stretches_the_rectangle_from_its_ground_point() {
    let mut game = crowd_game();
    let press = (200.0, 250.0);
    at(&mut game, press);
    let pressed_on = game.cell_under(press, VIEWPORT).unwrap();
    button(&mut game, LiveButton::Left, true);
    // Out of the click slack, but a rectangle that holds nobody yet.
    at(&mut game, (215.0, 262.0));
    let (start, end) = game.drag_rect(VIEWPORT).unwrap();
    assert!((start.0 - press.0).abs() < 0.5 && (start.1 - press.1).abs() < 0.5);
    assert!(game.box_candidates(start, end, VIEWPORT).is_empty());
    // The view moves west and north: the ground slides right and down on screen.
    game.camera.target[0] -= 6.0;
    game.camera.target[1] -= 3.0;
    game.frame_at(0, 1);
    let (moved, pointer) = game.drag_rect(VIEWPORT).unwrap();
    assert!(
        (moved.0 - press.0).hypot(moved.1 - press.1) > 40.0,
        "the start followed the ground: {moved:?}"
    );
    assert_eq!(pointer, (215.0, 262.0), "the free corner is the pointer");
    assert_eq!(game.cell_under(moved, VIEWPORT), Some(pressed_on));
    // The stretched rectangle takes what it covers now, though the pointer has not moved.
    let expected = game.box_candidates(moved, pointer, VIEWPORT);
    button(&mut game, LiveButton::Left, false);
    assert_eq!(game.selection(), expected);
}

/// A camera that moves under a pointer that never left the click slack makes no rectangle: the
/// release is the click it was (INPUT-01-12's pixel test).
#[test]
fn a_camera_that_moves_under_a_resting_press_is_still_a_click() {
    let mut game = crowd_game();
    at(&mut game, (200.0, 250.0));
    button(&mut game, LiveButton::Left, true);
    game.camera.target[0] -= 6.0;
    game.frame_at(0, 1);
    assert_eq!(game.drag_rect(VIEWPORT), None);
}

/// select12 (a): a thin rectangle swept across a unit's body, off its middle, selects it.
#[test]
fn a_thin_rectangle_across_a_body_selects_it() {
    let mut game = crowd_game();
    let c = body(&game, 4);
    // 3 px tall, 12 px above the body's middle, well clear of the middle point.
    at(&mut game, (c.0 - 60.0, c.1 - 12.0));
    button(&mut game, LiveButton::Left, true);
    at(&mut game, (c.0 + 60.0, c.1 - 9.0));
    button(&mut game, LiveButton::Left, false);
    assert!(
        game.selection().contains(&4),
        "selection {:?}",
        game.selection()
    );
}

/// lights21 (the owner's "staves and wands are drawn pointing back"): the war idle reaches every
/// idle figure, not only a civilian. The draw job of job 42 (WarriorNothing) is 1 like the
/// civilian job 1's (0x007DAB80 returns 1 for a job with no movie of its own), and the movie
/// pick's job-1 branch reads the job flags' WAR bit (0x007DB5F0) - so a job-42 figure in war mode
/// stands in `idlewar`, which holds a weapon upright, where the plain `idle` lays it along the
/// hand. (The owner's six-race save carries **no** WAR bit - its armed heroes are job 42 with
/// 0xa0/0xb0 = RUN, START_WALK, CHECK_BATTLE - so the original's plain idle is what that save
/// shows; war mode is the state that changes the hold.)
#[test]
fn the_war_flag_draws_the_war_idle_of_every_idle_job() {
    use sf_game::figure::Figure;
    let mut hero = Figure::default();
    hero.job.id = sf_game::job::JobId(42);
    hero.job.flags = 0x00e0; // RUN | WAR | CHECK_BATTLE
    assert!(super::figures::war_idle(&hero), "job 42 with WAR");
    hero.job.flags = 0x00a0;
    assert!(!super::figures::war_idle(&hero), "job 42 without WAR");
    hero.job.id = sf_game::job::JobId(1);
    hero.job.flags = 0x00e0;
    assert!(super::figures::war_idle(&hero), "the civilian job with WAR");
    // And the pick itself answers the war movie for that flag (figure_anim).
    assert_eq!(
        sf_render::nothing_clip(0x00e0, 0, 1, 0),
        sf_render::ClipKind::IdleWar
    );
}

/// bqueue21: a **world** click that selects a building or a monument leaves the global build
/// menu up - a click outside the menu goes on to the world and the menu stays until its own
/// button closes it or a plan is chosen (`ingame/input.rs`), and the building and monument
/// windows sit in the bottom bar, clear of the menu's panel. Before, selecting a stone closed
/// the menu, so `buildq20_queue_plans`' "click buildmenu 13" after a click beside the monument
/// hit a menu that was no longer there and armed nothing. The HUD's own selection still closes
/// it (`select_monument`'s rule).
#[test]
fn a_world_click_that_selects_the_monument_keeps_the_build_menu_open() {
    use sf_game::rts::objects::SpecialObject;
    use sf_game::rts::Monument;

    let mut game = drill();
    let stone = Monument::placed(&SpecialObject {
        id: 9,
        kind: 0x303,
        cell: Cell::new(34, 32),
        angle: 0,
        capacity: 1,
    });
    game.world_for_script().rts.monuments.insert(9, stone);
    game.toggle_build_menu();
    assert!(game.build_menu_open(), "the button opened the menu");
    let px = ground(&game, Cell::new(34, 32));
    at(&mut game, px);
    click(&mut game, LiveButton::Left);
    assert_eq!(game.rts.monument, Some(9), "the click selected the stone");
    assert!(
        game.build_menu_open(),
        "a world selection leaves the menu up for its plans"
    );
    assert_eq!(game.rts_placing(), None, "and arms nothing");
    // The HUD's own selection (the monument button) still closes it: the window takes the bar.
    game.select_monument(Some(9));
    assert!(!game.build_menu_open());
}

/// SIM-03 (`0x006FBE11` -> `0x006A29E0`): the placement's figure list is the player's selection
/// in its own order - the hero included, whose level the add takes - and the menu's workers
/// follow it. Before, the list held only `selected_workers`, so a hero first in the selection
/// could never decide a site's level.
#[test]
fn a_placements_list_keeps_the_selections_order() {
    let hero = 1u16;
    let worker = 7u16;
    let idle = 9u16;
    let list = super::rtsplay::build_list(&[hero, worker], vec![worker, idle]);
    assert_eq!(
        list,
        vec![hero, worker, idle],
        "the selection first, no duplicate, then the menu's pick"
    );
    assert_eq!(
        list.first(),
        Some(&hero),
        "the hero's level reaches the add"
    );
    // No selection (the global menu alone): its workers keep the order the menu picked.
    assert_eq!(
        super::rtsplay::build_list(&[], vec![worker, idle]),
        vec![worker, idle]
    );
}

/// SAV-10/MOD-02-24: a custom campaign's starter kit applies its `[Equipment]` over the school
/// kit the creation screen chose - the campaign kit's slots win, the school kit's other slots stay
/// (the engine reads the campaign preset after the school one, `startGame_helper` `0x0018FC90`).
#[test]
fn a_campaign_kits_equipment_is_worn_over_the_school_kits() {
    let school = sf_game::avatar::StarterKit {
        equipment: vec![(1, 3179), (2, 578), (5, 900)],
        spellbook: vec![33],
        memorized: vec![43],
        runeboard: Vec::new(),
    };
    // No campaign kit: the school kit unchanged.
    assert_eq!(super::world::merged_starter(&school, None), school);
    // Two slots named: those take the campaign's items, slot 5 keeps the school kit's.
    let campaign = sf_game::avatar::StarterKit {
        equipment: vec![(1, 4711), (2, 4712)],
        spellbook: Vec::new(),
        memorized: Vec::new(),
        runeboard: Vec::new(),
    };
    let worn = super::world::merged_starter(&school, Some(&campaign));
    let by_slot = |slot: u8| {
        worn.equipment
            .iter()
            .filter(|(s, _)| *s == slot)
            .map(|(_, item)| *item)
            .collect::<Vec<_>>()
    };
    assert_eq!(by_slot(1), vec![4711], "the campaign kit's right hand");
    assert_eq!(by_slot(2), vec![4712], "the campaign kit's chest");
    assert_eq!(by_slot(5), vec![900], "the school kit's legs stay");
    // A kit with no equipment changes nothing else.
    assert_eq!(worn.spellbook, school.spellbook);
}

/// A small battle: the hero and two soldiers of race 100 against three monsters of race 110 (at
/// war with each other), so the ticks draw random numbers (CORE-01-15).
fn speed_battle() -> (Game, Vec<u16>) {
    use sf_game::battle::RaceBattle;
    let jobs = JobTable::from_millis(&[
        (sf_game::JobId::WARRIOR_NOTHING, 500),
        (sf_game::JobId::GOTO, 790),
    ]);
    let mut world = World::new(MapGrid::flat(64), jobs);
    let row = |faction| RaceBattle {
        faction,
        ..RaceBattle::default()
    };
    world.set_battle_rules(sf_game::BattleRules::from_rows(
        &[(100, row(1)), (110, row(2))],
        &[((1, 2), -100), ((2, 1), -100)],
    ));
    let mut slots = Vec::new();
    for (at, race, owner) in [
        ((10, 10), 100, 1),
        ((12, 14), 100, 1),
        ((14, 10), 100, 1),
        ((24, 10), 110, 0),
        ((24, 14), 110, 0),
        ((26, 12), 110, 0),
    ] {
        let slot = world.spawn_figure(0, Cell::new(at.0, at.1), owner).unwrap();
        let f = world.figure_mut(slot).unwrap();
        f.race = race;
        f.stats.get_mut(sf_game::AttributeId::WalkSpeed).base = 100;
        f.stats.get_mut(sf_game::AttributeId::Life).base = 60;
        f.stats.get_mut(sf_game::AttributeId::Stamina).base = 60;
        f.melee.min_range = 1;
        f.melee.max_range = 1;
        slots.push(slot);
    }
    let hero = slots[0];
    let live = build_live_scene(&world, Some(hero)).unwrap();
    (Game::new(world, live, hero, false), slots)
}

/// Press and release `key` once.
fn press(game: &mut Game, key: LiveKey) {
    for pressed in [true, false] {
        send(game, LiveEvent::Key { key, pressed });
    }
}

/// Play the battle at `speed` with frames of 30 ms (never more than one tick a frame, up to 3x),
/// giving the same orders at the same ticks, and return the state hash at tick 120 and the
/// frames it took.
fn play_battle(speed_keys: &[LiveKey]) -> (u64, u32, f32) {
    let (mut game, slots) = speed_battle();
    for key in speed_keys {
        press(&mut game, *key);
    }
    let before = super::set_frame_time(Some(Duration::from_millis(30)));
    let (mut frames, mut ordered) = (0, 0);
    while game.sim_tick() < 120 {
        let tick = game.sim_tick();
        if ordered == 0 && tick == 5 {
            game.select_many(slots[..3].to_vec());
            game.world_click(Cell::new(22, 12), None);
            ordered = 1;
        }
        if ordered == 1 && tick == 60 {
            game.world_click(Cell::new(10, 20), None);
            ordered = 2;
        }
        game.frame(VIEWPORT);
        frames += 1;
    }
    super::set_frame_time(before);
    assert_eq!(game.sim_tick(), 120, "a frame never ran two ticks");
    (game.world().state_hash(), frames, game.chosen_speed())
}

#[test]
fn the_game_speed_changes_the_frames_a_tick_takes_and_nothing_in_the_sim() {
    let (slow, slow_frames, a) = play_battle(&[LiveKey::NumpadMinus, LiveKey::NumpadMinus]);
    let (normal, normal_frames, b) = play_battle(&[]);
    let (fast, fast_frames, c) = play_battle(&[
        LiveKey::NumpadPlus,
        LiveKey::NumpadPlus,
        LiveKey::NumpadPlus,
    ]);
    assert_eq!([a, b, c], [0.5, 1.0, 3.0]);
    assert_eq!(slow, normal, "0.5x plays the same game");
    assert_eq!(fast, normal, "3x plays the same game");
    // 30 ms a frame: 3.33 frames a tick at 1x, twice that at 0.5x, a third at 3x.
    assert!((795..=802).contains(&slow_frames), "{slow_frames}");
    assert!((398..=401).contains(&normal_frames), "{normal_frames}");
    assert!((133..=135).contains(&fast_frames), "{fast_frames}");
}

/// UI-01-361 (tips213): in a session the info text box is the window's own; the world's state
/// (what `IsInfoTextActive` reads and the lockstep hash covers) follows ticks and the scripts'
/// output alone. One peer's speech ends, the other presses Enter: the worlds stay equal.
#[test]
fn in_a_session_the_info_box_is_the_windows_and_the_worlds_info_state_is_the_same_on_both_peers() {
    let (mut a, _) = speed_battle();
    let (mut b, _) = speed_battle();
    a.keep_session(true);
    b.keep_session(true);
    assert_eq!(
        a.world_ref().sync_hash(),
        b.world_ref().sync_hash(),
        "same start"
    );
    for g in [&mut a, &mut b] {
        g.queue_info_text("TutInfo001".into(), "erster Tipp".into(), 1, true);
        g.queue_info_text("TutInfo002".into(), "zweiter Tipp".into(), 1, true);
        g.queue_info_text("TutInfo003".into(), "letzter Tipp".into(), 1, false);
    }
    a.step_once();
    b.step_once();
    // The world keeps the script's own words (no UI here, so the box's text is the same).
    assert_eq!(a.world_ref().info_text.shown.tag, "TutInfo001");
    assert_eq!(b.world_ref().info_text.shown.text, "erster Tipp");
    let tick = a.sim_tick();
    assert_eq!(tick, b.sim_tick());
    assert!(a.world_ref().info_text.timed && b.world_ref().info_text.timed);
    // Peer a hears its speech end; peer b presses Enter. Both change this window's box only.
    a.info_voice(sf_ui::VoiceStatus::Done);
    assert!(b.dismiss_info_text(), "the Enter closes the window's text");
    for _ in 0..5 {
        a.step_once();
        b.step_once();
    }
    assert_eq!(
        a.world_ref().info_text,
        b.world_ref().info_text,
        "the worlds' info text stays one"
    );
    assert_eq!(
        a.world_ref().sync_report(),
        b.world_ref().sync_report(),
        "nothing in the hash differs"
    );
    // The boxes differ: b has gone on to the second text, a waits out its 2.5 s pause.
    assert_eq!(b.info_box.shown.tag, "TutInfo002");
    assert_eq!(a.info_box.shown.tag, "");
    // Ticks alone end the world's text at 6 s on both alike (0x00A51E70); the 2.5 s gap
    // (0x009DE860) then brings the next, and the boxes do not decide any of it.
    let mut steps = 0;
    while a.world_ref().info_text.shown.tag == "TutInfo001" && steps < 400 {
        a.step_once();
        b.step_once();
        steps += 1;
    }
    assert_eq!(a.sim_tick(), tick + 60, "six seconds after it came up");
    assert_eq!(a.world_ref().info_text.shown.tag, "");
    assert_eq!(a.world_ref().info_text, b.world_ref().info_text);
    while a.world_ref().info_text.shown.tag != "TutInfo002" && steps < 700 {
        a.step_once();
        b.step_once();
        steps += 1;
    }
    assert_eq!(a.sim_tick(), tick + 60 + 25, "2.5 seconds later");
    assert_eq!(b.world_ref().info_text.shown.tag, "TutInfo002");
    assert_eq!(a.world_ref().sync_hash(), b.world_ref().sync_hash());
    assert_eq!(a.world_ref().sync_report(), b.world_ref().sync_report());
    // In a single game the world's state is the box: Enter ends the text there at once.
    let (mut solo, _) = speed_battle();
    solo.queue_info_text("TutInfo001".into(), "erster Tipp".into(), 1, true);
    solo.step_once();
    assert!(solo.dismiss_info_text());
    assert_eq!(
        solo.world_ref().info_text.shown.tag,
        "",
        "the single game's text is gone"
    );
}

#[test]
fn the_speed_keys_are_refused_in_a_network_game_and_a_new_game_starts_at_one() {
    let (mut game, _) = speed_battle();
    assert_eq!(game.chosen_speed(), 1.0);
    press(&mut game, LiveKey::NumpadPlus);
    assert_eq!(game.chosen_speed(), 1.5);
    press(&mut game, LiveKey::NumpadStar);
    assert_eq!(game.chosen_speed(), 1.0);
    game.keep_session(true);
    for key in [LiveKey::NumpadPlus, LiveKey::NumpadMinus] {
        press(&mut game, key);
        assert_eq!(game.chosen_speed(), 1.0, "{key:?}");
    }
    assert_eq!(speed_battle().0.chosen_speed(), 1.0);
}

#[test]
fn a_paused_game_at_triple_speed_stands_and_runs_on_at_triple_speed() {
    let (mut game, _) = speed_battle();
    for _ in 0..3 {
        press(&mut game, LiveKey::NumpadPlus);
    }
    let before = super::set_frame_time(Some(Duration::from_millis(100)));
    game.frame(VIEWPORT);
    assert_eq!((game.sim_tick(), game.running_speed()), (3, 3.0));
    press(&mut game, LiveKey::P);
    for _ in 0..5 {
        game.frame(VIEWPORT);
    }
    assert_eq!((game.sim_tick(), game.running_speed()), (3, 1.0));
    press(&mut game, LiveKey::P);
    game.frame(VIEWPORT);
    super::set_frame_time(before);
    assert_eq!((game.sim_tick(), game.running_speed()), (6, 3.0));
}
