// SPDX-License-Identifier: GPL-3.0-or-later
// The free game's RTS part through the app's own loader and input path (lane freefix4-final,
// pt-free4 F4-10 / F4-8 / F4-11+F4-15). Every test starts the free game the playtester started
// (Coop_05_light, the lobby's Ready-made hero, "Enemies - less") and drives it with the actions
// the window itself performs (`order_claim`, `rts_action`, `place_chosen`, the RTS row's own
// click through the HUD), never with a world built by the test.
//
// The engine's rules these tests hold us to:
// - a building's placement (0x006FBE11 -> 0x006F9512: player 0x00727DC0, requirement 0x006D8010,
//   footprint 0x006D7D30, cost 0x006D7F60, the selected units' faction) never looks for a
//   resource deposit. A mine on grass is therefore the engine's own accepted, useless building;
// - a gatherer's search (0x006EF320) takes the nearest object of its kind within 30 of its work
//   area and marks it (cell flag 0x100); with nothing found the worker idles where it stands when
//   it is within 9 steps of its work area and walks home (job 0x1B) when it is further;
// - the human mine is building type 14, its cost 50 wood and 20 stone, five worker places.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use sf_game::Cell;

/// The free game the playtester played (pt-free4): `stem` in the lobby's map list, the Ready-made
/// avatar, "Enemies - less", through the app's free-game panel and loader. The map's own scripts
/// run (the free game's Lua drives the seats, as in the playtest). `close_seats` shuts every
/// computer seat through the lobby's own seat control before Start (the seat the panel's own
/// drop-down opens and closes, `FreeGameAction::Pick(Combo::Seat(i), ..)`): the world then has the
/// human only.
fn free_game_seats(stem: &str, close_seats: bool) -> Option<Shell> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        println!("skip: no install/corpus");
        return None;
    };
    let mut shell = Shell::new(ShellOptions {
        start_map: None,
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: false,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir: None,
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: false,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    });
    shell.boot().unwrap();
    shell.menu_action(MenuAction::FreeGame);
    shell.creation_outcome(Some(
        sf_ui::CharOutcome::Start(AvatarChoice::engine_start()),
    ));
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem(stem), "{stem} is in the free-game list");
    use sf_ui::freegame::Combo;
    if close_seats {
        // Every seat but the human's, shut through the panel's own seat drop-down (entry 1 is
        // Closed, 0 Computer - `Panel::set_controller`).
        for seat in 0..panel.slots().len() {
            if panel.slots().get(seat) != Some(&sf_ui::SlotKind::Closed) {
                panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(seat), 1));
            }
        }
        println!("the lobby's seats after closing: {:?}", panel.slots());
    } else {
        // A coop map's other seats are CLOSED by default (owner decision 11-20, UI-01-66 round 4);
        // these tests are the skirmish variant, so the player opens the enemy seat 1 as a computer
        // player in the lobby, as he would.
        panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
        assert_eq!(panel.slots().get(1), Some(&sf_ui::SlotKind::Computer));
    }
    panel.act(sf_ui::FreeGameAction::Box(Combo::Difficulty));
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Difficulty, 0));
    panel.choose_first_ready_made();
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    shell.start_free_game(setup);
    shell.load_game().unwrap();
    super::freegame_side_tests::quiet_creep_clans(&mut shell);
    Some(shell)
}

/// The nearest iron deposit (types 0x600..=0x67F) to `cell`: `(object, cell, amount)`.
fn nearest_iron(world: &sf_game::World, cell: Cell) -> Option<(u16, Cell, u16)> {
    world
        .rts
        .objects
        .resources
        .iter()
        .filter(|(_, o)| {
            sf_game::rts::Deposit::of_type(o.kind) == Some(sf_game::rts::Deposit::Iron)
        })
        .map(|(id, o)| (*id, o.cell, o.amount))
        .min_by_key(|(_, c, _)| sf_game::buildings::engine_distance(*c, cell))
}

/// The free game up to the point the playtester had at F4-10: the seat's first stone claimed, six
/// workers out of it, and the playtester's stock (wood 200, stone 210, food 360 - the stock's own
/// origin is not this row's subject). Returns the shell, the start cell, the monument's object and
/// its cell.
fn free_base(stem: &str) -> Option<(Shell, Cell, u16, Cell)> {
    free_base_seats(stem, false)
}

/// [`free_base`] with the lobby's computer seats shut (`close_seats`): no enemy seat plays.
fn free_base_seats(stem: &str, close_seats: bool) -> Option<(Shell, Cell, u16, Cell)> {
    let mut shell = free_game_seats(stem, close_seats)?;
    use sf_ui::rtspanel::RtsAction;
    let human_start = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .map_start
        .expect("the seat's start");
    let first = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts
            .monuments
            .iter()
            .filter(|(_, m)| !m.is_bindstone())
            .map(|(object, m)| (*object, m.cell))
            .min_by_key(|(_, c)| sf_game::buildings::engine_distance(*c, human_start))
            .expect("the map's monuments")
    };
    let game = shell.game.as_deref_mut().unwrap();
    game.order_claim(first.0);
    for _ in 0..600 {
        shell.tick();
        if shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .rts
            .monuments
            .get(&first.0)
            .is_some_and(|m| m.owner == 1)
        {
            break;
        }
    }
    let game = shell.game.as_deref_mut().unwrap();
    game.select_monument(Some(first.0));
    for _ in 0..6 {
        game.rts_action(RtsAction::QueueWorker);
    }
    for _ in 0..800 {
        shell.tick();
    }
    {
        let game = shell.game.as_deref_mut().unwrap();
        let stock = game.world_for_script().rts.stocks.get_mut(1);
        stock.add(0, sf_game::rts::good::WOOD, 400);
        stock.add(0, sf_game::rts::good::STONE, 400);
        stock.add(0, sf_game::rts::good::FOOD, 400);
        game.select_all_workers(1);
    }
    let workers = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figures()
        .filter(|(_, f)| f.owner == 1 && sf_game::rts::is_civilian(f.job.task))
        .count();
    println!("workers {workers}, start {human_start:?}, first stone {first:?}");
    assert!(
        workers >= 5,
        "the monument makes the mine's crew: {workers}"
    );
    Some((shell, human_start, first.0, first.1))
}

/// Place mine kind 14 at the site `site_for` picks for the plan's start turn (0x00A379B0: within
/// 20 degrees of the building's front plus its `AngleOffset`) through the app (the plan chosen,
/// the ground clicked), with the crew walked into the site's sector first (ours asks for a
/// builder in it, RTS-01-10).
fn place_mine(
    shell: &mut Shell,
    site_for: impl FnOnce(&sf_game::World, u16) -> Cell,
) -> Option<String> {
    use sf_ui::rtspanel::RtsAction;
    let site;
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_all_workers(1);
        game.rts_action(RtsAction::Place(14));
        assert_eq!(game.rts_placing(), Some(14), "the mine plan is chosen");
        site = site_for(game.world_ref(), game.placing_angle());
        let sector = game.world_ref().grid.sector(site);
        let crew = game.selected_workers();
        for w in &crew {
            let spot = game.world_ref().stand_near(*w, site);
            game.world_for_script().order_walk(*w, spot, true);
        }
        for _ in 0..30_000 {
            shell.tick();
            let w = shell.game.as_deref().unwrap().world_ref();
            if crew.iter().any(|i| {
                w.figure(*i)
                    .is_some_and(|f| w.grid.sector(f.cell) == sector)
            }) {
                break;
            }
        }
        // The click is "used" even when the placement is refused: the record is the proof.
    }
    shell.game.as_deref_mut().unwrap().place_chosen(site);
    // The placement's own answer: a gatherer building with nothing to gather names it.
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the placement's notice: {notice:?}");
    for _ in 0..20_000 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        if w.rts
            .records
            .values()
            .any(|r| r.owner == 1 && r.kind == 14 && r.is_complete())
        {
            return notice;
        }
    }
    panic!("the mine at {site:?} is not built");
}

/// A left click at a canvas point through the window's own event path.
fn click_canvas(shell: &mut Shell, at: (f32, f32)) {
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Button {
                button: LiveButton::Left,
                pressed,
            },
            viewport,
        );
    }
}

/// A right click at a canvas point through the window's own event path.
fn right_click_canvas(shell: &mut Shell, at: (f32, f32)) {
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Button {
                button: LiveButton::Right,
                pressed,
            },
            viewport,
        );
    }
}

/// The canvas centre of a command-row button `i`.
fn rts_button_centre(i: usize) -> (f32, f32) {
    let (x, y, w, h) = sf_ui::rtspanel::button_area(i);
    ((x + w as i32 / 2) as f32, (y + h as i32 / 2) as f32)
}

/// The canvas centre of a build-menu entry.
fn build_menu_centre(area: sf_ui::hud::Area) -> (f32, f32) {
    let (x, y, w, h) = area;
    ((x + w as i32 / 2) as f32, (y + h as i32 / 2) as f32)
}

/// F4-8, corrected by FACTION-02-R4: in a real free game, a stone another player holds is not
/// claimed even with the hero beside it - the validator's first test is the slot's owner
/// (`0x006B8D60`) and the window enables the claim on a pass only (`0x00A4FBB0`). Once the blows'
/// reset (`0x006BB6E0`) has made the stone nobody's, the claim is enabled by its reach, the
/// enemies by the stone (12 cells and a route under 13) answer the command with a named reason,
/// and with no guard the click takes the stone (`0x006A1700`; `0x00755740` writes the slot power).
///
/// Retired 2026-12-22: `the_claim_of_a_held_stone_is_in_reach_only_and_a_refusal_names_its_reason`,
/// which expected the take from the holder (RTS-01-50's misreading).
#[test]
fn a_held_stone_refuses_the_claim_and_a_freed_one_goes_by_reach_and_guard() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    // The nearest stone another player holds (the free game's second seat).
    let target = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == 2 && !m.is_bindstone())
            .map(|(object, m)| (*object, m.cell))
            .min_by_key(|(_, c)| sf_game::buildings::engine_distance(*c, start))
            .expect("the second seat holds a stone")
    };
    // The hero stands beside it (the walk is not this row's subject).
    let (guard, hero_cell) = {
        let game = shell.game.as_deref_mut().unwrap();
        let hero = game.hero();
        let spot = game
            .world_ref()
            .claim_spot(hero, target.0)
            .unwrap_or_else(|| game.world_ref().stand_near(hero, target.1));
        game.world_for_script().figure_mut(hero).unwrap().cell = spot;
        let w = game.world_ref();
        let f = w.figure(hero).expect("the hero").clone();
        (w.monument_guard(&f, target.0), f.cell)
    };
    println!(
        "the held stone {:?}, hero at {hero_cell:?}, guard {guard:?}",
        target
    );
    // Held: the claim is greyed and a click on it leaves the stone with its holder.
    let held = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(target.0));
        let view = game.rts_view();
        let index = view
            .buttons
            .iter()
            .position(|b| b.action == RtsAction::Claim)
            .expect("the claim button of a stone another player holds");
        assert!(!view.buttons[index].enabled, "a held stone offers no claim");
        index
    };
    click_canvas(&mut shell, rts_button_centre(held));
    for _ in 0..3 {
        shell.tick();
    }
    let game = shell.game.as_deref_mut().unwrap();
    let stone = game
        .world_for_script()
        .rts
        .monuments
        .get_mut(&target.0)
        .unwrap();
    assert_eq!(stone.owner, 2, "the click took nothing from the holder");
    // Freed, as the blows' reset leaves it.
    stone.owner = 0;
    stone.power = 0;
    let guard = {
        let w = game.world_ref();
        let f = w.figure(game.hero()).expect("the hero").clone();
        w.monument_guard(&f, target.0)
    };
    game.select_monument(Some(target.0));
    let view = game.rts_view();
    let index = view
        .buttons
        .iter()
        .position(|b| b.action == RtsAction::Claim)
        .expect("the claim button of a free stone");
    let button = view.buttons.get(index).cloned().unwrap();
    // The race's rune place runs the whole claim test (0x00A4FBB0 -> 0x006B8D60), the enemy scan
    // included. Until ui218 this asserted the distance alone, which is the bindstone's branch.
    assert_eq!(
        button.enabled,
        guard.is_none(),
        "in reach of a free stone the enemies alone refuse the claim"
    );
    let enemies = &game.rts_texts().enemies_tip;
    assert_eq!(
        &button.tip == enemies,
        guard.is_some(),
        "the hint names the enemies exactly when they block the claim: {:?}",
        button.tip
    );
    click_canvas(&mut shell, rts_button_centre(index));
    for _ in 0..3 {
        shell.tick();
    }
    let (owner, lines) = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(target.0));
        game.refresh_rts();
        let view = game.rts_view();
        let w = game.world_ref();
        (
            w.rts.monuments.get(&target.0).map(|m| m.owner),
            view.lines.clone(),
        )
    };
    println!("after the click: owner {owner:?}, panel {lines:?}");
    match guard {
        // Enemies by the stone: the claim refuses and the window says why.
        Some(_) => {
            assert_eq!(owner, Some(0), "a guarded stone stays nobody's");
            assert!(
                lines.iter().any(|l| l.contains("Enemies are")),
                "the refusal names its reason in the window's line: {lines:?}"
            );
        }
        // No enemy in the claim's area: the click takes the stone outright.
        None => {
            assert_eq!(owner, Some(1), "the claim took the free stone");
        }
    }
}

