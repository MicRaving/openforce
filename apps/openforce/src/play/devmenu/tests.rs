// SPDX-License-Identifier: GPL-3.0-or-later
//! The dev menu's tests: the pure layout at the owner's window sizes, the input handling and the
//! sim commands (the queue is applied between ticks). The world here is bare (no unit table), so
//! the pick lists fall back to raw numbers; the catalogue functions have their own tests.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::field_reassign_with_default
)]

use super::*;
use sf_game::{Figure, JobTable, MapGrid, World};

/// The dev menu's speed scale is process-wide (`mod.rs` `SPEED_SCALE`), and so are the renderer
/// switches its visual and lab rows write (`sf_render::quality`, `devtweak`), so tests that can
/// change them must not run side by side with one that reads them: each test takes the binary's
/// shared lock for them (`test_locks::render_settings`; the app itself runs one window thread, so
/// nothing is serialised in the game).
fn serial() -> std::sync::MutexGuard<'static, ()> {
    crate::test_locks::render_settings()
}

fn game() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(32, 32),
            ..Figure::default()
        },
    );
    let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
    Game::new(world, live, 1, false)
}

fn press(game: &mut Game, key: LiveKey) {
    game.event(LiveEvent::Key { key, pressed: true }, (800, 600));
    game.event(
        LiveEvent::Key {
            key,
            pressed: false,
        },
        (800, 600),
    );
}

fn open(game: &mut Game) {
    let ctrl = |pressed| LiveEvent::Key {
        key: LiveKey::Ctrl,
        pressed,
    };
    game.event(ctrl(true), (800, 600));
    press(game, LiveKey::Insert);
    game.event(ctrl(false), (800, 600));
}

fn select(game: &mut Game, id: Id) {
    // The row's own page (the Lighting lab rows are a page of their own), then Down until it is
    // chosen - at most one lap, so a row that is not on the page fails instead of hanging.
    game.devmenu.show_page(in_lab_page(id));
    for _ in 0..=rows().len() {
        if rows()[game.devmenu.sel].0 == id {
            return;
        }
        press(game, LiveKey::Down);
    }
    panic!("row {id:?} is not on the page");
}

#[test]
fn ctrl_insert_opens_and_escape_closes_without_leaving_the_game() {
    let _serial = serial();
    let mut g = game();
    assert!(!g.devmenu.open);
    open(&mut g);
    assert!(g.devmenu.open);
    assert_eq!(
        g.devmenu.vals[Id::TeleX as usize],
        32.0,
        "opens on the avatar"
    );
    press(&mut g, LiveKey::Escape);
    assert!(!g.devmenu.open);
    assert!(!g.exit, "Escape closed the menu, not the game");
}

#[test]
fn an_open_menu_takes_the_game_keys() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    g.event(
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
        (800, 600),
    );
    assert!(!g.held.is(LiveKey::W));
}

#[test]
fn spawn_goes_through_the_queue_and_lands_on_the_next_tick() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    select(&mut g, Id::SpawnCount);
    g.event(LiveEvent::Text('3'), (800, 600));
    press(&mut g, LiveKey::Down);
    press(&mut g, LiveKey::Down);
    press(&mut g, LiveKey::Enter);
    let before = g.world.figures().count();
    assert_eq!(g.devmenu.queue.len(), 1, "queued, not applied");
    assert_eq!(g.world.figures().count(), before);
    g.step_once();
    assert_eq!(g.world.figures().count(), before + 3);
    assert!(g.devmenu.queue.is_empty());
}

#[test]
fn teleport_and_invincible_are_commands() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    select(&mut g, Id::TeleX);
    g.event(LiveEvent::Text('1'), (800, 600));
    g.event(LiveEvent::Text('0'), (800, 600));
    press(&mut g, LiveKey::Down);
    g.event(LiveEvent::Text('1'), (800, 600));
    g.event(LiveEvent::Text('0'), (800, 600));
    press(&mut g, LiveKey::Down);
    press(&mut g, LiveKey::Enter);
    press(&mut g, LiveKey::Down);
    press(&mut g, LiveKey::Right);
    assert_eq!(
        g.devmenu.queue,
        vec![
            DevCommand::Teleport(Cell::new(10, 10)),
            DevCommand::Invincible(true)
        ]
    );
    g.step_once();
    let f = g.world.figure(1).unwrap();
    assert_eq!((f.cell.x, f.cell.y), (10, 10));
    assert!(f.has_flag(figure_flags::UNKILLABLE));
}