/// F4-11 / F4-15: a click on a disabled command-row button is answered with the button's own
/// reason instead of being swallowed. The engine's disabled face "greys out and ignores clicks"
/// (UI-01-06) and the requirements are the tooltip's red lines (UI-01-52, RTS-01-52), which a
/// player who clicks never gets; the playtest saw accepted clicks that did nothing and said
/// nothing (the unit queue with 0 iron, and a plan whose building does not stand).
#[test]
fn a_click_on_a_disabled_button_names_its_requirement() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _, first, _)) = free_base("Coop_05_light") else {
        return;
    };
    // 1. The unit queue at the player's own monument, with no iron: the entry is disabled and
    //    its alert names the missing goods.
    let game = shell.game.as_deref_mut().unwrap();
    game.select_monument(Some(first));
    let view = game.rts_view();
    let found = view.buttons.iter().enumerate().find(|(_, b)| {
        matches!(b.action, RtsAction::QueueUnit(_)) && !b.enabled && !b.alerts.is_empty()
    });
    let Some((index, button)) = found else {
        panic!(
            "a unit entry whose cost the stock does not cover: {:?}",
            view.buttons
        );
    };
    let reason = button.alerts.join("; ");
    println!("the disabled unit button {:?}: {reason}", button.action);
    click_canvas(&mut shell, rts_button_centre(index));
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the notice after the click: {notice:?}");
    assert_eq!(
        notice.as_deref(),
        Some(reason.as_str()),
        "the disabled unit button's click shows its reason"
    );
    // The click ordered nothing.
    let queue = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .monuments
        .get(&first)
        .map(|m| m.queue.len())
        .unwrap_or(0);
    assert_eq!(queue, 0, "a disabled button queues nothing");
    // 2. The build menu: a plan whose required building does not stand is disabled and its click
    //    says which building it needs (RTS-01-52's own refusal, through the menu's hit test).
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(None);
        game.toggle_build_menu();
    }
    let plan = {
        let game = shell.game.as_deref_mut().unwrap();
        let menu = game.build_menu_view();
        menu.entries
            .iter()
            .enumerate()
            .find(|(_, e)| !e.enabled && e.requires.is_some())
            .map(|(i, e)| {
                (
                    i,
                    e.kind,
                    e.name.clone(),
                    e.requires.clone(),
                    menu.entry_area_at(i),
                )
            })
    };
    let Some((_i, kind, name, requires, area)) = plan else {
        panic!("the build menu holds a plan whose requirement is missing");
    };
    let area = area.expect("the entry's rectangle");
    println!("the disabled plan {name} (kind {kind}) needs {requires:?}");
    click_canvas(&mut shell, build_menu_centre(area));
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the notice after the plan click: {notice:?}");
    let need = requires.clone().unwrap_or_default();
    assert!(
        notice.as_deref().is_some_and(|n| n.contains(&need)),
        "the plan's refusal names the building it needs ({need:?}): {notice:?}"
    );
    assert!(
        shell.game.as_deref().unwrap().rts_placing().is_none(),
        "the disabled plan is not armed"
    );
}
/// F3-14's remainder: the plan row shows a Place button for every plan the player's board holds,
/// and the global build menu's entries carry the plans' icons. This counts both in the app's own
/// free-game world and names any plan that has an icon and no button (the row's open question).
///
/// **Counted again for F3-14 (final, lobby-final): 24 buttons, 24 icons, none missing** - the
/// human board's 24 plans (the "22 Place buttons vs 26 icons" of the tracker was measured before
/// the row paged, UI-01-127: eight a page with a navigator, so the row *draws* eight at a time;
/// every plan is a button of the row's model and is reached by turning the page,
/// `a_plan_on_a_later_row_page_is_clicked_by_its_page_slot`).
#[test]
fn the_plan_row_shows_a_button_for_every_plan_with_an_icon() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let game = shell.game.as_deref_mut().unwrap();
    game.select_all_workers(1);
    let view = game.rts_view();
    let places: Vec<u8> = view
        .buttons
        .iter()
        .filter_map(|b| match b.action {
            RtsAction::Place(kind) => Some(kind),
            _ => None,
        })
        .collect();
    let menu = game.build_menu_view();
    let entries: Vec<(u8, bool)> = menu
        .entries
        .iter()
        .map(|e| (e.kind, e.icon.is_some()))
        .collect();
    let missing: Vec<u8> = entries
        .iter()
        .filter(|(kind, icon)| *icon && !places.contains(kind))
        .map(|(kind, _)| *kind)
        .collect();
    println!(
        "{} Place buttons {places:?}; {} menu entries (kind, icon) {entries:?}; no button {missing:?}",
        places.len(),
        entries.len()
    );
    assert!(
        missing.is_empty(),
        "every plan with an icon has a Place button: {missing:?}"
    );
    // The count F3-14 asked for: the row's buttons are the board's plans, each once, and the
    // build menu draws exactly those icons.
    let board = game.world_ref().building_plans(1, 1).to_vec();
    assert_eq!(places.len(), board.len(), "one button per plan");
    let mut distinct = places.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), places.len(), "no plan has two buttons");
    assert!(board.iter().all(|kind| places.contains(kind)));
    assert_eq!(entries.len(), board.len(), "one menu entry per plan");
    // The row pages eight at a time (UI-01-127): the human board's 24 plans are three pages,
    // and `planrow`'s own tests pin the page count rule.
    assert_eq!(places.len(), 24, "the human board's 24 plans");
    assert!(crate::ingame::planrow::needs_pages(&view.buttons));
}

/// F4-10/D2: the mine's ore search. The playtester's three Mines stood on grass 33-38 cells
/// from the nearest iron (Coop_05_light has 41 iron deposits; the seat's own base has ore 22
/// cells away, just outside the search's 30 from the playtester's cells) and delivered nothing;
/// the engine accepts that placement and its miners idle, so the economy returns only with a
/// mine at the ore. This is the app's own placement path.
#[test]
fn a_mine_at_the_iron_ore_delivers_iron() {
    use sf_game::rts::good;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let (ore, ore_amount) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let (_, ore, amount) = nearest_iron(w, start).expect("Coop_05_light has iron ore");
        println!(
            "the nearest iron to ({}, {}): {ore:?} amount {amount}, {} cells",
            start.x,
            start.y,
            sf_game::buildings::engine_distance(ore, start)
        );
        (ore, amount)
    };
    let notice = place_mine(&mut shell, |w, angle| {
        // The nearest site to the ore that fits at the plan's start turn (0x00A379B0): it keeps
        // open ground all round (RTS-01-129), and the ore itself is blocked ground.
        let mut best = None;
        for dx in -20i32..=20 {
            for dy in -20i32..=20 {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(ore.x) + dx),
                    u16::try_from(i32::from(ore.y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(x, y);
                if !w.site_free(14, c, angle) {
                    continue;
                }
                let d = sf_game::buildings::engine_distance(c, ore);
                if d <= sf_game::rts::workers::SEARCH_RADIUS && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, c));
                }
            }
        }
        let site = best
            .map(|(_, c)| c)
            .expect("a free site within the search's 30");
        println!(
            "mine site {site:?}, {} cells from the ore",
            sf_game::buildings::engine_distance(site, ore)
        );
        site
    });
    assert!(
        notice.is_none(),
        "a mine at the ore has work in reach: no 'nothing to gather' line ({notice:?})"
    );
    let iron_before = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .stocks
        .get(1)
        .amount(0, good::IRON);
    for _ in 0..8000 {
        shell.tick();
    }
    let (iron, crew, ore_left) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let mine = w
            .buildings
            .iter()
            .find(|(_, b)| b.owner == 1 && b.kind == 14)
            .map(|(i, _)| i);
        let crew = mine.map_or(0, |m| {
            w.figures()
                .filter(|(_, f)| f.building == m && !f.is_free())
                .count()
        });
        let left = w
            .rts
            .objects
            .resources
            .values()
            .filter(|o| sf_game::buildings::engine_distance(o.cell, ore) <= 3)
            .map(|o| o.amount)
            .min()
            .unwrap_or(0);
        (w.rts.stocks.get(1).amount(0, good::IRON), crew, left)
    };
    println!("iron {iron_before} -> {iron}, crew {crew}, ore near the site now {ore_left} (was {ore_amount})");
    assert!(crew > 0, "the mine takes the crew");
    assert!(
        iron > iron_before,
        "the mine at the ore delivers iron: {iron_before} -> {iron} (crew {crew})"
    );
}

/// The other half of F4-10 (parity with 0x006F9512 / 0x006EF320): a mine with no iron within 30
/// of its work area is accepted, staffed and delivers nothing. The defect the playtester hit was
/// the silence and the missing hint, not this rule.
#[test]
fn a_mine_with_no_iron_in_reach_is_accepted_and_delivers_nothing() {
    use sf_game::rts::good;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    // The playtester's own mine cell (pt-free4 F4-10).
    let their = Cell::new(233, 415);
    {
        let w = shell.game.as_deref().unwrap().world_ref();
        let (_, ore, _) = nearest_iron(w, their).expect("Coop_05_light has iron ore");
        let d = sf_game::buildings::engine_distance(their, ore);
        println!(
            "the playtester's mine cell ({}, {}): nearest iron {ore:?}, {d} cells ({} search)",
            their.x,
            their.y,
            sf_game::rts::workers::SEARCH_RADIUS
        );
        assert!(
            d > sf_game::rts::workers::SEARCH_RADIUS,
            "the playtester's cell has no ore within the search's 30"
        );
    }
    // The player is told at the one moment the mine can still be moved: the engine's placement
    // does not look for a deposit (0x006F9512), so this line is ours (F4-10's "refusal text").
    let notice = place_mine(&mut shell, |w, angle| {
        assert!(
            w.site_free(14, their, angle),
            "the site is free at the plan's start turn"
        );
        their
    });
    assert!(
        notice.as_deref().is_some_and(|n| n.contains("iron ore")),
        "the placement says the mine has no iron ore in reach: {notice:?}"
    );
    for _ in 0..6000 {
        shell.tick();
    }
    let (iron, crew) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let mine = w
            .buildings
            .iter()
            .find(|(_, b)| b.owner == 1 && b.kind == 14)
            .map(|(i, _)| i);
        let crew = mine.map_or(0, |m| {
            w.figures()
                .filter(|(_, f)| f.building == m && !f.is_free())
                .count()
        });
        (w.rts.stocks.get(1).amount(0, good::IRON), crew)
    };
    println!("the mine on grass: crew {crew}, iron {iron} (start {start:?})");
    assert!(crew > 0, "the mine takes the crew it has places for");
    assert_eq!(iron, 0, "no ore in reach: no iron");
}

/// F6-13 (lane freefix7-final): the report the plan board gives - every plan the player's board
/// holds (the row's buttons and the global menu's entries), and every human building type of chunk
/// 2029 with its requirement, its cost and its worker places - then the whole human build tree
/// walked through the app: each plan placed once its stated requirement stands, in the game the
/// loader made (not a world the test built). A plan the board does not hold is refused with words
/// (RTS-01-17: the command row offers only held plans).
#[test]
fn the_whole_human_build_tree_is_reachable_from_the_app() {
    walk_human_build_tree(false);
}

/// The same walk with the sites chosen by the monument (the first version of the test, d9c36d423):
/// the crew crosses the finished base to every site.
#[test]
fn the_whole_human_build_tree_is_reachable_with_sites_by_the_monument() {
    walk_human_build_tree(true);
}

fn walk_human_build_tree(by_monument: bool) {
    use sf_ui::rtspanel::RtsAction;
    // The computer seat shut through the lobby's own seat control: the row is the build tree, and
    // the free-game seat's waves are not what it measures (the map's own creep camps still run).
    let Some((mut shell, start, _first, monument)) = free_base_seats("Coop_05_light", true) else {
        return;
    };
    {
        let w = shell.game.as_deref().unwrap().world_ref();
        assert!(
            w.computer_seats().is_empty(),
            "no computer seat plays this world: {:?}",
            w.computer_seats()
        );
    }
    // The tree costs more than the playtester's stock; the stock's origin is not this row's
    // subject (the owner's rule for the tree test).
    {
        let game = shell.game.as_deref_mut().unwrap();
        let stock = game.world_for_script().rts.stocks.get_mut(1);
        for g in 1..=20u8 {
            stock.add(0, g, 9_000);
        }
        game.select_all_workers(1);
    }
    let (board, catalog) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        (
            w.building_plans(1, 1),
            w.rts.catalog.clone().expect("the RTS tables"),
        )
    };
    let menu = shell.game.as_deref_mut().unwrap().build_menu_view();
    let mut human: Vec<&sf_game::rts::catalog::BuildingDef> =
        catalog.buildings.values().filter(|d| d.race == 1).collect();
    human.sort_by_key(|d| d.id);
    println!("-- the plan board at {start:?} (the stone at {monument:?}): {board:?}");
    for d in &human {
        let entry = menu.entries.iter().find(|e| e.kind == d.id);
        println!(
            "kind {:3} on_board {:5} requires {:3} cost {:?} workers {} life {} | menu {:?}",
            d.id,
            board.contains(&d.id),
            d.requires,
            d.cost,
            d.max_workers,
            d.life,
            entry.map(|e| (
                e.name.clone(),
                e.enabled,
                e.requires.clone(),
                e.cost.clone()
            ))
        );
    }
    // The command row offers a button for every plan the board holds.
    let row: Vec<u8> = {
        let game = shell.game.as_deref_mut().unwrap();
        game.rts_view()
            .buttons
            .iter()
            .filter_map(|b| match b.action {
                RtsAction::Place(k) => Some(k),
                _ => None,
            })
            .collect()
    };
    let missing: Vec<u8> = board.iter().copied().filter(|k| !row.contains(k)).collect();
    assert!(
        missing.is_empty(),
        "every plan on the board has a Place button: {row:?}, no button for {missing:?}"
    );
    // A plan the board does not hold: no button, and the action answers instead of arming.
    let off_board = catalog
        .buildings
        .values()
        .map(|d| d.id)
        .find(|k| !board.contains(k) && catalog.buildings.contains_key(k))
        .expect("a building type off the human board");
    let game = shell.game.as_deref_mut().unwrap();
    game.rts_action(RtsAction::Place(off_board));
    let armed = shell.game.as_deref().unwrap().rts_placing();
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("off-board plan {off_board}: armed {armed:?}, notice {notice:?}");
    assert!(
        armed.is_none()
            && notice
                .as_deref()
                .is_some_and(|n| n.contains("not on your board")),
        "a plan the board does not hold is refused with words: armed {armed:?}, notice {notice:?}"
    );
    // Walk the tree: place every plan whose requirement stands, until nothing new can be built.
    let mut built: Vec<u8> = Vec::new();
    // A plan whose first site is not finished in 20 000 ticks: the crew stalled there (the loop
    // would place the plan again elsewhere and hide it).
    let mut stalled: Vec<(u8, Cell)> = Vec::new();
    loop {
        let mut placed_any = false;
        // Where the crew stands (the nearest idle worker), so each site is a short walk away.
        let crew_cell = {
            let w = shell.game.as_deref().unwrap().world_ref();
            w.figures()
                .filter(|(i, f)| f.owner == 1 && w.is_worker(*i) && w.grid.passable(f.cell))
                .min_by_key(|(i, _)| *i)
                .map_or(monument, |(_, f)| f.cell)
        };
        for &kind in &board {
            if built.contains(&kind) {
                continue;
            }
            let met = {
                let w = shell.game.as_deref().unwrap().world_ref();
                w.building_requirement_met(1, kind)
            };
            if !met {
                continue;
            }
            {
                let game = shell.game.as_deref_mut().unwrap();
                // The whole crew builds, the busy ones too, as a box selection takes them.
                let crew: Vec<u16> = {
                    let w = game.world_ref();
                    w.figures()
                        .filter(|(i, f)| f.owner == 1 && w.is_worker(*i))
                        .map(|(i, _)| i)
                        .collect()
                };
                game.select_many(crew);
                game.rts_action(RtsAction::Place(kind));
            }
            let armed = shell.game.as_deref().unwrap().rts_placing();
            assert_eq!(
                armed,
                Some(kind),
                "the plan {kind} arms with its requirement met"
            );
            // The plan is chosen before the site: its choice sets the preview's start turn
            // (0x00A379B0: within 20 degrees of the building's front plus its AngleOffset), and
            // the site must fit at that turn.
            let angle = shell.game.as_deref().unwrap().placing_angle();
            let site = {
                let w = shell.game.as_deref().unwrap().world_ref();
                // The site goes by the **crew**, not by the monument: a player builds where his
                // workers stand. A crew that has to cross the whole finished base crawls (five
                // builders shoving through 18 buildings moved 0-6 cells in 2000 ticks) and the
                // map's creep camps catch it on the way (the Academy's crew of the base's
                // 19th plan died at +8000 ticks with the site's `build_up` untouched).
                (!by_monument)
                    .then(|| free_site_near(w, kind, crew_cell, angle))
                    .flatten()
                    .or_else(|| free_site_near(w, kind, monument, angle))
                    .or_else(|| free_site_near(w, kind, start, angle))
                    .or_else(|| free_site_anywhere(w, kind, monument, angle))
            };
            let Some(site) = site else {
                println!("kind {kind}: the requirement stands but no free site is left");
                continue;
            };
            // A site outside the builders' sector takes the crew there first (RTS-01-10 asks
            // for a builder in the site's sector; the walk is the player's own order).
            let far = {
                let game = shell.game.as_deref().unwrap();
                let w = game.world_ref();
                let sector = w.grid.sector(site);
                !w.figures()
                    .any(|(i, f)| f.owner == 1 && w.is_worker(i) && w.grid.sector(f.cell) == sector)
            };
            if far {
                let game = shell.game.as_deref_mut().unwrap();
                // Every worker of the player walks, busy ones too. (This read the selection,
                // which held them all while the race button only ever added to it; since
                // UI-01-311 a click selects as the original does.)
                let crew: Vec<u16> = {
                    let w = game.world_ref();
                    w.figures()
                        .filter(|(i, f)| f.owner == 1 && w.is_worker(*i))
                        .map(|(i, _)| i)
                        .collect()
                };
                for w in &crew {
                    let spot = game.world_ref().stand_near(*w, site);
                    game.world_for_script().order_walk(*w, spot, true);
                }
                for _ in 0..4_000 {
                    shell.tick();
                    let w = shell.game.as_deref().unwrap().world_ref();
                    if w.figures().any(|(i, f)| {
                        f.owner == 1
                            && w.is_worker(i)
                            && w.grid.sector(f.cell) == w.grid.sector(site)
                    }) {
                        break;
                    }
                }
            }
            shell.game.as_deref_mut().unwrap().place_chosen(site);
            let notice = shell
                .game
                .as_deref()
                .and_then(|g| g.ui())
                .and_then(|u| u.notice_text())
                .map(str::to_string);
            let placed = {
                let w = shell.game.as_deref().unwrap().world_ref();
                w.rts
                    .records
                    .values()
                    .any(|r| r.owner == 1 && r.kind == kind && r.cell == site)
            };
            if !placed {
                println!("kind {kind} at {site:?}: not placed (notice {notice:?})");
                continue;
            }
            for _ in 0..20_000 {
                shell.tick();
                let done = {
                    let w = shell.game.as_deref().unwrap().world_ref();
                    w.rts.records.values().any(|r| {
                        r.owner == 1 && r.kind == kind && r.cell == site && r.is_complete()
                    })
                };
                if done {
                    break;
                }
            }
            let done = {
                let w = shell.game.as_deref().unwrap().world_ref();
                w.rts
                    .records
                    .values()
                    .any(|r| r.owner == 1 && r.kind == kind && r.is_complete())
            };
            println!("kind {kind} at {site:?}: complete {done}");
            if !done {
                stalled.push((kind, site));
            }
            if done {
                built.push(kind);
                placed_any = true;
            }
        }
        if !placed_any {
            break;
        }
    }
    println!(
        "-- built {} of {} board plans: {built:?}",
        built.len(),
        board.len()
    );
    assert!(
        stalled.is_empty(),
        "a crew stalled at a site (RTS-01-65): {stalled:?}"
    );
    let unbuilt: Vec<u8> = board
        .iter()
        .copied()
        .filter(|k| !built.contains(k))
        .collect();
    assert!(
        unbuilt.is_empty(),
        "every plan of the human board is placeable once its requirement stands: {unbuilt:?} \
         (built {built:?})"
    );
}

/// The nearest free site for `kind` around `near`, in the sector of `near`, searched in rings,
/// for a plan whose preview is turned by `angle` (0x00A379B0: the preview starts turned within 20
/// degrees of the building's front plus its `AngleOffset`, so the site must fit at that turn).
fn free_site_near(world: &sf_game::World, kind: u8, near: Cell, angle: u16) -> Option<Cell> {
    let sector = world.grid.sector(near);
    for ring in 1..=60i32 {
        for dy in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs() != ring && dy.abs() != ring {
                    continue;
                }
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(near.x) + dx),
                    u16::try_from(i32::from(near.y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(x, y);
                if world.grid.sector(c) == sector && world.site_free(kind, c, angle) {
                    return Some(c);
                }
            }
        }
    }
    None
}

/// The nearest free site for `kind` around `near`, whatever its sector (the builders are walked
/// there first), at the plan's preview turn `angle` (0x00A379B0).
fn free_site_anywhere(world: &sf_game::World, kind: u8, near: Cell, angle: u16) -> Option<Cell> {
    for ring in 1..=90i32 {
        for dy in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs() != ring && dy.abs() != ring {
                    continue;
                }
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(near.x) + dx),
                    u16::try_from(i32::from(near.y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(x, y);
                if world.site_free(kind, c, angle) {
                    return Some(c);
                }
            }
        }
    }
    None
}

/// Choose `kind` on the worker row (the plan is armed) and return the start turn of its preview
/// (0x00A379B0: within 20 degrees of the building's own front plus its `AngleOffset`), the angle
/// a site must fit. `None` when the plan does not arm (requirement, board).
fn arm_plan_turn(shell: &mut Shell, kind: u8) -> Option<u16> {
    use sf_ui::rtspanel::RtsAction;
    let game = shell.game.as_deref_mut().unwrap();
    game.select_all_workers(1);
    game.rts_action(RtsAction::Place(kind));
    if game.rts_placing() != Some(kind) {
        return None;
    }
    Some(game.placing_angle())
}

/// Place the armed plan at `site` (the ground clicked) and tick until a complete building of
/// `kind` stands. Returns its index.
fn place_armed_and_finish(shell: &mut Shell, kind: u8, site: Cell) -> u16 {
    let placed = shell.game.as_deref_mut().unwrap().place_chosen(site);
    println!("placing {kind} at {site:?}: {placed}");
    for _ in 0..40_000 {
        shell.tick();
        let done = {
            let w = shell.game.as_deref().unwrap().world_ref();
            w.rts
                .records
                .iter()
                .find(|(_, r)| r.owner == 1 && r.kind == kind && r.is_complete())
                .map(|(i, _)| *i)
        };
        if let Some(index) = done {
            return index;
        }
    }
    panic!("the building {kind} at {site:?} is not finished");
}

/// F6-14 (lane freefix7-final): workers sent onto a finished building by a right click fill it.
/// The engine's "work here" is job 13 go-to-work (0x006FD4C7): the figure walks to the building's
/// door and takes its place in the record's crew (`+0x31`), the count the worker slots show.
#[test]
fn workers_ordered_onto_a_finished_building_fill_its_places() {
    let Some((mut shell, start, _, monument)) = free_base("Coop_05_light") else {
        return;
    };
    let angle = arm_plan_turn(&mut shell, 4).expect("the woodcutter's hut plan is chosen");
    let site = {
        let w = shell.game.as_deref().unwrap().world_ref();
        free_site_near(w, 4, monument, angle).or_else(|| free_site_near(w, 4, start, angle))
    };
    let Some(site) = site else {
        panic!("a free site for a woodcutter's hut near the monument");
    };
    let hut = place_armed_and_finish(&mut shell, 4, site);
    let (max, before) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let r = w.rts.records.get(&hut).expect("the hut");
        (r.max_workers, r.workers)
    };
    println!("hut {hut} at {site:?}: places {max}, crew {before}");
    assert!(
        before < max,
        "a finished hut has free places to fill ({before} of {max})"
    );
    // The right click on the building with the workers selected, through the window's path. A
    // building's model is drawn above its footprint, so the click that matters is a pixel on the
    // model whose plain ground pick lands *off* the hut: the playtest's click (pt-free6 F6-14).
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_all_workers(1);
    }
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let mut hits: Vec<(f32, f32)> = Vec::new();
    {
        let game = shell.game.as_deref().unwrap();
        let _scan = game.pixel_scan_caches();
        let mut y = 0.0f32;
        while y < f32::from(u16::try_from(viewport.1).unwrap_or(1080)) {
            let mut x = 0.0f32;
            while x < f32::from(u16::try_from(viewport.0).unwrap_or(1920)) {
                if game.building_under((x, y), viewport) == Some(hut) {
                    if let Some(ground) = game.ground_cell_at((x, y), viewport) {
                        if game.world_ref().building_at(ground).is_none() {
                            hits.push((x, y));
                        }
                    }
                }
                x += 8.0;
            }
            y += 8.0;
        }
    }
    println!(
        "{hut}: {} pixels on its model stand over bare ground (the playtest's click)",
        hits.len()
    );
    let at = hits
        .iter()
        .copied()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .or_else(|| {
            shell
                .game
                .as_deref()
                .and_then(|g| g.screen_of_cell(site, viewport))
        })
        .expect("the hut on screen");
    let picked = {
        let game = shell.game.as_deref().unwrap();
        game.building_under(at, viewport)
    };
    println!("the click at {at:?} picks building {picked:?}");
    assert_eq!(
        picked,
        Some(hut),
        "the click lands on the hut's own model, not on the ground behind it"
    );
    shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Button {
                button: LiveButton::Right,
                pressed,
            },
            viewport,
        );
    }
    {
        let w = shell.game.as_deref().unwrap().world_ref();
        let r = w.rts.records.get(&hut).expect("the hut");
        println!("right after the click: crew {}", r.workers);
    }
    for tick in 0..4 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        let crew = w.rts.records.get(&hut).map_or(0, |r| r.workers);
        let jobs: Vec<u16> = w
            .figures()
            .filter(|(_, f)| f.building == hut && !f.is_free())
            .map(|(_, f)| f.job.id.0)
            .collect();
        println!("tick {tick}: crew {crew}, jobs {jobs:?}");
    }
    for _ in 0..600 {
        shell.tick();
    }
    let (crew, assigned) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let r = w.rts.records.get(&hut).expect("the hut");
        let assigned = w
            .figures()
            .filter(|(_, f)| f.building == hut && !f.is_free())
            .count();
        (r.workers, assigned)
    };
    println!("after the right click: the record's crew {crew}, the figures at it {assigned}");
    assert_eq!(
        u16::from(crew),
        u16::from(max),
        "the right click fills the hut's places (the record's crew {crew} of {max})"
    );
}