#[test]
fn give_xp_takes_the_hero_to_the_level_its_total_reaches() {
    let _serial = serial();
    let mut g = game();
    let mut catalog = sf_game::experience::XpCatalog::default();
    for (level, xp) in [(1, 0), (2, 30), (3, 165), (4, 400), (5, 800), (6, 1500)] {
        catalog.insert_level(level, xp);
    }
    g.world.xp.catalog = Some(std::sync::Arc::new(catalog));
    g.world.figure_mut(1).unwrap().level = 1;
    open(&mut g);
    // The default 1000 reaches level 5 (800) at once; the next 1000 level 6 (1500).
    select(&mut g, Id::XpDo);
    let mut levels = Vec::new();
    for _ in 0..2 {
        press(&mut g, LiveKey::Enter);
        g.step_once();
        levels.push(g.world.figure(1).unwrap().level);
    }
    assert_eq!(levels, vec![5, 6]);
    assert_eq!(g.world.xp.hero(1).unwrap().stat_points, 25);
}

#[test]
fn goods_gold_and_the_economy_switches_are_commands() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    // One kind (id 1, wood) by 1000, then every kind, then the fill action.
    let side = crate::ingame::GameUi::resource_side(&g.world, 1);
    // A bare world has no goods table: name wood and stone by hand.
    g.devmenu.goods = [(0, "all goods"), (1, "Wood"), (2, "Stone")]
        .into_iter()
        .map(|(id, name)| Pick {
            id,
            name: name.to_string(),
        })
        .collect();
    select(&mut g, Id::GoodKind);
    g.event(LiveEvent::Text('1'), (800, 600));
    select(&mut g, Id::GoodDo);
    press(&mut g, LiveKey::Enter);
    g.step_once();
    assert_eq!(g.world.rts.stocks.get(1).amount(side, 1), 1000);
    assert_eq!(g.world.rts.stocks.get(1).amount(side, 2), 0, "only wood");
    select(&mut g, Id::GoodFill);
    press(&mut g, LiveKey::Enter);
    g.step_once();
    assert_eq!(g.world.rts.stocks.get(1).amount(side, 2), FILL_GOODS);
    assert_eq!(
        g.world.rts.stocks.get(1).amount(side, 1),
        FILL_GOODS,
        "fill raises to the target"
    );
    // Gold is paid in gold units: 100 gold = 1,000,000 copper.
    select(&mut g, Id::GoldDo);
    press(&mut g, LiveKey::Enter);
    g.step_once();
    assert_eq!(g.world.loot.copper(1), 100 * COPPER_PER_GOLD);
    // The switches live in the world, off by default, and the menu shows the world's state.
    assert!(g.world.rts.dev_fast_build.is_empty());
    select(&mut g, Id::FastBuild);
    press(&mut g, LiveKey::Right);
    select(&mut g, Id::IgnoreReq);
    press(&mut g, LiveKey::Right);
    g.step_once();
    assert!(g.world.rts.dev_fast_build.contains(&1));
    assert!(g.world.rts.dev_ignore_requirements.contains(&1));
    press(&mut g, LiveKey::Escape);
    open(&mut g);
    assert_eq!(g.devmenu.value_text(row_of(Id::FastBuild)), "on");
    assert_eq!(g.devmenu.value_text(row_of(Id::IgnoreReq)), "on");
}