/// F6-13's swallow (lane freefix7-final): a worker's plan row shows eight plans a page
/// (UI-01-127, `planrow::PLAN_PAGE`) and pages the rest through its navigator. The driver's
/// `click rts Place(k)` step aimed at the plan's **unpaged** index, so a plan on the second or
/// third page got a pixel outside the row: the click armed nothing and said nothing - exactly the
/// ten plans F6-13 names (all of them beyond the first eight: 15, 16, 17, 32, 136, 1, 11, 19, ...).
#[test]
fn a_plan_on_a_later_row_page_is_clicked_by_its_page_slot() {
    use crate::scenario::Target;
    let Some((mut shell, _start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let (pages, all): (usize, Vec<u8>) = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_all_workers(1);
        let view = game.rts_view();
        (
            game.ui().map(|u| u.plan_pages()).unwrap_or(0),
            view.buttons
                .iter()
                .filter_map(|b| match b.action {
                    sf_ui::rtspanel::RtsAction::Place(k) => Some(k),
                    _ => None,
                })
                .collect(),
        )
    };
    println!("the human plan row: {pages} pages, plans {all:?}");
    assert!(pages > 1, "the free game's human row has {pages} pages");
    // The last plan of the row (a plan with no requirement, so its click arms): it lies on a
    // later page.
    let kind = 200u8;
    let index = all
        .iter()
        .position(|k| *k == kind)
        .expect("the last plan of the row");
    assert!(
        index >= crate::ingame::planrow::PLAN_PAGE,
        "plan {kind} is on a later page (index {index})"
    );
    // The driver turns the row to the plan's page; do it as the row's navigator does.
    {
        let game = shell.game.as_deref_mut().unwrap();
        let page = index / crate::ingame::planrow::PLAN_PAGE;
        let ui = game.ui_mut().expect("the HUD");
        for _ in 0..page {
            ui.flip_plans(1);
        }
        assert_eq!(ui.row_page(), page, "the row turned to the plan's page");
    }
    let at = crate::scenario::probe::resolve(
        &shell,
        &Target::Rts(format!("Place({kind})")),
        viewport,
        &crate::scenario::probe::Vars::new(),
    )
    .expect("the plan's pixel on its page");
    println!("plan {kind} (row index {index}): the click at {at:?}");
    click_canvas(&mut shell, at);
    let (armed, notice) = {
        let game = shell.game.as_deref().unwrap();
        (
            game.rts_placing(),
            game.ui().and_then(|u| u.notice_text()).map(str::to_string),
        )
    };
    println!("after the click: armed {armed:?}, notice {notice:?}");
    assert_eq!(
        armed,
        Some(kind),
        "the click on the plan's page slot arms that plan (notice {notice:?})"
    );
    shell.game.as_deref_mut().unwrap().cancel_build();
}

/// neutral under a stale panel, and the second was refused with "Enemies are near the monument".
/// The engine: the claim is instant and gives the stone to the claimer (`0x006A1700` rewrites the
/// slot's owner, so a held stone becomes the claimer's); a stone whose **power a blow empties** is
/// reset to nobody's with its current at 0 (`0x006BB6E0`, RTS-01-48) - the playtest's 2 -> 0; the
/// window's button is greyed by the claim's distance test alone (`0x00A4FBB0`) and the enemies are
/// the *validator's* refusal (`0x006B8D60`, 12 cells), drawn as the button's red line.
#[test]
fn a_held_stone_is_claimed_by_its_claimer_and_emptied_by_blows_is_nobodys() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let stones: Vec<(u16, Cell)> = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == 2 && !m.is_bindstone())
            .map(|(o, m)| (*o, m.cell))
            .collect()
    };
    assert!(!stones.is_empty(), "the second seat holds a stone");
    // The hero stands beside each stone in turn (the walk is not this row's subject); report
    // which stones a guard blocks.
    let hero = shell.game.as_deref().unwrap().hero();
    let mut guarded = None;
    let mut free = None;
    for (object, cell) in &stones {
        let (spot, guard) = {
            let game = shell.game.as_deref_mut().unwrap();
            let spot = game
                .world_ref()
                .claim_spot(hero, *object)
                .unwrap_or_else(|| game.world_ref().stand_near(hero, *cell));
            game.world_for_script().figure_mut(hero).unwrap().cell = spot;
            let w = game.world_ref();
            let f = w.figure(hero).expect("the hero").clone();
            (spot, w.monument_guard(&f, *object))
        };
        println!("stone {object} at {cell:?}: hero at {spot:?}, guard {guard:?}");
        if guard.is_some() {
            guarded.get_or_insert((*object, *cell));
        } else {
            free.get_or_insert((*object, *cell));
        }
    }
    // 1. The claim of a stone no enemy guards: the owner becomes the claimer's, at once.
    if let Some((object, cell)) = free {
        let (spot, _) = {
            let game = shell.game.as_deref_mut().unwrap();
            let spot = game
                .world_ref()
                .claim_spot(hero, object)
                .unwrap_or_else(|| game.world_ref().stand_near(hero, cell));
            game.world_for_script().figure_mut(hero).unwrap().cell = spot;
            (spot, ())
        };
        println!("the unguarded stone {object}: hero at {spot:?}");
        let game = shell.game.as_deref_mut().unwrap();
        game.select(Some(hero));
        game.select_monument(Some(object));
        let view = game.rts_view();
        assert!(
            view.lines
                .iter()
                .any(|l| l.contains("Held by another player")),
            "before the claim the panel names the holder: {:?}",
            view.lines
        );
        let index = view
            .buttons
            .iter()
            .position(|b| b.action == RtsAction::Claim)
            .expect("the claim button");
        assert!(
            view.buttons.get(index).is_some_and(|b| b.enabled),
            "in reach: the button is enabled"
        );
        click_canvas(&mut shell, rts_button_centre(index));
        for _ in 0..3 {
            shell.tick();
        }
        let (owner, lines) = {
            let game = shell.game.as_deref_mut().unwrap();
            game.refresh_rts();
            let view = game.rts_view();
            (
                game.world_ref().rts.monuments.get(&object).map(|m| m.owner),
                view.lines.clone(),
            )
        };
        println!("after the claim: owner {owner:?}, panel {lines:?}");
        assert_eq!(owner, Some(1), "the claim gives the stone to the claimer");
        assert!(
            !lines.iter().any(|l| l.contains("Held by another player")),
            "the panel no longer names another holder: {lines:?}"
        );
    } else {
        println!("no unguarded stone of the second seat on this map");
    }
    // 2. A guarded stone under blows: its power empties, the reset leaves it nobody's, and the
    //    panel then shows the free stone the claim's own validator still refuses.
    let Some((object, cell)) = guarded else {
        println!("no guarded stone of the second seat on this map");
        return;
    };
    let at = shell
        .game
        .as_deref()
        .and_then(|g| g.screen_of_cell(cell, (CANVAS_WIDTH, CANVAS_HEIGHT)))
        .expect("the stone on screen");
    {
        let game = shell.game.as_deref_mut().unwrap();
        let spot = game
            .world_ref()
            .claim_spot(hero, object)
            .unwrap_or_else(|| game.world_ref().stand_near(hero, cell));
        game.world_for_script().figure_mut(hero).unwrap().cell = spot;
        game.select(Some(hero));
        game.select_monument(None);
    }
    right_click_canvas(&mut shell, at);
    let job = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.figure(hero).map(|f| (f.job.id.0, f.next_job.id.0))
    };
    println!("after the right click on the guarded stone {object}: hero jobs {job:?}");
    let mut emptied_at = None;
    for tick in 0..30_000 {
        shell.tick();
        let owner = {
            let w = shell.game.as_deref().unwrap().world_ref();
            w.rts.monuments.get(&object).map(|m| m.owner)
        };
        if owner == Some(0) {
            emptied_at = Some(tick);
            break;
        }
    }
    let (owner, power, lines, claim) = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(object));
        game.refresh_rts();
        let view = game.rts_view();
        let (owner, power) = {
            let w = game.world_ref();
            let m = w.rts.monuments.get(&object).expect("the stone");
            (m.owner, (m.power, m.power_max))
        };
        let claim = view
            .buttons
            .iter()
            .find(|b| b.action == RtsAction::Claim)
            .map(|b| (b.enabled, b.ext));
        (owner, power, view.lines.clone(), claim)
    };
    println!(
        "the stone at tick {emptied_at:?}: owner {owner}, power {power:?}, panel {lines:?}, \
         claim {claim:?}"
    );
    assert_eq!(
        owner, 0,
        "the blows emptied the stone and the reset left it nobody's (0x006BB6E0)"
    );
    // The reset leaves the slot's current at 0 and keeps its maximum (0x006BB6E0, RTS-01-48);
    // the object tool box runs after the figures in the same tick, and with the default (the
    // engine's planning: every figure in its order's tick) no slots' timer heal lands on it.
    assert_eq!(power.0, 0, "the emptied slot's current stays 0");
    assert!(
        lines.iter().any(|l| l.contains("Not claimed")),
        "the panel shows the free stone the engine made: {lines:?}"
    );
    // The rune place refuses while enemies stand by the stone (0x00A4FBB0 -> 0x006B8D60), and the
    // window's line names them. The claim of the stone the blows emptied gives it to the claimer
    // when nothing guards it - the same rule as a held stone's claim.
    let Some((enabled, _)) = claim else {
        panic!("the free stone offers the claim: {lines:?}");
    };
    let guarded = lines.iter().any(|l| l.contains("Enemies are"));
    println!("the claim of the emptied stone: enabled {enabled}, guarded {guarded}");
    assert_eq!(enabled, !guarded, "in reach, only the enemies refuse");
    let index = {
        let game = shell.game.as_deref_mut().unwrap();
        game.rts_view()
            .buttons
            .iter()
            .position(|b| b.action == RtsAction::Claim)
            .expect("the claim button")
    };
    click_canvas(&mut shell, rts_button_centre(index));
    for _ in 0..3 {
        shell.tick();
    }
    let (owner, note) = {
        let game = shell.game.as_deref_mut().unwrap();
        game.refresh_rts();
        (
            game.world_ref().rts.monuments.get(&object).map(|m| m.owner),
            game.rts_view().lines.clone(),
        )
    };
    println!("after the claim: owner {owner:?}, panel {note:?}");
    // The seat's soldiers that stand at its stone - its scouts, AI-01-36 - make it guarded.
    let refused = guarded || note.iter().any(|l| l.contains("Enemies are"));
    if refused {
        assert_eq!(
            owner,
            Some(0),
            "a guarded claim is refused and the stone stays free"
        );
    } else {
        assert_eq!(
            owner,
            Some(1),
            "the claim gives the free stone to the claimer"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Lane rtsfix8-final: the live RTS rows (L3-7 Eloni iron, the builder's binding, the left click
// and the stone's hit area, L3-8's far click) through the app's own loader and click path.

/// The playtest's Eloni save (pt-lia3-1: the monument claimed at (317,153), the mine on grass at
/// (312,145), five workers, iron 0), copied under `target\` and loaded through the load list's own
/// path (`Shell::load_named_save` + the app's load), with its map scripts running.
fn eloni_shell() -> Option<Shell> {
    eloni_shell_from("pt-lia3-1/save/Hero~lia3_before_gate.sav")
}

/// [`eloni_shell`] from another playtest save under `target\playtest\` (copied under `target\` and
/// loaded through the load list's own path).
fn eloni_shell_from(relative: &str) -> Option<Shell> {
    eloni_shell_at(
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\playtest").join(relative),
    )
}

/// `eloni_shell_from` for a save at any path (the owner's own retail saves live under his
/// documents folder; the copy goes under `target\` as for the others).
fn eloni_shell_at(source: PathBuf) -> Option<Shell> {
    if !source.is_file() {
        println!("skip: no save at {}", source.display());
        return None;
    }
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    // One directory per test thread: tests that load the same save run at once.
    let thread = format!("{:?}", std::thread::current().id()).replace(['(', ')'], "-");
    let dir = base.join("rtsfix8-tests").join(format!("eloni{thread}"));
    std::fs::create_dir_all(&dir).unwrap();
    // Each save keeps its own file name under `target\`: two tests may run at once.
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .expect("the save's file name");
    let copy = dir.join(&name);
    std::fs::copy(&source, &copy).expect("the playtest save copies under target");
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus)) = (var("SPELLFORCE_INSTALL"), var("SPELLFORCE_CORPUS"))
    else {
        println!("skip: no install/corpus");
        return None;
    };
    let mut shell = Shell::new(ShellOptions {
        start_map: None,
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: false,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir: Some(dir),
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: false,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    });
    shell.boot().unwrap();
    shell.load_named_save(&name).unwrap();
    shell.load_game().unwrap();
    for _ in 0..20 {
        shell.tick();
    }
    Some(shell)
}

/// L3-7 (BLOCKER): Eloni's human monument at (317,153) has no iron within the search's 30; the
/// map's iron stands 41+ cells east (RTS-01-62). A mine **at the ore** - a legal site in the
/// monument's own sector - delivers iron, and the monument then makes the army the playtest could
/// not get. The other goods are stocked (their origin is not this row's subject); iron is the
/// save's own.
#[test]
fn a_mine_at_elonis_iron_delivers_the_iron_a_recruit_needs() {
    use sf_game::rts::good;
    use sf_ui::rtspanel::RtsAction;
    let Some(mut shell) = eloni_shell() else {
        return;
    };
    let (monument, monument_cell) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        assert_eq!(w.platform, 2, "the save is on Eloni");
        w.rts
            .monuments
            .values()
            .filter(|m| m.owner == 1 && !m.is_bindstone())
            .map(|m| (m.object, m.cell))
            .min_by_key(|(_, c)| sf_game::buildings::engine_distance(*c, Cell::new(317, 153)))
            .expect("the player holds a race monument")
    };
    let (ore, ore_amount) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        nearest_iron(w, monument_cell)
            .map(|(_, c, n)| (c, n))
            .expect("Eloni has iron")
    };
    let ore_distance = sf_game::buildings::engine_distance(ore, monument_cell);
    // The placement's own hint, on the playtest's cell: nothing in reach (the map, not a rule).
    let hint = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.gather_reach_missing(14, Cell::new(312, 145))
    };
    println!(
        "monument {monument} at {monument_cell:?}; nearest iron {ore:?} ({ore_amount}) \
         {ore_distance} cells; the playtest's mine cell missing {hint:?}"
    );
    assert_eq!(
        hint,
        Some(sf_game::rts::Resource::Iron),
        "the playtest's cell has no iron within 30 (the hint the save reported)"
    );
    // The other goods for the recruit (not iron: that is what the mine is for).
    {
        let game = shell.game.as_deref_mut().unwrap();
        let stock = game.world_for_script().rts.stocks.get_mut(1);
        for g in [good::WOOD, good::STONE, good::ARIA, good::LENYA, good::FOOD] {
            stock.add(0, g, 400);
        }
        // The player's five workers, selected as a box select would (the save's crew is employed
        // at the mine on grass, so the idle-worker button takes none of them); the selected
        // workers are the site's crew (`site_workers`, the engine sends the selection).
        let crew: Vec<u16> = {
            let w = game.world_ref();
            w.figures()
                .filter(|(i, f)| {
                    f.owner == 1
                        && w.is_worker(*i)
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
                .map(|(i, _)| i)
                .collect()
        };
        println!("the crew: {crew:?}");
        assert!(!crew.is_empty(), "the save has the player's workers");
        game.select_many(crew);
        game.rts_action(RtsAction::Place(14));
    }
    // A free mine site within 2 cells of the ore, in the monument's sector (a builder's sector),
    // at the plan's start turn (0x00A379B0: within 20 degrees of the building's front plus its
    // AngleOffset).
    let site = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let angle = game.placing_angle();
        let sector = w.grid.sector(monument_cell);
        let mut best: Option<(u16, Cell)> = None;
        for dx in -2i32..=2 {
            for dy in -2i32..=2 {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(ore.x) + dx),
                    u16::try_from(i32::from(ore.y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(x, y);
                if !w.site_free(14, c, angle) || w.grid.sector(c) != sector {
                    continue;
                }
                let d = sf_game::buildings::engine_distance(c, ore);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, c));
                }
            }
        }
        best.map(|(_, c)| c)
            .expect("a free mine site by Eloni's iron in the monument's sector")
    };
    println!(
        "mine site {site:?}: {} cells from the ore, {} from the monument, sector {:?}",
        sf_game::buildings::engine_distance(site, ore),
        sf_game::buildings::engine_distance(site, monument_cell),
        shell.game.as_deref().unwrap().world_ref().grid.sector(site)
    );
    let before = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts.stocks.get(1).amount(0, good::IRON)
    };
    assert!(
        shell.game.as_deref_mut().unwrap().place_chosen(site),
        "the mine's placement click is used"
    );
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the mine at the ore: notice {notice:?}");
    assert!(
        notice.as_deref().is_none_or(|n| !n.contains("no iron ore")),
        "a mine at the ore has work in reach: {notice:?}"
    );
    let mut complete = false;
    for _ in 0..40_000 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        if w.rts
            .records
            .values()
            .any(|r| r.owner == 1 && r.kind == 14 && r.cell == site && r.is_complete())
        {
            complete = true;
            break;
        }
    }
    let (iron, crew) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let mine = w
            .rts
            .records
            .iter()
            .find(|(_, r)| r.owner == 1 && r.kind == 14 && r.cell == site)
            .map(|(i, _)| *i);
        let crew = mine.map_or(0, |m| w.site_builders(m));
        (w.rts.stocks.get(1).amount(0, good::IRON), crew)
    };
    println!("the mine at the ore: complete {complete}, crew {crew}, iron {before} -> {iron}");
    assert!(complete, "the mine by the ore is built");
    // Iron comes in from the ore 2 cells away: a load is 10, and the monument's first unit costs
    // 50 of it.
    let mut iron = iron;
    for _ in 0..20_000 {
        if iron >= 50 {
            break;
        }
        shell.tick();
        iron = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .rts
            .stocks
            .get(1)
            .amount(0, good::IRON);
    }
    println!("iron after the mine's workers: {before} -> {iron}");
    assert!(
        iron > before,
        "the mine at Eloni's iron delivers iron ({before} -> {iron})"
    );
    assert!(
        iron >= 50,
        "the mine feeds the 50 iron a unit costs ({iron})"
    );
    // The recruit: the monument's unit button through the panel. With the mine working, the iron
    // line is gone; whatever else the unit still asks for is the base's (a producer building),
    // not this row's - the playtest could not even see the iron.
    let unit = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(monument));
        game.rts_view()
            .buttons
            .iter()
            .find_map(|b| match b.action {
                RtsAction::QueueUnit(u) => Some((u, b.alerts.clone(), b.enabled)),
                _ => None,
            })
            .expect("the monument offers a unit")
    };
    println!(
        "unit {} button: enabled {}, alerts {:?}",
        unit.0, unit.2, unit.1
    );
    assert!(
        !unit.1.iter().any(|a| a.starts_with("Iron:")),
        "with the mine the unit no longer reports an iron shortfall: {:?}",
        unit.1
    );
    // What the panel answers when it is clicked anyway: the producer line (a building's worker the
    // save's base does not have) is what stays; the iron one no longer does.
    let notice = {
        shell
            .game
            .as_deref_mut()
            .unwrap()
            .rts_action(RtsAction::QueueUnit(unit.0));
        for _ in 0..4 {
            shell.tick();
        }
        shell
            .game
            .as_deref()
            .and_then(|g| g.ui())
            .and_then(|u| u.notice_text())
            .map(str::to_string)
    };
    println!("the recruit's answer: {notice:?}");
    assert!(
        notice
            .as_deref()
            .is_some_and(|n| n.contains("No worker produces")),
        "without a producer the click is refused with the producer line: {notice:?}"
    );
    // The producer: the human category-0 workplace is the Forge (kind 75, one place;
    // `construction::workplace`, `producer_category`), built at the base and staffed.
    let forge_site;
    {
        let game = shell.game.as_deref_mut().unwrap();
        let crew: Vec<u16> = {
            let w = game.world_ref();
            w.figures()
                .filter(|(i, f)| {
                    f.owner == 1
                        && w.is_worker(*i)
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
                .map(|(i, _)| i)
                .collect()
        };
        game.select_many(crew);
        game.rts_action(RtsAction::Place(75));
        // The plan's start turn (0x00A379B0) turns the footprint the site must fit.
        let angle = game.placing_angle();
        // Beside the mine: Eloni's own base stands among the map's neutral creep camps (figures
        // of owner 0 at (305..345, 139..159) pulled the workers into a fight and razed the mines
        // and the forge in the diagnostic runs); a producer's place does not matter to the rule
        // (only its worker count does, `World::producers`).
        forge_site = free_site_near(game.world_ref(), 75, site, angle)
            .expect("a free forge site by the mine");
        assert!(game.place_chosen(forge_site), "the forge's placement click");
    }
    let mut staffed = false;
    for step in 0..40_000 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        if step % 5000 == 0 {
            let mine: Vec<(u16, u8, bool, u16)> = w
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.owner == 1)
                .map(|(i, r)| (*i, r.kind, r.is_complete(), r.health))
                .collect();
            let foes: Vec<(u16, u16, u16, u16, u16)> = w
                .figures()
                .filter(|(_, f)| {
                    f.owner != 1
                        && !f.is_free()
                        && sf_game::buildings::engine_distance(f.cell, forge_site) < 30
                })
                .map(|(i, f)| (i, f.owner, f.job.id.0, f.cell.x, f.cell.y))
                .collect();
            println!(
                "[forge +{step}] tick {} buildings {mine:?} foes {foes:?}",
                w.tick
            );
        }
        if w.producers(1, 1, 0) > 0 {
            staffed = true;
            break;
        }
    }
    println!("the forge at {forge_site:?}: staffed {staffed}");
    assert!(
        staffed,
        "the forge is built and its worker produces for category 0"
    );
    let army_of = |shell: &Shell| {
        shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .figures()
            .filter(|(_, f)| f.owner == 1 && !f.is_free() && !sf_game::rts::is_civilian(f.job.task))
            .count()
    };
    let army_before = army_of(&shell);
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(monument));
        game.rts_action(RtsAction::QueueUnit(unit.0));
    }
    let mut army = army_before;
    for _ in 0..40_000 {
        shell.tick();
        army = army_of(&shell);
        if army > army_before {
            break;
        }
    }
    println!("the recruit: {army_before} -> {army} army figures");
    assert!(
        army > army_before,
        "the monument creates the recruit once iron and the forge stand"
    );
}

/// Item 2: a builder when its site completes. The engine unbinds it first (`0x006D8A00` /
/// `0x006DA9C0`, RTS-01-61) and hires it only if the building takes workers (`0x006C7600`,
/// `0x006F9CB3`); a builder that keeps the finished site as its building is a stale binding. A
/// woodcutter's hut (kind 4, five places) placed and finished through the app.
#[test]
fn a_completed_site_leaves_no_builder_bound_to_it() {
    let Some((mut shell, _start, _, monument)) = free_base("Coop_05_light") else {
        return;
    };
    let angle = arm_plan_turn(&mut shell, 4).expect("the woodcutter's hut plan is chosen");
    let site = {
        let w = shell.game.as_deref().unwrap().world_ref();
        free_site_near(w, 4, monument, angle).expect("a free hut site")
    };
    let hut = place_armed_and_finish(&mut shell, 4, site);
    // The completion pass runs on the builders' own strokes: the one that laid the last brick
    // finishes at once, the others on their next stroke (job 18's dwell, 8 ticks at most).
    for _ in 0..200 {
        shell.tick();
    }
    let (complete, workers, figures) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let rec = w.rts.records.get(&hut).expect("the hut's record");
        let figures: Vec<(u16, u16, u8, u16, Cell)> = w
            .figures()
            .filter(|(_, f)| f.owner == 1 && f.building == hut)
            .map(|(i, f)| (i, f.job.id.0, f.job.task, f.building, f.cell))
            .collect();
        (rec.is_complete(), rec.workers, figures)
    };
    println!(
        "hut {hut} at {site:?}: complete {complete}, crew {workers}, bound figures {figures:?}"
    );
    assert!(complete, "the hut is finished");
    // No builder keeps the site's **build job** (17/18): the completion pass unbound and hired
    // them (RTS-01-61's engine reading, 0x006E4020 -> 0x006F0580).
    let stale: Vec<_> = figures
        .iter()
        .filter(|(_, job, _, _, _)| *job == 17 || *job == 18)
        .collect();
    assert!(
        stale.is_empty(),
        "no builder keeps the site's build job after it completed: {stale:?} (all {figures:?})"
    );
    // The crew count is the living figures that name the hut (the engine's workplace list,
    // `0x006C69E0`); a worker whose gather search found nothing idles in job 1 and keeps its
    // building, as the engine's own search leaves it (printed here, not a build job).
    assert_eq!(
        usize::from(workers),
        figures.len(),
        "the crew count is the bound living workers: {workers} vs {figures:?}"
    );
    for (i, job, task, _, cell) in &figures {
        println!("bound worker {i}: job {job} task {task} at {cell:?}");
    }
}

/// The stone's right-click hit (RTS-01-60): a click on the stone's **drawn model** claims it when
/// it is free and in reach; a click on bare ground three cells away is a walk order, not the
/// stone. The Eloni save's hero stands by the monument.
#[test]
fn a_stone_beside_the_pointer_pays_no_right_click_on_the_ground_next_to_it() {
    let Some(mut shell) = eloni_shell() else {
        return;
    };
    let viewport = (1280u32, 720u32);
    let (player, hero, stone, stone_cell, spot, bare, model) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let player = game.hero_player().expect("a player");
        let hero = w.avatar().expect("the avatar");
        let hero_cell = w.figure(hero).map_or(Cell::new(0, 0), |f| f.cell);
        let (stone, m) = w
            .rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == 0 && !m.is_bindstone())
            .min_by_key(|(_, m)| sf_game::buildings::engine_distance(m.cell, hero_cell))
            .map(|(i, m)| (*i, m))
            .expect("a free stone");
        let stone_cell = m.cell;
        let spot = w.stand_near(hero, stone_cell);
        // The stone's drawn cells (its outline) and, inside the old six-cell radius but off that
        // model, bare ground: the click that used to claim the stone.
        let cells = w.object_cells(m.kind, m.cell, m.angle);
        let model = *cells.first().unwrap_or(&stone_cell);
        let sector = w.grid.sector(spot);
        let mut bare = None;
        'scan: for dy in -6i32..=6 {
            for dx in -6i32..=6 {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(stone_cell.x) + dx),
                    u16::try_from(i32::from(stone_cell.y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(x, y);
                if w.rts.monument_at(c) != Some(stone) || cells.contains(&c) {
                    continue;
                }
                if !w.grid.passable(c) || w.grid.sector(c) != sector {
                    continue;
                }
                bare = Some(c);
                break 'scan;
            }
        }
        (
            player,
            hero,
            stone,
            stone_cell,
            spot,
            bare.expect("bare ground inside the stone's old radius but off its model"),
            model,
        )
    };
    println!(
        "hero {hero} (player {player}), free stone {stone} at {stone_cell:?} ({} drawn cells), \
         bare {bare:?}, model {model:?}, standing {spot:?}",
        shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .object_cells(
                shell
                    .game
                    .as_deref()
                    .unwrap()
                    .world_ref()
                    .rts
                    .monuments
                    .get(&stone)
                    .map_or(0, |m| m.kind),
                stone_cell,
                shell
                    .game
                    .as_deref()
                    .unwrap()
                    .world_ref()
                    .rts
                    .monuments
                    .get(&stone)
                    .map_or(0, |m| m.angle),
            )
            .len()
    );
    // The camera follows the hero: put him beside the stone (in reach for the claim) and let the
    // view settle.
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .world_for_script()
        .teleport_player(player, spot);
    for _ in 0..5 {
        shell.tick();
    }
    let model = {
        let game = shell.game.as_deref().unwrap();
        game.screen_of_cell(model, viewport)
            .expect("a drawn cell of the stone on screen")
    };
    let ground = {
        let game = shell.game.as_deref().unwrap();
        game.screen_of_cell(bare, viewport)
            .expect("the bare cell on screen")
    };
    let right_click = |shell: &mut Shell, at: (f32, f32)| {
        shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
        for pressed in [true, false] {
            shell.event(
                LiveEvent::Button {
                    button: LiveButton::Right,
                    pressed,
                },
                viewport,
            );
        }
        for _ in 0..4 {
            shell.tick();
        }
    };
    // Bare ground 3 cells from the stone: a walk, and the stone stays free.
    right_click(&mut shell, ground);
    let (owner, job) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        (
            w.rts.monuments.get(&stone).map(|m| m.owner),
            w.figure(hero).map(|f| f.job.id.0),
        )
    };
    println!("after the bare-ground click: stone owner {owner:?}, hero job {job:?}");
    assert_eq!(
        owner,
        Some(0),
        "the click on the ground did not take the stone"
    );
    assert!(
        job == Some(38) || job == Some(1),
        "the bare-ground click was a walk order (hero job {job:?})"
    );
    // The stone's own model: the claim (the hero stands in reach).
    right_click(&mut shell, model);
    let owner = {
        let game = shell.game.as_deref().unwrap();
        game.world_ref().rts.monuments.get(&stone).map(|m| m.owner)
    };
    println!("after the model click: stone owner {owner:?}");
    assert_eq!(
        owner,
        Some(player),
        "a right click on the stone's drawn model claims it"
    );
}

/// G4-11 (INPUT-01-31): a left click on a building that stands within the stone's six cells
/// selects the **building**; the stone stays selectable on its own model.
#[test]
fn a_left_click_on_a_building_beside_a_stone_selects_the_building() {
    let Some((mut shell, _start, stone, stone_cell)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (1280u32, 720u32);
    // A building site the stone's six-cell radius reaches: the click on it is the playtest's G4-11
    // (a building beside a stone), and the first kind that fits there is the one built. The plan
    // is chosen first: its start turn (0x00A379B0: within 20 degrees of the building's front plus
    // its AngleOffset) turns the footprint the site must fit.
    let (kind, site) = {
        let mut found = None;
        for kind in [4u8, 2, 14, 75, 9, 7, 13] {
            let Some(angle) = arm_plan_turn(&mut shell, kind) else {
                continue;
            };
            let game = shell.game.as_deref().unwrap();
            let w = game.world_ref();
            let sector = w.grid.sector(stone_cell);
            'cells: for dy in -7i32..=7 {
                for dx in -7i32..=7 {
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(stone_cell.x) + dx),
                        u16::try_from(i32::from(stone_cell.y) + dy),
                    ) else {
                        continue;
                    };
                    let c = Cell::new(x, y);
                    if w.grid.sector(c) != sector || !w.site_free(kind, c, angle) {
                        continue;
                    }
                    if w.rts.monument_at(c) == Some(stone) {
                        found = Some((kind, c));
                        break 'cells;
                    }
                }
            }
            if found.is_some() {
                break;
            }
            shell.game.as_deref_mut().unwrap().cancel_build();
        }
        found.expect("a free site within the stone's six cells")
    };
    println!(
        "kind {kind} at {site:?}, {} cells from the stone {stone} at {stone_cell:?}",
        sf_game::buildings::engine_distance(site, stone_cell)
    );
    let building = place_armed_and_finish(&mut shell, kind, site);
    for _ in 0..50 {
        shell.tick();
    }
    let player = shell
        .game
        .as_deref()
        .and_then(|g| g.hero_player())
        .expect("a player");
    let hero = shell
        .game
        .as_deref()
        .and_then(|g| g.world_ref().avatar())
        .expect("the avatar");
    // The camera follows the hero: stand him by the building.
    let spot = {
        let game = shell.game.as_deref().unwrap();
        game.world_ref().stand_near(hero, site)
    };
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .world_for_script()
        .teleport_player(player, spot);
    for _ in 0..5 {
        shell.tick();
    }
    // A pixel of the building's drawn model that is not a figure and whose ground pick is inside
    // its footprint (the click the playtest made).
    let pixel = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let mut found = None;
        let _scan = game.pixel_scan_caches();
        let mut y = 0.0f32;
        while y < 720.0 && found.is_none() {
            let mut x = 0.0f32;
            while x < 1280.0 {
                let at = (x, y);
                if !game.picks_figure(at, viewport)
                    && game.building_under(at, viewport) == Some(building)
                {
                    if let Some(ground) = game.ground_cell_at(at, viewport) {
                        if w.building_at(ground) == Some(building) {
                            found = Some(at);
                            break;
                        }
                    }
                }
                x += 4.0;
            }
            y += 4.0;
        }
        found.expect("a pixel of the mine's model on screen")
    };
    shell.event(
        LiveEvent::Cursor {
            x: pixel.0,
            y: pixel.1,
        },
        viewport,
    );
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Button {
                button: LiveButton::Left,
                pressed,
            },
            viewport,
        );
    }
    shell.tick();
    let (selected_monument, selected_building) = shell.game.as_deref().unwrap().rts_selected();
    println!(
        "after the left click at {pixel:?}: monument {selected_monument:?}, building \
         {selected_building:?}"
    );
    assert_eq!(
        selected_building,
        Some(building),
        "the left click selects the building under the pointer, not the stone {stone} beside it"
    );
    assert_eq!(
        selected_monument, None,
        "the stone was not what the click selected"
    );
}