#[test]
fn the_fog_switch_reveals_and_restores() {
    let _serial = serial();
    let mut g = game();
    let side = g.world.grid.size();
    g.world.visibility.enable(&[1], side);
    assert!(!g.world.explored_by(1, Cell::new(0, 0)));
    open(&mut g);
    assert_eq!(
        g.devmenu.value_text(row_of(Id::Fog)),
        "on",
        "opens on the state"
    );
    select(&mut g, Id::Fog);
    press(&mut g, LiveKey::Left);
    assert_eq!(g.devmenu.queue, vec![DevCommand::Fog(false)]);
    g.step_once();
    assert!(!g.world.visibility.is_enabled(), "off reveals everything");
    assert!(g.world.explored_by(1, Cell::new(0, 0)));
    // On again puts the saved grid back.
    select(&mut g, Id::Fog);
    press(&mut g, LiveKey::Right);
    g.step_once();
    assert!(g.world.visibility.is_enabled());
    assert!(
        !g.world.explored_by(1, Cell::new(0, 0)),
        "the fog's own grid comes back"
    );
}

#[test]
fn the_speed_row_scales_the_fixed_clock() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    select(&mut g, Id::Speed);
    assert_eq!(g.devmenu.value_text(row_of(Id::Speed)), "1x");
    // Ctrl+Right steps the choice once (the choice wraps by one regardless of the multiplier).
    press(&mut g, LiveKey::Right);
    assert_eq!(g.devmenu.value_text(row_of(Id::Speed)), "2x");
    assert!((speed_scale() - 2.0).abs() < 1e-6);
    press(&mut g, LiveKey::Left);
    assert!((speed_scale() - 1.0).abs() < 1e-6);
}

/// O5-31: the rows open on the owner's defaults - wind strength 3, moon 1.30, ambient 0.80
/// (owner 2026-11-27; the 1.50/1.00 pair this test pinned was the older decision, and
/// `sf_render::devtweak`'s own tests assert the current pair).
#[test]
fn the_visual_rows_open_on_the_owners_defaults() {
    let menu = DevMenu::default();
    assert_eq!(menu.value_text(Id::WindSpeed as usize), "3");
    assert_eq!(menu.value_text(Id::Moon as usize), "1.30");
    assert_eq!(menu.value_text(Id::Ambient as usize), "0.80");
    assert_eq!(menu.v(Id::WindSpeed), 3.0);
}

#[test]
fn numbers_clamp_and_stay_on_their_grid() {
    let _serial = serial();
    let mut menu = DevMenu::default();
    menu.open = true;
    menu.show_page(false);
    while rows()[menu.sel].0 != Id::Sun {
        menu.key(LiveKey::Down, false, false);
    }
    for _ in 0..3 {
        menu.key(LiveKey::Right, false, false);
    }
    assert_eq!(menu.value_text(menu.sel), "1.30");
    menu.key(LiveKey::Right, false, true);
    assert_eq!(menu.value_text(menu.sel), "4.00");
    assert!(menu.visuals_dirty);
}

fn metrics() -> Metrics {
    Metrics {
        line: 22,
        label_w: 210,
        value_w: 150,
    }
}

/// The window sizes the owner plays at, plus a small one.
const WINDOWS: [(i32, i32); 4] = [(1920, 1080), (1280, 720), (1024, 768), (800, 600)];

fn row_of(id: Id) -> usize {
    rows().iter().position(|(i, _, _)| *i == id).unwrap()
}

#[test]
fn the_panel_stays_inside_the_window_at_every_size() {
    let _serial = serial();
    for (w, h) in WINDOWS {
        let l = Layout::new((w, h), &metrics(), rows().len(), 0);
        let p = l.panel;
        assert!(p.x >= 0 && p.y >= 0, "{w}x{h}");
        assert!(p.x + p.w <= w && p.y + p.h <= h, "{w}x{h}: {p:?}");
        for slot in 0..l.shown {
            let r = l.row_rect(slot);
            assert!(r.y >= p.y && r.y + r.h <= p.y + p.h, "{w}x{h} slot {slot}");
            assert!(r.x >= p.x && r.x + r.w <= p.x + p.w);
            for part in [l.dec_rect(slot), l.value_rect(slot), l.inc_rect(slot)] {
                assert!(part.x >= r.x && part.x + part.w <= r.x + r.w);
            }
        }
    }
    // A tall window shows every row and has no scroll bar; a short one scrolls. (Round 60 moved
    // the "tall" size from 1080p to 4K: the ECONOMY rows made the panel longer than 1080 lines;
    // the panel scrolls there like in a short window, which the other tests cover.)
    assert!(Layout::new((3840, 2160), &metrics(), rows().len(), 0)
        .track
        .is_none());
    assert!(Layout::new((1280, 720), &metrics(), rows().len(), 0)
        .track
        .is_some());
}