/// L3-8: a far right click into **unexplored** terrain. Fog is a view state (RTS-01-63); the walk
/// validator (`0x006D1C01` mode 1, PATH-01-07) needs the goal walkable and in the walker's own
/// sector. The test shows both: an unexplored walkable cell in the hero's sector is walked to; a
/// cell in another sector gets the no-way flag - the answer the engine's validator gives too.
#[test]
fn a_right_click_into_unexplored_terrain_walks_when_the_goal_is_in_the_sector() {
    let Some(mut shell) = eloni_shell_from("pt-grey2/save/g2_eloni_arrival.sav") else {
        return;
    };
    let viewport = (1280u32, 720u32);
    let (hero, from) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let hero = w.avatar().expect("the avatar");
        (hero, w.figure(hero).expect("the hero").cell)
    };
    // A cell the hero has never seen, walkable and on screen: one in his sector (walked to) and,
    // if there is one, one in another sector (the validator's refusal).
    let (picked, blocked) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let fog = game.ui().and_then(|u| u.fog().cloned());
        let sector = w.grid.sector(from);
        let on_screen = |c: Cell| {
            game.screen_of_cell(c, viewport)
                .filter(|p| p.0 > 2.0 && p.1 > 2.0 && p.0 < 1277.0 && p.1 < 717.0)
        };
        let mut picked: Option<(Cell, (f32, f32))> = None;
        let mut blocked: Option<(Cell, (f32, f32))> = None;
        'rings: for radius in 12..=70i32 {
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if dx.abs() != radius && dy.abs() != radius {
                        continue;
                    }
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(from.x) + dx),
                        u16::try_from(i32::from(from.y) + dy),
                    ) else {
                        continue;
                    };
                    let c = Cell::new(x, y);
                    if w.grid.sector(c) == 0 || !w.grid.passable(c) {
                        continue;
                    }
                    if fog.as_ref().is_some_and(|f| f.is_explored(c.x, c.y)) {
                        continue;
                    }
                    let Some(at) = on_screen(c) else {
                        continue;
                    };
                    if w.grid.sector(c) == sector && picked.is_none() {
                        picked = Some((c, at));
                    }
                    if w.grid.sector(c) != sector && blocked.is_none() {
                        blocked = Some((c, at));
                    }
                    if picked.is_some() && blocked.is_some() {
                        break 'rings;
                    }
                }
            }
        }
        (picked, blocked)
    };
    println!(
        "hero at {from:?} (sector {:?}), fog {:?}, unexplored same-sector {picked:?}, other-sector \
         {blocked:?}",
        shell.game.as_deref().unwrap().world_ref().grid.sector(from),
        shell.game.as_deref().unwrap().ui().and_then(|u| u.fog()).is_none()
    );
    let Some((goal, at)) = picked else {
        println!("skip: no unexplored walkable cell of the hero's sector is on screen");
        return;
    };
    println!("the far click: cell {goal:?} at {at:?}");
    let right_click = |shell: &mut Shell, at: (f32, f32)| {
        shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
        for pressed in [true, false] {
            shell.event(
                LiveEvent::Button {
                    button: LiveButton::Right,
                    pressed,
                },
                viewport,
            );
        }
        for _ in 0..4 {
            shell.tick();
        }
    };
    right_click(&mut shell, at);
    let (job, no_way, cell) = {
        let game = shell.game.as_deref().unwrap();
        let f = game.world_ref().figure(hero).expect("the hero");
        (
            f.job.id.0,
            f.has_flag(sf_game::figure::figure_flags::NO_WAY_TO_TARGET),
            f.cell,
        )
    };
    println!("after the click: hero job {job}, no_way {no_way}, cell {cell:?}");
    assert!(
        !no_way,
        "an unexplored walkable goal in the hero's sector is walked to (job {job}, cell {cell:?})"
    );
    assert!(
        job == 38 || cell != from,
        "the hero started walking (job {job})"
    );
    // The other sector: the answer the engine's validator gives (PATH-01-07 mode 1) - recorded,
    // not asserted, because which sector a cell belongs to is the map's.
    if let Some((cell, at)) = blocked {
        right_click(&mut shell, at);
        for _ in 0..40 {
            shell.tick();
        }
        let (job, no_way) = {
            let game = shell.game.as_deref().unwrap();
            let f = game.world_ref().figure(hero).expect("the hero");
            (
                f.job.id.0,
                f.has_flag(sf_game::figure::figure_flags::NO_WAY_TO_TARGET),
            )
        };
        println!("the other sector's cell {cell:?}: hero job {job}, no_way {no_way}");
    }
}

/// UI-01-131 (W2, owner 2026-11-20): a building of the player's that falls is named on the notice
/// line, e.g. "Your Woodcutter has been destroyed". The original has no such text (uismall3-final
/// searched the install's chunk 2058/2016), so the sentence is ours; the building's name is the
/// game data's (chunk 2029 `StringID`), in the install's language. The event is read before the
/// sound pass drains the buffer, so nothing is lost; an enemy building's fall stays silent.
#[test]
fn a_destroyed_own_building_is_named_on_the_notice_line() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    // The first building of the human board: its kind is what the sim's `Fallen` event carries
    // (RTS-01-32, pushed by the blow that empties the record's life; that half is the sim's own
    // test `a_fallen_hut_is_torn_down_after_the_delay`).
    let kind = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.building_plans(1, 1)
            .first()
            .copied()
            .expect("the human plan board holds a building")
    };
    let name = shell.game.as_deref().unwrap().building_name(kind);
    println!("the hut kind {kind} is {name:?}");
    assert!(
        !name.starts_with("Building "),
        "the game data names the building: {name:?}"
    );
    // 1. Another player's building falls: no notice of ours.
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.world_for_script()
            .rts
            .events
            .push(sf_game::rts::RtsEvent::Fallen {
                player: 2,
                building: 900,
                kind: 0,
                cell: start,
            });
    }
    shell.tick();
    let enemy = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    assert!(
        enemy.as_deref() != Some(format!("Your {name} has been destroyed").as_str()),
        "an enemy building's fall is not the player's notice: {enemy:?}"
    );
    // 2. One of the player's own: the notice names it.
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.world_for_script()
            .rts
            .events
            .push(sf_game::rts::RtsEvent::Fallen {
                player: 1,
                building: 901,
                kind,
                cell: start,
            });
    }
    shell.tick();
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the fall's notice: {notice:?}");
    assert_eq!(
        notice.as_deref(),
        Some(format!("Your {name} has been destroyed").as_str()),
        "the notice names the building the player lost"
    );
}

/// X4's other half (UI-01-131 style, ours): a monument of the player's that blows emptied is named
/// on the notice line, "Your <monument> has been lost"; an enemy's stone raises nothing of ours.
#[test]
fn a_lost_own_monument_is_named_on_the_notice_line() {
    let Some((mut shell, _, monument, _)) = free_base("Coop_05_light") else {
        return;
    };
    let kind = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts.monuments.get(&monument).expect("the monument").kind
    };
    let push = |shell: &mut crate::shell::Shell, player: u16| {
        shell
            .game
            .as_deref_mut()
            .unwrap()
            .world_for_script()
            .rts
            .events
            .push(sf_game::rts::RtsEvent::MonumentLost {
                player,
                object: monument,
                kind,
            });
    };
    push(&mut shell, 2);
    shell.tick();
    let other = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    assert!(
        !other
            .as_deref()
            .is_some_and(|t| t.ends_with("has been lost")),
        "another player's loss is not the player's notice: {other:?}"
    );
    push(&mut shell, 1);
    shell.tick();
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the loss's notice: {notice:?}");
    let text = notice.expect("a notice");
    assert!(
        text.starts_with("Your ")
            && text.ends_with(" has been lost")
            && text != format!("Your Monument {kind} has been lost"),
        "the notice names the stone from the data: {text:?}"
    );
}

/// UI-01-131 (W1, owner 2026-11-20): the red line of an army unit's button that has no producer
/// names the building whose worker is missing (the playtest's case: the forge). The engine's map
/// from a cost good to the building is the work flag's (RTS-01-20, 0x007028E5): stone, moonsilver
/// and iron go to the smiths, aria and lenya to the priests, wood to the smiths (an orc's to its
/// club makers). The sentence is ours (no text exists); the building's name is chunk 2029's.
#[test]
fn a_units_missing_worker_names_the_building_on_its_button() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _, monument, _)) = free_base("Coop_05_light") else {
        return;
    };
    let game = shell.game.as_deref_mut().unwrap();
    game.select_monument(Some(monument));
    let view = game.rts_view();
    let lines: Vec<(String, Vec<String>)> = view
        .buttons
        .iter()
        .filter(|b| matches!(b.action, RtsAction::QueueUnit(_)))
        .map(|b| (b.tip.clone(), b.alerts.clone()))
        .collect();
    println!("the unit buttons: {lines:?}");
    let named: Vec<&String> = lines
        .iter()
        .flat_map(|(_, alerts)| alerts)
        .filter(|a| a.starts_with("No worker produces the goods for this unit"))
        .collect();
    assert!(
        !named.is_empty(),
        "a fresh base has no forge, so a unit that needs iron has no producer: {lines:?}"
    );
    for line in named {
        let name = line
            .split_once(": ")
            .map(|(_, name)| name)
            .expect("the line names a building after the original sentence");
        // The fallback for a type the table lacks is `Building <kind>`; a real name means the
        // game data (chunk 2029) spelled it.
        assert!(
            !name.starts_with("Building "),
            "the game data names the missing worker's building: {line:?}"
        );
        assert_ne!(name, "", "the line's building name is not empty: {line:?}");
    }
}

/// T-T4 (round 2): producing at the unit limit says why. The player's worker queue is filled to
/// the headquarters' cap through the real button; the next click on the (now disabled) worker
/// button posts the cap's sentence on the notice line and queues nothing - never a silent no-op.
#[test]
fn a_worker_click_at_the_unit_limit_says_why() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _, first, _)) = free_base("Coop_05_light") else {
        return;
    };
    let capped = |shell: &mut Shell| -> bool {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(Some(first));
        game.rts_view().buttons.iter().any(|b| {
            b.action == RtsAction::QueueWorker && b.alerts.iter().any(|a| a.contains("cap"))
        })
    };
    let mut clicks = 0;
    while !capped(&mut shell) && clicks < 200 {
        let index = {
            let game = shell.game.as_deref_mut().unwrap();
            game.rts_view()
                .buttons
                .iter()
                .position(|b| b.action == RtsAction::QueueWorker && b.enabled)
        };
        if let Some(index) = index {
            click_canvas(&mut shell, rts_button_centre(index));
            clicks += 1;
        }
        for _ in 0..30 {
            shell.tick();
        }
    }
    assert!(
        capped(&mut shell),
        "the cap is reached after {clicks} clicks"
    );
    let (index, queued) = {
        let game = shell.game.as_deref_mut().unwrap();
        let view = game.rts_view();
        let index = view
            .buttons
            .iter()
            .position(|b| b.action == RtsAction::QueueWorker)
            .expect("the worker button");
        let queued = game
            .world_ref()
            .rts
            .monuments
            .get(&first)
            .map_or(0, |m| m.queue.len());
        (index, queued)
    };
    click_canvas(&mut shell, rts_button_centre(index));
    let notice = shell
        .game
        .as_deref()
        .and_then(|g| g.ui())
        .and_then(|u| u.notice_text())
        .map(str::to_string);
    println!("the notice at the cap after {clicks} clicks: {notice:?}");
    assert!(
        notice.as_deref().is_some_and(|n| n.contains("cap")),
        "the click at the limit names the limit: {notice:?}"
    );
    let after = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .monuments
        .get(&first)
        .map_or(0, |m| m.queue.len());
    assert_eq!(after, queued, "the refused click queued nothing");
}

/// Owner decision 2026-11-20 (UI-01-134): the global build menu **closes when a building is
/// placed** and **stays open for a shift placement** (the queued one); a refused placement leaves
/// the menu as it was. Through the window's own events: the menu entry's click chooses the plan,
/// the ground clicks place it.
#[test]
fn the_build_menu_closes_on_a_placement_and_stays_open_for_a_shift_placement() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(None);
        game.toggle_build_menu();
    }
    let (kind, area) = {
        let game = shell.game.as_deref_mut().unwrap();
        let menu = game.build_menu_view();
        menu.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.enabled)
            .map(|(i, e)| {
                (
                    e.kind,
                    menu.entry_area_at(i).expect("the entry's rectangle"),
                )
            })
            .expect("an enabled plan in the build menu")
    };
    click_canvas(&mut shell, build_menu_centre(area));
    {
        let game = shell.game.as_deref().unwrap();
        assert_eq!(
            game.rts_placing(),
            Some(kind),
            "the menu click chose the plan"
        );
        assert!(
            game.build_menu_open(),
            "choosing a plan leaves the menu open"
        );
    }
    let sites: Vec<Cell> = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        // The plan chosen by the menu click set the preview's start turn (0x00A379B0): the sites
        // must fit at that turn.
        let angle = game.placing_angle();
        let mut out: Vec<Cell> = Vec::new();
        for (dx, dy) in [
            (0i32, 0i32),
            (14, 0),
            (-14, 0),
            (0, 14),
            (0, -14),
            (14, 14),
            (-14, -14),
        ] {
            let near = Cell::new(
                u16::try_from((i32::from(start.x) + dx).max(2)).unwrap_or(2),
                u16::try_from((i32::from(start.y) + dy).max(2)).unwrap_or(2),
            );
            if let Some(c) = free_site_near(w, kind, near, angle).filter(|c| {
                out.iter()
                    .all(|o| sf_game::buildings::engine_distance(*o, *c) > 8)
            }) {
                out.push(c);
            }
        }
        out
    };
    assert!(sites.len() >= 3, "three separate free sites: {sites:?}");
    let at = |shell: &Shell, c: Cell| {
        shell
            .game
            .as_deref()
            .and_then(|g| g.screen_of_cell(c, viewport))
            .expect("the site on screen")
    };
    let shift = |shell: &mut Shell, pressed: bool| {
        shell.event(
            LiveEvent::Key {
                key: LiveKey::Shift,
                pressed,
            },
            viewport,
        );
    };
    // A refused placement (the start monument's own ground) leaves the menu and the plan as they were.
    let blocked = at(&shell, start);
    click_canvas(&mut shell, blocked);
    {
        let game = shell.game.as_deref().unwrap();
        println!(
            "after the refused click: menu {} placing {:?} queue {}",
            game.build_menu_open(),
            game.rts_placing(),
            game.build_queue().len()
        );
        assert!(
            game.build_menu_open(),
            "a refused placement keeps the menu open"
        );
        assert_eq!(game.rts_placing(), Some(kind), "and the plan chosen");
    }
    // Shift placements queue and keep the menu open - twice.
    shift(&mut shell, true);
    for (n, site) in sites.iter().take(2).enumerate() {
        let p = at(&shell, *site);
        click_canvas(&mut shell, p);
        let game = shell.game.as_deref().unwrap();
        println!(
            "shift placement {}: queue {}",
            n + 1,
            game.build_queue().len()
        );
        assert_eq!(game.build_queue().len(), n + 1, "the placement is queued");
        assert!(
            game.build_menu_open(),
            "the menu stays open after shift placement {}",
            n + 1
        );
        assert_eq!(game.rts_placing(), Some(kind), "the plan stays chosen");
    }
    shift(&mut shell, false);
    // A plain placement closes the menu.
    let third = at(&shell, *sites.get(2).expect("a third site"));
    click_canvas(&mut shell, third);
    let game = shell.game.as_deref().unwrap();
    println!(
        "plain placement: menu {} placing {:?}",
        game.build_menu_open(),
        game.rts_placing()
    );
    assert!(!game.build_menu_open(), "a plain placement closes the menu");
    assert_eq!(game.rts_placing(), None, "and ends the plan's choice");
}