#[test]
fn every_control_is_hit_where_it_is_drawn() {
    let _serial = serial();
    let l = Layout::new((1280, 720), &metrics(), rows().len(), 5);
    for slot in 0..l.shown {
        let row = l.first + slot;
        let mid = |r: Rect| (r.x + r.w / 2, r.y + r.h / 2);
        let (x, y) = mid(l.dec_rect(slot));
        assert_eq!(l.hit(x, y), Hit::Dec(row));
        let (x, y) = mid(l.inc_rect(slot));
        assert_eq!(l.hit(x, y), Hit::Inc(row));
        let (x, y) = mid(l.value_rect(slot));
        assert!(matches!(l.hit(x, y), Hit::Value { row: r, .. } if r == row));
        assert_eq!(l.hit(l.label_x + 2, y), Hit::Row(row));
    }
    let c = l.close;
    assert_eq!(l.hit(c.x + c.w / 2, c.y + c.h / 2), Hit::Close);
    let t = l.track.unwrap();
    assert_eq!(l.hit(t.x + t.w / 2, t.y + t.h / 2), Hit::Scroll);
    assert_eq!(l.hit(l.panel.x + 3, l.panel.y + l.panel.h - 3), Hit::Panel);
    let p = l.panel;
    for (x, y) in [
        (p.x - 1, p.y + 5),
        (p.x + p.w, p.y + 5),
        (p.x + 5, p.y + p.h),
    ] {
        assert_eq!(l.hit(x, y), Hit::Outside);
    }
    // The slider fraction runs from the box's left edge to its right edge.
    let v = l.value_rect(0);
    let y = v.y + 2;
    assert!(matches!(l.hit(v.x, y), Hit::Value { frac, .. } if frac == 0.0));
    assert!(matches!(l.hit(v.x + v.w - 1, y), Hit::Value { frac, .. } if frac > 0.99));
}

#[test]
fn the_scroll_bar_and_the_selection_keep_to_the_rows() {
    let _serial = serial();
    let l = Layout::new((1280, 720), &metrics(), rows().len(), 0);
    let span = rows().len() - l.shown;
    let track = l.track.unwrap();
    assert_eq!(l.scroll_for(-500), 0);
    assert_eq!(l.scroll_for(5000), span);
    let mid = l.scroll_for(track.y + track.h / 2);
    assert!(mid > 0 && mid < span);
    // A scroll past the end is held at the end.
    let past = Layout::new((1280, 720), &metrics(), rows().len(), 999);
    assert_eq!(past.first, span);
    let thumb = past.thumb().unwrap();
    assert_eq!(thumb.y + thumb.h, track.y + track.h);
    // Following the selection scrolls just enough.
    assert_eq!(l.follow(0), 0);
    assert_eq!(l.follow(l.shown - 1), 0);
    assert_eq!(l.follow(l.shown), 1);
    assert_eq!(l.follow(rows().len() - 1), rows().len() - l.shown);
}