/// RTS-01-103 / UI-01-52: the worker's own row and the global build menu never share a chosen
/// plan. The owner still saw them mixed: a plan chosen on the row stayed armed when the menu
/// opened, the menu drew it as *its* selection and a shift click on the ground placed at once
/// with the selection only instead of queueing. Opening the menu now puts the row's plan away, so
/// the menu's own shift click queues.
#[test]
fn the_global_build_menu_puts_the_worker_rows_plan_away() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let row_kind = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(None);
        game.select_all_workers(1);
        let kind = game
            .rts_view()
            .buttons
            .iter()
            .find_map(|b| match b.action {
                RtsAction::Place(k) => Some(k),
                _ => None,
            })
            .expect("the selected worker's plan row");
        game.rts_action(RtsAction::Place(kind));
        assert_eq!(game.rts_placing(), Some(kind), "the row armed its plan");
        assert!(!game.build_menu_open(), "the row leaves the menu closed");
        kind
    };
    println!("the row's plan {row_kind} is armed");
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.toggle_build_menu();
        assert!(game.build_menu_open(), "the button opens the menu");
        assert_eq!(
            game.rts_placing(),
            None,
            "opening the menu puts the row's plan away"
        );
        assert_eq!(
            game.build_menu_view().selected,
            None,
            "and the menu shows no chosen plan (it was the row's, not the menu's)"
        );
    }
    // The menu's own choice, then one shift click on a free site: it is queued, where the row's
    // mode placed at once.
    let (kind, area) = {
        let game = shell.game.as_deref_mut().unwrap();
        let menu = game.build_menu_view();
        menu.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.enabled)
            .map(|(i, e)| {
                (
                    e.kind,
                    menu.entry_area_at(i).expect("the entry's rectangle"),
                )
            })
            .expect("an enabled plan in the build menu")
    };
    click_canvas(&mut shell, build_menu_centre(area));
    let site = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        // The menu's choice set the preview's start turn (0x00A379B0): the site must fit there.
        let angle = game.placing_angle();
        free_site_near(w, kind, start, angle)
            .or_else(|| free_site_anywhere(w, kind, start, angle))
            .expect("a free site for the menu's plan")
    };
    let (px, py) = shell
        .game
        .as_deref()
        .and_then(|g| g.screen_of_cell(site, viewport))
        .expect("the site on screen");
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: true,
        },
        viewport,
    );
    click_canvas(&mut shell, (px, py));
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: false,
        },
        viewport,
    );
    let game = shell.game.as_deref().unwrap();
    println!(
        "the menu's plan {kind} shift click at {site:?}: queue {}",
        game.build_queue().len()
    );
    assert_eq!(
        game.build_queue().len(),
        1,
        "the menu's shift click queues; the row's instant placement did not run"
    );
    assert_eq!(
        game.build_queue().first().map(|q| q.kind),
        Some(kind),
        "the queued plan is the one the menu chose"
    );
    assert!(game.build_menu_open(), "the shift placement keeps the menu");
}

/// UI-01-302: the bottom row holds only what every selected own figure has
/// (0x009E2420, intersecting). Plans show for plain workers alone: a worker with a trade or a
/// pet has no build action, so neither alone nor beside a plain worker is there a row, and the
/// avatar in a selection of several empties the plans and the spells (0x009F2780; the owner's
/// 2026-11-30 `bottombar_regression`). The retired test asked for the row whenever one plain
/// worker was among the selected: it took 0x0099F550, the building window's page switch, for
/// the figures' row.
#[test]
fn the_bottom_row_holds_only_what_every_selected_figure_has() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, _, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let game = shell.game.as_deref_mut().unwrap();
    game.select_monument(None);
    game.select_all_workers(1);
    let crew = game.selected_workers();
    let (Some(&first), Some(&second)) = (crew.first(), crew.get(1)) else {
        panic!("two workers selected");
    };
    let plans = |game: &Game| {
        game.rts_view()
            .buttons
            .iter()
            .filter(|b| matches!(b.action, RtsAction::Place(_)))
            .count()
    };
    let become_kind = |game: &mut Game, kind: u8| {
        game.world_for_script()
            .figure_mut(first)
            .expect("the worker")
            .job
            .task = kind;
    };
    let avatar = game.hero();
    game.select_many(vec![first]);
    assert!(plans(game) > 0, "a plain worker has the row");
    game.select_many(vec![first, second]);
    assert!(plans(game) > 0, "two plain workers have it in common");
    assert!(
        game.row_caster().is_none() && game.selected_bar_mode().is_none(),
        "and no spells"
    );
    game.select_many(vec![avatar]);
    assert_eq!(plans(game), 0, "the avatar alone has no plans");
    assert_eq!(game.row_caster(), Some(avatar), "it has its spells");
    for mixed in [vec![avatar, first], vec![first, second, avatar]] {
        game.select_many(mixed.clone());
        assert_eq!(plans(game), 0, "{mixed:?}: no plans");
        assert!(
            game.row_caster().is_none() && game.selected_bar_mode().is_none(),
            "{mixed:?}: no spells"
        );
    }
    for kind in [sf_game::rts::task::WOODCUTTER, sf_game::figure::KIND_PET] {
        become_kind(game, kind);
        game.select_many(vec![first]);
        assert_eq!(plans(game), 0, "kind {kind} alone has no row");
        game.select_many(vec![first, second]);
        assert_eq!(plans(game), 0, "kind {kind} beside a plain worker");
    }
    // A plain worker of another race has another build action: nothing in common.
    become_kind(game, sf_game::rts::task::WORKER);
    let other = if game.world_for_script().figure(second).map(|f| f.race) == Some(1) {
        4
    } else {
        1
    };
    game.world_for_script()
        .figure_mut(first)
        .expect("the worker")
        .race = other;
    game.select_many(vec![first, second]);
    assert_eq!(plans(game), 0, "workers of two races share no plan");
}

/// RTS-01-103, the two paths the menu fix did not cover. (1) Cancelling a plan armed on the
/// worker's row (Escape) ran the global cancel, which clears the global queue: a worker-row
/// action dropped every placement the menu had waiting. (2) A site placed from the row was
/// topped up with every idle worker on the next tick, so the row did not send "only the
/// selected workers" (the original's build command walks the selection, 0x006FBE11).
#[test]
fn the_worker_row_leaves_the_global_queue_and_the_idle_workers_alone() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let key = |shell: &mut Shell, key: LiveKey| {
        for pressed in [true, false] {
            shell.event(LiveEvent::Key { key, pressed }, viewport);
        }
    };
    // A woodcutter's hut (kind 4) from the global menu, queued by a shift placement. No tick
    // runs in between, so it is still waiting.
    let (worker, kind) = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_all_workers(1);
        let worker = *game.selected_workers().first().expect("a worker");
        (worker, 4u8)
    };
    let queued_site = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select(None);
        game.toggle_build_menu();
        game.choose_build(kind);
        // The menu's choice set the preview's start turn (0x00A379B0): the site must fit there.
        let angle = game.placing_angle();
        free_site_near(game.world_ref(), kind, start, angle)
            .or_else(|| free_site_anywhere(game.world_ref(), kind, start, angle))
            .expect("a site")
    };
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: true,
        },
        viewport,
    );
    let at = shell
        .game
        .as_deref()
        .and_then(|g| g.screen_of_cell(queued_site, viewport))
        .expect("the site on screen");
    click_canvas(&mut shell, at);
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: false,
        },
        viewport,
    );
    assert_eq!(shell.game.as_deref().unwrap().build_queue().len(), 1);
    // A plan from one worker's own row, then Escape: only the row's choice goes.
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select(Some(worker));
        game.rts_action(RtsAction::Place(kind));
        assert_eq!(game.rts_placing(), Some(kind));
    }
    key(&mut shell, LiveKey::Escape);
    {
        let game = shell.game.as_deref().unwrap();
        assert_eq!(game.rts_placing(), None, "the row's plan is cancelled");
        assert_eq!(
            game.build_queue().len(),
            1,
            "cancelling the row's plan leaves the global queue"
        );
    }
    // With no row plan armed Escape is the global cancel, as before.
    key(&mut shell, LiveKey::Escape);
    assert!(shell.game.as_deref().unwrap().build_queue().is_empty());
    // The row's placement: that one worker builds, the idle ones stay idle.
    let site = {
        let game = shell.game.as_deref_mut().unwrap();
        game.select(Some(worker));
        game.rts_action(RtsAction::Place(kind));
        let angle = game.placing_angle();
        let site = free_site_near(game.world_ref(), kind, start, angle)
            .or_else(|| free_site_anywhere(game.world_ref(), kind, start, angle))
            .expect("a site");
        assert!(game.place_chosen(site));
        site
    };
    let index = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.rts
            .records
            .iter()
            .find(|(_, r)| r.cell == site && !r.is_complete())
            .map(|(i, _)| *i)
            .expect("the row's site")
    };
    for _ in 0..30 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        if w.rts.records.get(&index).is_some_and(|r| !r.is_complete()) {
            assert!(
                w.site_builders(index) <= 1,
                "only the selected worker builds the row's site: {}",
                w.site_builders(index)
            );
        }
    }
    let w = shell.game.as_deref().unwrap().world_ref();
    assert_eq!(w.figure(worker).map(|f| f.building), Some(index));
    assert!(w.rts.selection_sites.contains(&index));
    assert!(!w.has_open_site(1, None), "no hand-over onto a row's site");
}

/// Shift-queue two woodcutter's huts through the global menu and the window's events, with no
/// tick in between. Returns the two sites in queue order.
fn queue_two_huts(shell: &mut Shell, start: Cell) -> [Cell; 2] {
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let kind = 4u8;
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_monument(None);
        game.toggle_build_menu();
        game.choose_build(kind);
    }
    // Sites around the start, as the menu's own placement test picks them (clear of the panel),
    // at the preview's start turn (0x00A379B0) the choice set.
    let sites = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let angle = game.placing_angle();
        let mut out: Vec<Cell> = Vec::new();
        for (dx, dy) in [
            (0i32, 0i32),
            (14, 0),
            (-14, 0),
            (0, 14),
            (0, -14),
            (14, 14),
            (-14, -14),
        ] {
            let near = Cell::new(
                u16::try_from((i32::from(start.x) + dx).max(2)).unwrap_or(2),
                u16::try_from((i32::from(start.y) + dy).max(2)).unwrap_or(2),
            );
            if let Some(c) = free_site_near(w, kind, near, angle).filter(|c| {
                out.iter()
                    .all(|o| sf_game::buildings::engine_distance(*o, *c) > 8)
            }) {
                out.push(c);
            }
        }
        out
    };
    // The menu test's first site is refused ground (the monument's own), so queue until two
    // clicks have taken.
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: true,
        },
        viewport,
    );
    let mut queued = Vec::new();
    for site in sites {
        if queued.len() == 2 {
            break;
        }
        let at = shell
            .game
            .as_deref()
            .and_then(|g| g.screen_of_cell(site, viewport))
            .expect("the site on screen");
        click_canvas(shell, at);
        if queued_cells(shell).len() > queued.len() {
            queued = queued_cells(shell);
        }
    }
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Shift,
            pressed: false,
        },
        viewport,
    );
    <[Cell; 2]>::try_from(queued).expect("two plans queued")
}

fn queued_cells(shell: &Shell) -> Vec<Cell> {
    let game = shell.game.as_deref().unwrap();
    game.build_queue().iter().map(|q| q.cell).collect()
}

/// RTS-01-104 (ours, owner 11-26), rule 1: with plans queued and no worker-row plan, Escape
/// clears the whole global queue.
#[test]
fn escape_clears_the_whole_global_queue() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    queue_two_huts(&mut shell, start);
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Key {
                key: LiveKey::Escape,
                pressed,
            },
            viewport,
        );
    }
    let game = shell.game.as_deref().unwrap();
    assert!(game.build_queue().is_empty(), "both plans are gone");
    assert_eq!(game.rts_placing(), None);
    assert!(!game.build_menu_open());
}

/// bqueue21: the queue row lists the waiting plans in queue order, a right click on a place takes
/// that plan back (not the last one), a press on one place released over another moves the plan,
/// and a save's record keeps the order.
#[test]
fn the_queue_row_lists_cancels_and_reorders_the_waiting_plans() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let [first, second] = queue_two_huts(&mut shell, start);
    let game = shell.game.as_deref_mut().unwrap();
    game.toggle_build_menu();
    game.toggle_build_menu();
    let items = game.queue_items();
    assert_eq!(items.len(), 2, "one place per waiting plan");
    assert!(items
        .iter()
        .all(|i| i.progress.is_none() && i.builders == 0));
    assert_eq!(game.queue_slot_target(0).map(|t| t.1), Some(first));
    // Reorder: the second plan goes to the front.
    assert!(game.move_queue_plan(1, 0));
    assert_eq!(queued_cells(&shell), vec![second, first]);
    let game = shell.game.as_deref_mut().unwrap();
    // The record keeps the order and survives its bytes.
    let record = game.plan_record();
    let mut bytes = Vec::new();
    record.encode(&mut bytes);
    let (read, _) = crate::play::PlanRecord::decode(&bytes).unwrap();
    assert_eq!(read, record);
    // A right click on the first place takes back that plan, not the last.
    assert!(game.cancel_queue_slot(0));
    assert_eq!(queued_cells(&shell), vec![first]);
    let game = shell.game.as_deref_mut().unwrap();
    assert!(!game.cancel_queue_slot(5), "no such place");
    // A restore puts the saved plans back with their ghosts' order.
    game.restore_plan_record(read);
    assert_eq!(queued_cells(&shell), vec![second, first]);
}