#[test]
fn clicks_choose_step_slide_and_run() {
    let _serial = serial();
    let mut menu = DevMenu::default();
    menu.open = true;
    let sun = row_of(Id::Sun);
    menu.click(Hit::Inc(sun), false, false);
    assert_eq!(menu.sel, sun);
    assert_eq!(menu.value_text(sun), "1.10");
    menu.click(Hit::Dec(sun), false, true);
    assert_eq!(menu.value_text(sun), "0.00", "Ctrl steps x100, clamped");
    assert!(menu.visuals_dirty);
    // The value box is a slider: half way across 0..4 is 2.0.
    menu.click(
        Hit::Value {
            row: sun,
            frac: 0.5,
        },
        false,
        false,
    );
    assert_eq!(menu.value_text(sun), "2.00");
    assert_eq!(menu.drag, Some(Drag::Slider(sun)));
    // A switch flips on a click and queues its command; a choice cycles.
    let inv = row_of(Id::Invincible);
    menu.click(
        Hit::Value {
            row: inv,
            frac: 0.5,
        },
        false,
        false,
    );
    assert_eq!(menu.queue, vec![DevCommand::Invincible(true)]);
    let weather = row_of(Id::Weather);
    menu.click(Hit::Inc(weather), false, false);
    assert_eq!(menu.value_text(weather), "clear");
    // An action row runs wherever it is hit; a header does nothing and is not chosen.
    let heal = row_of(Id::Heal);
    menu.click(Hit::Row(heal), false, false);
    assert_eq!(menu.queue.last(), Some(&DevCommand::Heal));
    let head = row_of(Id::UnitHead);
    menu.click(Hit::Inc(head), false, false);
    assert_eq!(menu.sel, heal);
    menu.click(Hit::Close, false, false);
    assert!(!menu.open);
}

#[test]
fn dragging_a_slider_follows_the_pointer_and_stays_on_the_grid() {
    let _serial = serial();
    let l = Layout::new((1280, 720), &metrics(), rows().len(), 0);
    let mut menu = DevMenu::default();
    let hour = row_of(Id::Hour);
    menu.drag = Some(Drag::Slider(hour));
    let v = l.value_rect(0);
    menu.drag_to(&l, v.x + v.w / 2, 0);
    // About half way across -0.25..23.75 on a 0.25 grid.
    assert!(
        (menu.v(Id::Hour) - 11.75).abs() < 0.3,
        "{}",
        menu.v(Id::Hour)
    );
    menu.drag_to(&l, 5000, 0);
    assert_eq!(menu.v(Id::Hour), 23.75);
    menu.drag_to(&l, -5000, 0);
    assert_eq!(menu.value_text(hour), "auto");
}

/// INPUT-01-24 with the menu open: a right press over the panel is the menu's (no drag, no
/// pointer pin); one outside it is the game's, pins the pointer, and the raw travel that
/// follows reaches the camera, not the panel.
#[test]
fn the_panel_keeps_its_pointer_and_a_camera_drag_outside_it_pins_the_pointer() {
    let _serial = serial();
    use sf_render::PointerLock;
    let mut g = game();
    open(&mut g);
    let l = Layout::new((800, 600), &metrics(), rows().len(), 0);
    let right = |pressed| LiveEvent::Button {
        button: LiveButton::Right,
        pressed,
    };
    let at = |x: i32, y: i32| LiveEvent::Cursor {
        x: x as f32,
        y: y as f32,
    };
    let _ = g.dev_menu_mouse(at(l.panel.x + 20, l.panel.y + 20), Some(&l));
    assert_eq!(
        g.dev_menu_mouse(right(true), Some(&l)),
        None,
        "the press over the panel is the menu's, so the game never pins for it"
    );
    assert!(g.right.is_none());
    assert_eq!(g.dev_menu_event(right(false)), None);
    // Outside the panel the game has the press.
    g.event(at(700, 500), (800, 600));
    g.event(right(true), (800, 600));
    assert!(g.right.is_some());
    assert_eq!(g.frame((800, 600)).pointer_lock, PointerLock::Pin);
    let before = g.camera.target;
    g.event(LiveEvent::Motion { dx: 30.0, dy: 0.0 }, (800, 600));
    assert_ne!(g.camera.target, before, "the raw travel pans the view");
    g.event(right(false), (800, 600));
    assert_eq!(g.frame((800, 600)).pointer_lock, PointerLock::Free);
}