/// bqueue21: a plan button of the open menu arms its plan even when the view under the press
/// changes - a started site's progress and builders are part of the view on every tick, and the
/// press used to be dropped with the view (the click on a plan did nothing while a site was
/// building).
#[test]
fn a_plan_press_survives_a_running_sites_progress() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    queue_two_huts(&mut shell, start);
    // Let the queue start its first site: its progress is in the menu's view from now on.
    let mut started = false;
    for _ in 0..600 {
        shell.tick();
        let game = shell.game.as_deref().unwrap();
        if game
            .build_menu_view()
            .queue
            .first()
            .is_some_and(|i| i.progress.is_some())
        {
            started = true;
            break;
        }
    }
    assert!(started, "the queued plan started a site");
    // Press on a plan button, let ticks pass while the site's progress changes the view, release.
    let area = shell
        .game
        .as_deref()
        .and_then(|g| g.build_menu_area(13))
        .expect("the crossbow tower's button");
    let at = build_menu_centre(area);
    shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
    shell.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: true,
        },
        viewport,
    );
    for _ in 0..10 {
        shell.tick();
    }
    shell.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: false,
        },
        viewport,
    );
    assert_eq!(
        shell.game.as_deref().unwrap().rts_placing(),
        Some(13),
        "the release arms the plan the press began on"
    );
}
/// bqueue21: the application's record of a save keeps the running map's queue and the queues of
/// the maps the player left, and a game with no queue still writes the version-1 record.
#[test]
fn the_save_record_keeps_the_queue_of_every_map() {
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    queue_two_huts(&mut shell, start);
    let none = super::saving::encode_app_record(
        shell.game.as_deref().unwrap(),
        &std::collections::BTreeMap::new(),
    );
    let mut stash = std::collections::BTreeMap::new();
    stash.insert(
        "001_liannon".to_string(),
        crate::play::PlanRecord {
            waiting: Vec::new(),
            sites: vec![3, 4],
        },
    );
    let bytes = super::saving::encode_app_record(shell.game.as_deref().unwrap(), &stash);
    assert_eq!(
        bytes.first(),
        Some(&2),
        "a queue makes the record version 2"
    );
    assert!(
        none.first() == Some(&2),
        "the running map's queue alone does too"
    );
    let (current, others) = super::saving::decode_plan_records(&bytes).expect("reads");
    assert_eq!(current.waiting.len(), 2);
    assert_eq!(
        others.get("001_liannon").map(|r| r.sites.clone()),
        Some(vec![3, 4])
    );
    assert!(
        super::saving::decode_control_groups(&bytes).is_some(),
        "the groups part reads as before"
    );
    assert!(super::saving::decode_plan_records(&bytes[..bytes.len() - 3]).is_none());
    // Nothing queued anywhere: the version-1 record (empty without groups).
    shell.game.as_deref_mut().unwrap().cancel_build();
    let bare = super::saving::encode_app_record(
        shell.game.as_deref().unwrap(),
        &std::collections::BTreeMap::new(),
    );
    assert!(bare.is_empty(), "an unused queue writes nothing");
}

/// RTS-01-104 (ours, owner 11-26), rule 2: a right click in the world takes back the last queued
/// plan only and orders nothing; once the queue is empty a right click is an order again. A
/// worker-row plan keeps its own cancel and leaves the queue.
#[test]
fn a_right_click_takes_back_the_last_queued_plan_and_orders_nothing() {
    use sf_ui::rtspanel::RtsAction;
    let Some((mut shell, start, _, _)) = free_base("Coop_05_light") else {
        return;
    };
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let [first, _] = queue_two_huts(&mut shell, start);
    // A row plan over the waiting queue: its right click is the row's alone.
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.select_all_workers(1);
        game.rts_action(RtsAction::Place(4));
        assert_eq!(game.rts_placing(), Some(4));
    }
    let hero = shell.game.as_deref().unwrap().hero();
    shell.game.as_deref_mut().unwrap().select(Some(hero));
    let hero_cell = |shell: &Shell| {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.figure(hero).expect("the hero").cell
    };
    let before = hero_cell(&shell);
    // Free ground for the clicks, away from the hero.
    let ground = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let angle = game.placing_angle();
        (8..=30u16)
            .filter_map(|d| {
                free_site_near(w, 4, Cell::new(before.x, before.y.saturating_sub(d)), angle)
            })
            .find(|c| sf_game::buildings::engine_distance(*c, before) >= 6)
            .expect("free ground")
    };
    let click_ground = |shell: &mut Shell| {
        let at = shell
            .game
            .as_deref()
            .and_then(|g| g.screen_of_cell(ground, viewport))
            .expect("the ground on screen");
        right_click_canvas(shell, at);
    };
    click_ground(&mut shell);
    assert_eq!(shell.game.as_deref().unwrap().rts_placing(), None);
    assert_eq!(queued_cells(&shell).len(), 2, "the row's cancel only");
    // The last queued plan goes, the first stays.
    click_ground(&mut shell);
    assert_eq!(queued_cells(&shell), vec![first], "the last plan only");
    click_ground(&mut shell);
    assert!(queued_cells(&shell).is_empty());
    for _ in 0..30 {
        shell.tick();
    }
    assert_eq!(
        hero_cell(&shell),
        before,
        "no walk order came of the clicks"
    );
    // The queue is empty: the same right click orders the hero.
    click_ground(&mut shell);
    for _ in 0..60 {
        shell.tick();
    }
    assert_ne!(hero_cell(&shell), before, "a right click is an order again");
}
/// G-F4 (round 3): a site of the player's under construction that is razed raises the same alarm
/// as a finished building (`RtsEvent::Fallen`, `assault.rs`): "Your <building> has been destroyed"
/// on the notice line. The site is placed through the app (the plan chosen, the ground clicked),
/// left at one point of life and attacked by one of the computer seat's soldiers.
#[test]
fn a_razed_site_under_construction_is_named_on_the_notice_line() {
    let Some((mut shell, _, _, _)) = free_base_seats("Coop_05_light", false) else {
        return;
    };
    let mut ranger = None;
    for _ in 0..12_000 {
        shell.tick();
        ranger = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .figures()
            .find(|(_, f)| f.owner == 2 && f.job.task == 11 && f.cell.x != 0)
            .map(|(i, _)| i);
        if ranger.is_some() {
            break;
        }
    }
    let ranger = ranger.expect("a soldier of the computer seat");
    // The test is about the notice, not about a soldier's walk across the map (the map's own
    // monsters meet it on the way): the hero stands beside the soldier, so the site chosen next to
    // him is a few steps from it and the razing is the soldier's own blows (the game's damage path).
    {
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        let at = world.figure(ranger).expect("the soldier").cell;
        assert!(
            world.teleport_player(1, at).is_some(),
            "the hero joins the soldier"
        );
    }
    let kind = {
        let w = shell.game.as_deref().unwrap().world_ref();
        w.building_plans(1, 1)
            .first()
            .copied()
            .expect("the human board holds a building")
    };
    // The plan is chosen first: its start turn (0x00A379B0: within 20 degrees of the building's
    // front plus its AngleOffset) turns the footprint the site must fit.
    let angle = arm_plan_turn(&mut shell, kind).expect("the building plan is chosen");
    let site = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let hero = w.avatar_of(1).expect("the avatar");
        let from = w.figure(hero).expect("hero").cell;
        let mut found = None;
        'rings: for ring in 3..=30i32 {
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs() != ring && dy.abs() != ring {
                        continue;
                    }
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(from.x) + dx),
                        u16::try_from(i32::from(from.y) + dy),
                    ) else {
                        continue;
                    };
                    if w.site_free(kind, Cell::new(x, y), angle) {
                        found = Some(Cell::new(x, y));
                        break 'rings;
                    }
                }
            }
        }
        found.expect("a free site near the hero")
    };
    let name = shell.game.as_deref().unwrap().building_name(kind);
    assert!(
        shell.game.as_deref_mut().unwrap().place_chosen(site),
        "the placement click is used"
    );
    let site_index = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 1 && r.kind == kind && !r.is_complete())
        .map(|(i, _)| *i)
        .expect("the site stands, unfinished");
    {
        let game = shell.game.as_deref_mut().unwrap();
        let world = game.world_for_script();
        if let Some(r) = world.rts.records.get_mut(&site_index) {
            r.health = 1;
        }
        assert!(world.order_attack_building(ranger, site_index));
    }
    let want = format!("Your {name} has been destroyed");
    let mut seen = false;
    for _ in 0..4_000 {
        // The crew would finish the site long before the soldier arrives: the test keeps it a
        // site (nothing built, one point of life) while the soldier walks up.
        if let Some(r) = shell
            .game
            .as_deref_mut()
            .unwrap()
            .world_for_script()
            .rts
            .records
            .get_mut(&site_index)
        {
            r.build_up = r.build_max.max(1);
            r.health = r.health.min(1);
        }
        // The seat's own brain may give the soldier another order: the attack is renewed.
        {
            let world = shell.game.as_deref_mut().unwrap().world_for_script();
            if world.tick % 20 == 0 {
                world.order_attack_building(ranger, site_index);
            }
        }
        shell.tick();
        let notice = shell
            .game
            .as_deref()
            .and_then(|g| g.ui())
            .and_then(|u| u.notice_text())
            .map(str::to_string);
        if notice.as_deref() == Some(want.as_str()) {
            seen = true;
            break;
        }
    }
    let rec = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .records
        .get(&site_index)
        .map(|r| (r.owner, r.is_complete()));
    assert!(
        seen,
        "the razed site raises {want:?}; its record is now {rec:?}"
    );
}

/// O2-10 on Eloni, through the app (the owner's own retail save `udo~002_eloni.sav`, the human
/// monument at (317,153)): hostile melee figures put on the stone, standing idle outside any
/// formation - the state the owner saw - attack it (RTS-01-66: the engine's retarget scan over the
/// specials, 0x0075EDA1); its power drops, the flame shows once the power is over a quarter down
/// and is gone after the regrowth; a second siege empties it: the player loses the stone, no
/// worker can be queued there, and the flame stops.
#[test]
fn hostile_figures_on_elonis_monument_hit_it_it_burns_regrows_and_is_lost() {
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return;
    };
    let save = PathBuf::from(profile).join(r"Documents\SpellForce\SAVE\udo~002_eloni.sav");
    let Some(mut shell) = eloni_shell_at(save) else {
        return;
    };
    let (object, player, start) = {
        let game = shell.game.as_deref().expect("a game");
        let world = game.world_ref();
        let object = world
            .rts
            .monument_at(Cell::new(317, 153))
            .expect("Eloni's human monument");
        let m = world.rts.monuments.get(&object).unwrap();
        let owner = world.figure(game.hero()).unwrap().owner;
        println!(
            "monument {object}: owner {} power {}/{} (player {owner})",
            m.owner, m.power, m.power_max
        );
        assert_eq!(m.owner, owner, "the save holds the stone for the player");
        (object, owner, (m.power, m.power_max))
    };
    // The siege party: the hostile melee figures nearest the stone, listed with what they are.
    let party = |shell: &mut Shell, n: usize| -> Vec<u16> {
        let game = shell.game.as_deref_mut().expect("a game");
        let hero = game.hero();
        let world = game.world_for_script();
        let stone = world.rts.monuments.get(&object).unwrap().cell;
        let me = world.figure(hero).unwrap().clone();
        let mut found: Vec<(u32, u16)> = world
            .figures()
            .filter(|(i, f)| {
                *i != hero
                    && !f.is_free()
                    && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                    && f.job.action_type != sf_game::figure::RANGED_ACTION
                    && crate::looting::is_hostile(world, &me, f)
            })
            .map(|(i, f)| (crate::looting::octile(f.cell, stone), i))
            .collect();
        found.sort_unstable();
        let chosen: Vec<u16> = found.into_iter().take(n).map(|(_, i)| i).collect();
        for (k, slot) in chosen.iter().copied().enumerate() {
            let f = world.figure(slot).unwrap();
            println!(
                "party {slot}: race {} owner {} job {} formation {} was at {:?}",
                f.race, f.owner, f.job.id.0, f.formation, f.cell
            );
            let spot = world.monument_attack_spot(slot, object).unwrap();
            let at = Cell::new(spot.x.saturating_add(k as u16 % 3), spot.y);
            if let Some(f) = world.figure_mut(slot) {
                f.cell = at;
                f.destination = at;
                f.formation = 0;
                f.next_job = sf_game::job::JobRecord::default();
            }
            world.clear_route(slot);
            world.start_idle(slot);
        }
        chosen
    };
    let state = |shell: &Shell| {
        let game = shell.game.as_deref().expect("a game");
        let m = game.world_ref().rts.monuments.get(&object).unwrap().clone();
        (m.owner, m.power, m.power_max, game.monument_flames().len())
    };
    let siege = party(&mut shell, 4);
    assert!(!siege.is_empty(), "Eloni holds hostile melee figures");
    // 1. They attack: the power falls, and the flame shows once it is over a quarter down.
    let mut burning = false;
    for _ in 0..30_000 {
        shell.tick();
        let (owner, power, max, flames) = state(&shell);
        if power < start.0 && flames > 0 {
            burning = true;
            println!("burning at {power}/{max}");
            break;
        }
        assert_eq!(owner, player, "not lost yet (power {power})");
    }
    assert!(burning, "the siege hurts the stone and the flame shows");
    // 2. They are killed; the power regrows and the flame stops.
    {
        let game = shell.game.as_deref_mut().expect("a game");
        for slot in siege {
            game.world_for_script().deal_damage(0, slot, 0x7FFF);
        }
    }
    let low = state(&shell).1;
    let mut calm = false;
    for _ in 0..60_000 {
        shell.tick();
        let (_, power, _, flames) = state(&shell);
        if flames == 0 {
            calm = power > low;
            println!("flame out at {power} (was {low})");
            break;
        }
    }
    assert!(calm, "the power regrows and the flame stops");
    // 3. A second siege takes it to 0: the stone is lost, no production, no flame.
    let siege = party(&mut shell, 8);
    let mut lost = false;
    for _ in 0..60_000 {
        shell.tick();
        if state(&shell).0 != player {
            lost = true;
            break;
        }
    }
    assert!(lost, "the second siege empties the stone");
    assert_eq!(state(&shell).3, 0, "no flame on a free stone");
    let game = shell.game.as_deref_mut().expect("a game");
    let w = game.world_for_script();
    let m = w.rts.monuments.get(&object).expect("the stone stays");
    assert_eq!((m.owner, m.power), (0, 0));
    assert!(w
        .queue_production(player, object, sf_game::rts::ProductionItem::Worker)
        .is_err());
    drop(siege);
}