#[test]
fn the_pointer_over_the_panel_is_the_menus_and_elsewhere_the_games() {
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    let l = Layout::new((800, 600), &metrics(), rows().len(), 0);
    let left = |pressed| LiveEvent::Button {
        button: LiveButton::Left,
        pressed,
    };
    let at = |x: i32, y: i32| LiveEvent::Cursor {
        x: x as f32,
        y: y as f32,
    };
    let inside = at(l.panel.x + 20, l.panel.y + 20);
    let outside = at(700, 500);
    // Entering the panel tells the game the pointer left; moving within it says nothing.
    assert_eq!(
        g.dev_menu_mouse(inside, Some(&l)),
        Some(LiveEvent::CursorLeft)
    );
    assert_eq!(g.dev_menu_mouse(inside, Some(&l)), None);
    assert_eq!(g.dev_menu_mouse(outside, Some(&l)), Some(outside));
    // A click outside the panel reaches the game, press and release.
    assert_eq!(g.dev_menu_mouse(left(true), Some(&l)), Some(left(true)));
    assert_eq!(g.dev_menu_event(left(false)), Some(left(false)));
    // A click on a row is the menu's, and so is its release; the wheel over the panel scrolls.
    let v = l.value_rect(1);
    let _ = g.dev_menu_mouse(at(v.x + 3, v.y + 3), Some(&l));
    assert_eq!(g.dev_menu_mouse(left(true), Some(&l)), None);
    assert_eq!(g.devmenu.sel, l.first + 1);
    assert_eq!(g.dev_menu_event(left(false)), None);
    assert_eq!(g.dev_menu_mouse(LiveEvent::Wheel(-1.0), Some(&l)), None);
    assert_eq!(g.devmenu.scroll, 3);
    // The x closes the menu and its release does not reach the game.
    let c = l.close;
    let _ = g.dev_menu_mouse(at(c.x + 2, c.y + 2), Some(&l));
    assert_eq!(g.dev_menu_mouse(left(true), Some(&l)), None);
    assert!(!g.devmenu.open);
    assert_eq!(g.dev_menu_event(left(false)), None);
    assert_eq!(g.dev_menu_event(left(false)), Some(left(false)));
    // Row 1's value box is the Time-of-day slider, and the click near its left edge pinned the
    // process-wide dev hour at night (and the day to the frame clock). Put both back before the
    // lock lets go: a later test that reads the game clock's day (sound_day, the lanterns) must
    // not see this click's night (round 28, flock test).
    crate::scenario::set_dev_hour(None);
    sf_render::live_window::follow_game_day(false);
}

#[test]
fn items_and_spells_show_their_names_and_search_by_them() {
    let _serial = serial();
    let mut menu = DevMenu::default();
    menu.open = true;
    menu.items = vec![
        Pick {
            id: 3,
            name: "Ring of Might".to_string(),
        },
        Pick {
            id: 12,
            name: "Healing Potion".to_string(),
        },
    ];
    menu.spells = vec![Pick {
        id: 9,
        name: "Fireball".to_string(),
    }];
    let item = row_of(Id::ItemNumber);
    menu.sel = item;
    assert_eq!(menu.value_text(item), "1", "a nameless id shows the id");
    menu.text('h');
    menu.text('e');
    assert_eq!(
        menu.v(Id::ItemNumber),
        12.0,
        "a name search picks the entry"
    );
    assert_eq!(menu.value_text(item), "12 (Healing Potion)");
    menu.key(LiveKey::Backspace, false, false);
    menu.key(LiveKey::Backspace, false, false);
    menu.text('R');
    menu.text('I');
    menu.text('N');
    menu.text('G');
    assert_eq!(menu.value_text(item), "3 (Ring of Might)", "ignores case");
    menu.key(LiveKey::Enter, false, false);
    menu.text('7');
    assert_eq!(menu.v(Id::ItemNumber), 3.0, "an unlisted id is not taken");
    menu.key(LiveKey::Enter, false, false);
    menu.text('1');
    menu.text('2');
    assert_eq!(
        menu.value_text(item),
        "12 (Healing Potion)",
        "a listed id is"
    );
    let spell = row_of(Id::SpellNumber);
    menu.sel = spell;
    menu.key(LiveKey::Enter, false, false);
    menu.text('f');
    assert_eq!(menu.value_text(spell), "9 (Fireball)");
    let count = row_of(Id::SpawnCount);
    menu.sel = count;
    menu.key(LiveKey::Enter, false, false);
    menu.text('x');
    assert_eq!(
        menu.v(Id::SpawnCount),
        1.0,
        "letters do nothing on a plain number"
    );
}

/// The lighting lab (RENDER-01-R37-xlab36-1): a row writes the renderer's override, Delete puts it
/// back, and the default of every row is the renderer's own constant.
#[test]
fn lab_rows_write_the_renderer_and_delete_resets_them() {
    use sf_render::devtweak::{lab, reset_lab_all, Lab};
    let _serial = serial();
    let mut g = game();
    open(&mut g);
    select(&mut g, Id::LExposure);
    press(&mut g, LiveKey::Right);
    assert!(
        (lab(Lab::Exposure) - 1.05).abs() < 1e-4,
        "{}",
        lab(Lab::Exposure)
    );
    assert!(g.devmenu.off_default(g.devmenu.sel), "a moved row shows");
    press(&mut g, LiveKey::Delete);
    assert_eq!(lab(Lab::Exposure), 1.0);
    // A switch row: the tone curve goes off and comes back with reset all.
    select(&mut g, Id::LTone);
    press(&mut g, LiveKey::Right);
    assert_eq!(lab(Lab::ToneCurve), 0.0);
    g.devmenu.reset_lab_rows();
    g.devmenu.apply_visuals();
    assert_eq!(lab(Lab::ToneCurve), 1.0);
    reset_lab_all();
}

/// Every lab row is in the table in the renderer's order, with its label and default.
#[test]
fn the_lab_rows_are_the_renderers_table() {
    use sf_render::devtweak::{LAB_COUNT, LAB_ROWS};
    let g = DevMenu::default();
    for (i, r) in LAB_ROWS.iter().enumerate() {
        let (id, label, kind) = &ALL_ROWS[Id::LSky as usize + i];
        assert_eq!(*label, r.label);
        assert_eq!(lab::lab_key(*id), Some(r.key));
        assert_eq!(g.v(*id), r.def, "{label}");
        assert_eq!(matches!(kind, Kind::Toggle), r.toggle, "{label}");
    }
    assert_eq!(LAB_ROWS.len(), LAB_COUNT);
    // The panel has a row for each, and none of the lab's rows is a header.
    assert!(ALL_ROWS.iter().any(|r| r.0 == Id::LabLighting));
}

/// F11 opens the menu on the lab only in a `--devtweak` game; the values print and the defaults
/// file round-trips.
#[test]
fn f11_opens_the_lab_only_with_the_flag_and_values_round_trip() {
    use sf_render::devtweak::{lab, reset_lab_all, Lab};
    let _serial = serial();
    let mut g = game();
    lab::set_enabled(false);
    press(&mut g, LiveKey::F11);
    assert!(!g.devmenu.open, "no flag, no lab");
    lab::set_enabled(true);
    press(&mut g, LiveKey::F11);
    assert!(g.devmenu.open);
    assert_eq!(rows()[g.devmenu.sel].0, Id::LabLighting);
    press(&mut g, LiveKey::F11);
    assert!(!g.devmenu.open, "F11 again closes");
    lab::set_enabled(false);
    open(&mut g);
    select(&mut g, Id::LAo);
    press(&mut g, LiveKey::Right);
    let report = g.devmenu.lab_report();
    assert!(
        report.contains("GTAO strength = 1.80 (default 1.70)"),
        "{report}"
    );
    let saved = g.devmenu.defaults_text();
    g.devmenu.reset_lab_rows();
    g.devmenu.apply_visuals();
    assert!((lab(Lab::AoStrength) - 1.7).abs() < 1e-4);
    assert!(g.devmenu.take_defaults(&saved) > 10);
    g.devmenu.apply_visuals();
    assert!(
        (lab(Lab::AoStrength) - 1.8).abs() < 1e-4,
        "{}",
        lab(Lab::AoStrength)
    );
    reset_lab_all();
}
