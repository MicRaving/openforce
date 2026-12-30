// SPDX-License-Identifier: GPL-3.0-or-later
// The free game the playtester played (Coop_08_light, the lobby's Ready-made hero `pdm_01p`,
// "Enemies - less"), driven through the app's own free-game loader: what the computer seat
// actually does (lane freefix2-final round 3, pt-free4 F4-1/F4-2/F4-5; lane freefix5-final,
// pt-free5 F5-3).
//
// The lane's earlier headless test built its own world and passed while the live game did the old
// thing. Three causes this file pins down through the app's path:
// - `Game::add_computer` passed only the seats added *before* a seat, so the first seat (owner 2)
//   knew no enemy at all (`brain.targets` empty): its "own side" filter accepted the pass by the
//   player's base (tower back at (263,249)), its army had no attack target (no wave ever) and its
//   defence walked at anything within 24 cells of its buildings;
// - the whole-army defence march is not the engine's rule (the home crew and each figure's battle
//   check defend), so the elf army parked and killed at the player's start;
// - the hero claimed the neutral bindstone one cell from the player's start.
//
// freefix5-final (F5-3): the seat's building sites and its muster point were measured from its
// *monument*, which on Coop_08_light lies toward the player, so a medium headquarters stood at
// (272,249) - 8 cells from the player's monument - and the army mustered at (257,248), between the
// two bases. Both now go through `on_own_side` against the seat's home (AI-02-30).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use sf_game::Cell;

/// The free game the playtester started: `stem` in the lobby's map list, the Ready-made avatar,
/// "Enemies - less", through the app's free-game panel and loader (`no_scripts` false runs the
/// map's own Lua as the playtest did).
fn free_game_shell(stem: &str, no_scripts: bool) -> Option<Shell> {
    free_game_shell_with(stem, no_scripts, 0)
}

/// The shell booted through the menu into the free-game screen, no map picked yet: the state the
/// lobby's own defaults are read in (COOP-SEATS).
fn free_game_screen(no_scripts: bool) -> Option<Shell> {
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
        no_scripts,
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
    assert_eq!(shell.phase(), Phase::FreeGame);
    Some(shell)
}

/// [`free_game_shell`] with the lobby's difficulty index (0 less, 1 normal, 2 more, 3 Extreme).
fn free_game_shell_with(stem: &str, no_scripts: bool, difficulty: i32) -> Option<Shell> {
    let mut shell = free_game_screen(no_scripts)?;
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem(stem), "{stem} is in the free-game list");
    use sf_ui::freegame::Combo;
    // The coop map starts with its other seats closed (owner decision 11-20, UI-01-66 round 4);
    // these tests play the skirmish variant, so seat 1 is opened as the enemy computer player.
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
    assert_eq!(panel.slots().get(1), Some(&sf_ui::SlotKind::Computer));
    panel.act(sf_ui::FreeGameAction::Box(Combo::Difficulty));
    // The playtester's "Enemies - less".
    panel.act(sf_ui::FreeGameAction::Pick(
        Combo::Difficulty,
        usize::try_from(difficulty).unwrap_or(0),
    ));
    // The playtester's hero: the lobby's Ready-made avatar, not the created level-1 hero.
    panel.choose_first_ready_made();
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    assert_eq!(
        setup.difficulty, difficulty as u8,
        "the lobby's difficulty row"
    );
    shell.start_free_game(setup);
    shell.load_game().unwrap();
    // These tests pin the sim and the seat, not our avatar chase: the avatar is set to mode 1
    // explicitly (the app's default is 0 since O3-1) with the chase off, so it keeps the engine's
    // behaviour (answers a fight in reach, stands otherwise). The chase's own case is
    // `the_idle_avatars_auto_attack_setting_decides_the_answer_to_ranged_fire`.
    let world = shell.game.as_deref_mut().unwrap().world_for_script();
    world.set_auto_attack(1, 2);
    world.set_avatar_chase(false);
    if !no_scripts {
        quiet_creep_clans(&mut shell);
    }
    Some(shell)
}

/// Whether `cell` lies on the seat's own side: nearer its own home than the player's start (the
/// lobby's seat, AI-02-27/AI-02-30).
fn on_own_side(cell: Cell, own_home: Cell, player_start: Cell) -> bool {
    sf_game::buildings::engine_distance(cell, own_home)
        < sf_game::buildings::engine_distance(cell, player_start)
}

/// COOP-SEATS (owner decision 11-20, UI-01-66 round 4): a coop map opens with its computer seats
/// **closed** - the coop maps are built for players on one side, so an enemy seat in one of them
/// is a second enemy at the player's own door - and the player may open one in the lobby. The
/// world then holds exactly the seats the player left open. A map table 2052 lists
/// (`Marketplace`, platform 309) offers no computer seat at all (UI-01-133).
#[test]
fn a_coop_maps_computer_seats_are_closed_by_default_and_open_when_the_player_opens_one() {
    use sf_ui::freegame::Combo;
    use sf_ui::{FreeGameAction, FreeGameEvent, SlotKind};
    // 1. Closed by default: the world starts with no computer seat and no enemy figure.
    let Some(mut shell) = free_game_screen(true) else {
        return;
    };
    {
        let panel = &mut shell.free_ui.as_mut().unwrap().panel;
        assert!(panel.select_stem("Coop_08_light"));
        assert_eq!(
            panel.slots(),
            &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed],
            "a coop map's computer seats are closed by default"
        );
        let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
            panic!("the free game starts");
        };
        assert_eq!(
            setup
                .slots
                .iter()
                .filter(|k| **k == SlotKind::Computer)
                .count(),
            0
        );
        shell.start_free_game(setup);
    }
    shell.load_game().unwrap();
    {
        let world = shell.game.as_deref().unwrap().world_ref();
        assert!(world.is_free_game());
        assert!(
            world.computer_seats().is_empty(),
            "no computer seat: {:?}",
            world.computer_seats()
        );
        assert!(
            world.figures().all(|(_, f)| f.owner <= 1),
            "no figure of a computer seat (owner 2+) is placed"
        );
    }
    // 2. The player opens seat 1 in the lobby: the world holds exactly that one seat, at the
    //    seat's own cell (owner 2, the first computer owner).
    let Some(mut shell) = free_game_screen(true) else {
        return;
    };
    let seat_cell = {
        let panel = &mut shell.free_ui.as_mut().unwrap().panel;
        assert!(panel.select_stem("Coop_08_light"));
        panel.act(FreeGameAction::Pick(Combo::Seat(1), 0));
        assert_eq!(
            panel.slots().get(1),
            Some(&SlotKind::Computer),
            "the seat opens"
        );
        let seat_cell = panel
            .maps()
            .get(panel.selected())
            .and_then(|m| m.seats.get(1))
            .map(|s| s.cell)
            .expect("the coop map's second seat");
        let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
            panic!("the free game starts");
        };
        assert_eq!(
            setup
                .slots
                .iter()
                .filter(|k| **k == SlotKind::Computer)
                .count(),
            1
        );
        shell.start_free_game(setup);
        seat_cell
    };
    shell.load_game().unwrap();
    {
        let world = shell.game.as_deref().unwrap().world_ref();
        assert_eq!(
            world.computer_seats().len(),
            1,
            "exactly the one seat the player opened"
        );
        let seat = world
            .computer_seats()
            .get(&2)
            .expect("the opened seat is the first computer owner (2)");
        assert_eq!(
            (seat.home.x, seat.home.y),
            seat_cell,
            "the seat plays its map cell"
        );
    }
    // 3. A listed map offers no computer seat (UI-01-133): Marketplace runs platform 309, where
    //    `World::set_free_game` refuses the free-game flag (AI-01-27), so a seat there would get
    //    an avatar and no brain. The table is closed and the started world holds no seat.
    let Some(mut shell) = free_game_screen(true) else {
        return;
    };
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem("Marketplace"));
    assert_eq!(
        panel.slots(),
        &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed],
        "a map table 2052 lists has no computer seat"
    );
    panel.act(FreeGameAction::Pick(Combo::Seat(1), 0));
    assert_eq!(
        panel.slots().get(1),
        Some(&SlotKind::Closed),
        "and none can be opened"
    );
    let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    assert_eq!(
        setup
            .slots
            .iter()
            .filter(|k| **k == SlotKind::Computer)
            .count(),
        0
    );
    shell.start_free_game(setup);
    shell.load_game().unwrap();
    let world = shell.game.as_deref().unwrap().world_ref();
    assert!(
        world.computer_seats().is_empty(),
        "the started world holds no computer seat"
    );
}

#[test]
fn the_free_games_buildings_and_its_army_stay_on_its_own_side() {
    let Some(mut shell) = free_game_shell("Coop_08_light", false) else {
        return;
    };
    let human_start = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .map_start
        .expect("the seat's start is the map start (FREEGAME-01-05)");
    assert_eq!((human_start.x, human_start.y), (269, 245));
    let human_monument = Cell::new(264, 243);
    for round in 0..14 {
        for _ in 0..1000 {
            shell.tick();
        }
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let seat = game
            .computer()
            .and_then(|c| c.seat(2))
            .expect("the elf seat");
        let home = seat.setup.home;
        let now = (round + 1) * 1000;
        // 1. Every building the seat puts down stands on its own side: nearer its home than the
        //    player's start. The live defect (pt-free5 F5-3, t~12000) is the medium headquarters at
        //    (272,249), 8 cells from the player's monument.
        let buildings: Vec<(u8, Cell)> = world
            .rts
            .records
            .iter()
            .filter(|(_, b)| b.owner == 2)
            .map(|(_, b)| (b.kind, b.cell))
            .collect();
        for (kind, cell) in &buildings {
            assert!(
                on_own_side(*cell, home, human_start),
                "t{now}: the seat's building kind {kind} at ({}, {}) stands on the player's side \
                 (home ({}, {}), player start ({}, {}))",
                cell.x,
                cell.y,
                home.x,
                home.y,
                human_start.x,
                human_start.y
            );
            assert!(
                sf_game::buildings::engine_distance(*cell, human_monument) > 10,
                "t{now}: building kind {kind} at ({}, {}) stands {} cells from the player's \
                 monument (the live defect stood 8)",
                cell.x,
                cell.y,
                sf_game::buildings::engine_distance(*cell, human_monument)
            );
        }
        // 2. The army musters on its own side too. The live defect: (257,248), 7 cells from the
        //    player's monument, between the two bases.
        if let Some(rally) = seat.brain.rally {
            assert!(
                on_own_side(rally, home, human_start),
                "t{now}: the army musters at ({}, {}), on the player's side (home ({}, {}), \
                 player start ({}, {}))",
                rally.x,
                rally.y,
                home.x,
                home.y,
                human_start.x,
                human_start.y
            );
        }
        // 3. The seat still builds and produces (a seat that builds nothing passes 1 and 2
        //    trivially).
        if now >= 4000 {
            assert!(
                buildings.len() >= 4,
                "t{now}: the seat's base: {buildings:?}"
            );
        }
        if now % 2000 == 0 {
            println!(
                "t{now} home {:?} rally {:?} buildings {:?}",
                home, seat.brain.rally, buildings
            );
        }
    }
}

/// The wave as the engine's arm makes it (lane freefix5-final, F5-1/F5-2): `AttackGroupSize`
/// (5) members of the clan's pool, and the pool is the clan's **walking** soldiers - the engine
/// orders a wave's members job 38 into a formation (0x0076C700, AI-01-10), which only a figure
/// that takes steps runs. Ours took the first five of `Observation::soldiers`, which counts a
/// tower's archer (job 142 `WarTowerIdle`, `rts::tower`) and a figure bound to a building (a
/// production worker at its bench, a builder at its site) as soldiers: the measured first wave was
/// ranger, ranger, builder, tower archer, tower archer.
#[test]
fn the_free_games_waves_are_walking_soldiers_not_tower_crews() {
    let Some(mut shell) = free_game_shell("Coop_08_light", false) else {
        return;
    };
    // The playtester's seat: Easy, this seed's style (`first_attack` 6), its ranger production
    // stops at four soldiers ("army 4/10", `QueueUnit` refused `CannotAfford` at t3135), so a
    // pool of the seven the first scouts need (MinimalHomePointCrew 5 + ScoutGroupSize 2, AI-01-10)
    // never forms in twenty thousand ticks. With tower crews and builders counted as soldiers it
    // formed at t6854 and a "wave of five" left at t12882.
    let mut waves: Vec<RecordedWave> = Vec::new();
    let mut seen = 0usize;
    let mut first_pool = None;
    for t in 0..20_000u32 {
        shell.tick();
        if t % 50 != 0 {
            continue;
        }
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let seat = game.computer().and_then(|c| c.seat(2)).expect("elf seat");
        first_pool = first_pool.or(seat.brain.first_pool);
        // Every wave the seat launches: its members are figures that can walk and fight.
        for (tick, n) in seat.brain.notes.iter().skip(seen) {
            if !n.starts_with("attack ") {
                continue;
            }
            let mut members = Vec::new();
            for m in &seat.brain.wave {
                let f = world.figure(*m).expect("a wave member");
                members.push((*m, f.job.task, f.job.id.0, f.building));
                assert!(
                    f.building == 0 && f.job.id.0 != sf_game::JobId::WAR_TOWER_IDLE.0,
                    "t{tick}: wave {n} takes figure {m} ({n}): it stands bound to building {} in \
                     job {} - not a walking soldier",
                    f.building,
                    f.job.id.0
                );
                assert!(
                    !sf_game::rts::is_civilian(f.job.task) && !world.is_worker(*m),
                    "t{tick}: wave {n} takes a worker: figure {m} kind {}",
                    f.job.task
                );
            }
            assert!(
                members.len() <= 5,
                "t{tick}: a wave of {} (AttackGroupSize is 5): {members:?}",
                members.len()
            );
            waves.push((*tick, members));
        }
        seen = seen.max(seat.brain.notes.len());
    }
    let seat = shell
        .game
        .as_deref()
        .unwrap()
        .computer()
        .and_then(|c| c.seat(2))
        .expect("elf seat");
    let soldiers: Vec<(u16, u16, u16, u8)> = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figures()
        .filter(|(_, f)| f.owner == 2 && !sf_game::rts::is_civilian(f.job.task))
        .map(|(i, f)| (i, f.cell.x, f.cell.y, f.job.task))
        .collect();
    println!(
        "waves {waves:?} first_pool {first_pool:?} last_wave {:?} seat soldiers {soldiers:?}",
        seat.brain.last_wave
    );
}

/// A wave as the wave test records it: the tick it left and its members
/// `(figure, kind, job, building)`.
type RecordedWave = (u64, Vec<(u16, u8, u16, u16)>);

/// Run the playtest's case (F5-2/F5-8) with the avatar's auto-attack `mode`: the elf seat's
/// rangers are ordered onto the idle avatar, which stands where he is. Returns `(the hero's job
/// ids seen for 400 ticks after the first hit, whether the hate table names a shooter, the
/// shell, the rangers ordered)`.
///
/// The playtest met **four** rangers (unit 550) in the seat's army; the mix the free game's
/// computer player fields is ours (AI-02-05/-32: the unit menu ranks by the goods the seat holds,
/// so the army's composition follows its economy), so this fixture orders every ranger the seat
/// has - four in the playtest's run, three since the free-side approach of `stand_by`
/// (scenfix-b, RTS-01-30) moved the seat's economy. What the test holds are the avatar's
/// answers, not the count.
fn idle_hero_under_fire(mode: u8) -> Option<(Vec<u16>, bool, Shell, Vec<u16>)> {
    let mut shell = free_game_shell("Coop_08_light", false)?;
    let hero = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .avatar_of(play::HERO_OWNER)
        .expect("the player's avatar");
    {
        // What the app's setting does at load: the mode, and our chase with it.
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        world.set_auto_attack(mode, 2);
        world.set_avatar_chase(mode >= 1);
    }
    let mut rangers: Vec<u16> = Vec::new();
    for _ in 0..12_000 {
        if rangers.len() >= 4 {
            break;
        }
        shell.tick();
        rangers = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .figures()
            .filter(|(_, f)| f.owner == 2 && f.job.task == 11 && f.unit_id == 550)
            .map(|(i, _)| i)
            .take(4)
            .collect();
    }
    assert!(
        !rangers.is_empty(),
        "the elf seat fields rangers (unit 550) in this run: {rangers:?}"
    );
    let game = shell.game.as_deref_mut().unwrap();
    for r in &rangers {
        game.world_for_script().order_attack(*r, hero);
    }
    let before = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("the hero")
        .stats
        .life
        .current();
    for _ in 0..3_000 {
        shell.tick();
        let world = shell.game.as_deref().unwrap().world_ref();
        if world.figure(hero).expect("the hero").stats.life.current() < before {
            break;
        }
    }
    let mut jobs = Vec::new();
    for _ in 0..400 {
        shell.tick();
        let world = shell.game.as_deref().unwrap().world_ref();
        if let Some(h) = world.figure(hero) {
            jobs.push(h.job.id.0);
        }
    }
    let world = shell.game.as_deref().unwrap().world_ref();
    if let Some(h) = world.figure(hero) {
        let seen: Vec<String> = rangers
            .iter()
            .filter_map(|r| world.figure(*r).map(|f| (r, f)))
            .map(|(r, f)| {
                format!(
                    "{r}:{:?} sector {} job {} d{}",
                    f.cell,
                    world.grid.sector(f.cell),
                    f.job.id.0,
                    sf_game::buildings::engine_distance(f.cell, h.cell)
                )
            })
            .collect();
        println!(
            "mode {mode}: hero {:?} sector {} life {} job {}, hate {:?}, shooters {seen:?}",
            h.cell,
            world.grid.sector(h.cell),
            h.stats.life.current(),
            h.job.id.0,
            h.hate
                .iter()
                .filter(|e| e.figure != 0)
                .map(|e| (e.figure, e.aggro, e.hate))
                .collect::<Vec<_>>()
        );
    }
    let known = world.figure(hero).is_some_and(|h| {
        h.hate
            .iter()
            .any(|e| rangers.contains(&e.figure) && e.aggro > 10_000)
    });
    Some((jobs, known, shell, rangers))
}

/// F5-2/F5-8 (owner 2026-11-20): the avatar's own auto-attack setting decides what the idle
/// avatar does when rangers shoot him from beyond his blow's reach. **Mode 0** he stands as the
/// engine's avatar does (`0x0075BB20` -> `0x007607A7`, COMBAT-01-33; T-001) yet still knows who
/// shot him (record_attack, COMBAT-01-03/-07). **Modes 1 and 2** (the default is 1) he walks at
/// the shooter (job 39) and fights it (job 40); a player's move order during the chase wins.
#[test]
fn the_idle_avatars_auto_attack_setting_decides_the_answer_to_ranged_fire() {
    let hunting = |jobs: &[u16]| jobs.iter().any(|j| *j == 39 || *j == 40);
    let Some((jobs, known, _, _)) = idle_hero_under_fire(0) else {
        return;
    };
    println!("mode 0 jobs {jobs:?}");
    assert!(known, "mode 0: the hero's hate table names a shooter");
    assert!(!hunting(&jobs), "mode 0: the avatar stands (job 42)");
    for mode in [1u8, 2] {
        let (jobs, _, _, _) = idle_hero_under_fire(mode).expect("the free game");
        println!(
            "mode {mode} jobs {:?}",
            jobs.iter().take(40).collect::<Vec<_>>()
        );
        assert!(
            hunting(&jobs),
            "mode {mode}: the avatar walks at the shooter and fights it"
        );
    }
}

/// AUTO-DEF (owner 2026-11-24): the setting **off** must not switch the hero's defence off. The
/// engine's idle check still runs - the avatar fights **where it stands** and answers an attacker
/// inside its own blow's reach, and never walks after one (T-001: all seven of the hero's own
/// starts were against an adjacent enemy, COMBAT-01-33). The seat's melee soldier is ordered onto
/// the idle avatar: it walks up, the avatar takes the blow job (40) and hurts it. Modes 1 and 2
/// answer just the same; the difference is only the chase beyond reach (F5-2's test above).
#[test]
fn the_idle_avatars_setting_off_still_answers_a_melee_attacker_in_reach() {
    for mode in [0u8, 1, 2] {
        let Some(fight) = idle_hero_meleed(mode) else {
            return;
        };
        println!("mode {mode}: {fight}");
        assert!(
            fight.blow,
            "mode {mode}: the hero answers the soldier in reach (job 40): {:?}",
            fight.jobs
        );
        assert!(
            fight.attacker_lost_life,
            "mode {mode}: the hero's blow lands on the soldier: {} -> {} ({:?})",
            fight.attacker_life, fight.attacker_life_min, fight.jobs
        );
        if mode == 0 {
            assert!(
                !fight.hunted,
                "mode 0: the hero stays where it stands and never walks after an enemy (no \
                 job 39): {:?}",
                fight.jobs
            );
            assert!(
                fight.moved <= 1,
                "mode 0: the hero did not leave its cell {:?} -> {:?}",
                fight.from,
                fight.to
            );
        }
    }
}

/// What one run of [`idle_hero_meleed`] saw.
struct MeleeFight {
    jobs: Vec<u16>,
    blow: bool,
    hunted: bool,
    from: Cell,
    to: Cell,
    moved: u16,
    attacker_life: i32,
    attacker_life_min: i32,
    attacker_lost_life: bool,
}

impl std::fmt::Display for MeleeFight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut seen: Vec<u16> = self.jobs.clone();
        seen.sort_unstable();
        seen.dedup();
        write!(
            f,
            "hero {:?} -> {:?} ({} cells), jobs seen {seen:?}, soldier life {} -> {}",
            self.from, self.to, self.moved, self.attacker_life, self.attacker_life_min
        )
    }
}

/// Run the playtest's melee case with the avatar's auto-attack `mode`: the seat's first **melee**
/// walking soldier (a blow, no ranged block) is ordered onto the idle avatar, which stands where it
/// is. Returns what the hero did for 1500 ticks after the order, or `None` when the free game and
/// the seat's army are not there.
fn idle_hero_meleed(mode: u8) -> Option<MeleeFight> {
    let mut shell = free_game_shell("Coop_08_light", false)?;
    let hero = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .avatar_of(play::HERO_OWNER)
        .expect("the player's avatar");
    {
        // What the app's setting does at load: the mode, and our chase with it.
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        world.set_auto_attack(mode, 2);
        world.set_avatar_chase(mode >= 1);
    }
    // The seat's army grows; wait for a melee walking soldier (the rangers of F5-2 keep their
    // distance and are that test's case).
    let mut soldier = None;
    for _ in 0..20_000 {
        shell.tick();
        let world = shell.game.as_deref().unwrap().world_ref();
        soldier = walking_soldiers(world, 2).into_iter().find(|i| {
            world
                .figure(*i)
                .is_some_and(|f| f.melee.max_range >= 1 && f.ranged.max_range == 0)
        });
        if soldier.is_some() {
            break;
        }
    }
    let Some(soldier) = soldier else {
        let world = shell.game.as_deref().unwrap().world_ref();
        let army: Vec<(u16, u16, u16, u16)> = walking_soldiers(world, 2)
            .into_iter()
            .filter_map(|i| {
                world
                    .figure(i)
                    .map(|f| (i, f.unit_id, f.melee.max_range, f.ranged.max_range))
            })
            .collect();
        println!("skip: the seat fields no melee walking soldier in 20000 ticks: {army:?}");
        return None;
    };
    let from = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("the hero")
        .cell;
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .world_for_script()
        .order_attack(soldier, hero);
    let attacker_life = |shell: &Shell| {
        shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .figure(soldier)
            .map(|f| f.stats.life.current())
            .unwrap_or(0)
    };
    let full = attacker_life(&shell);
    let mut fight = MeleeFight {
        jobs: Vec::new(),
        blow: false,
        hunted: false,
        from,
        to: from,
        moved: 0,
        attacker_life: full,
        attacker_life_min: full,
        attacker_lost_life: false,
    };
    for _ in 0..1_500 {
        shell.tick();
        let world = shell.game.as_deref().unwrap().world_ref();
        let Some(h) = world.figure(hero) else {
            break;
        };
        let job = h.job.id.0;
        fight.jobs.push(job);
        fight.blow |= job == 40;
        fight.hunted |= job == 39;
        fight.to = h.cell;
        fight.moved = sf_game::buildings::engine_distance(fight.from, fight.to);
        let life = world
            .figure(soldier)
            .map(|f| f.stats.life.current())
            .unwrap_or(0);
        fight.attacker_life_min = fight.attacker_life_min.min(life);
        fight.attacker_lost_life |= fight.attacker_life_min < fight.attacker_life;
    }
    Some(fight)
}

/// A player's move order wins over the avatar's chase (mode 1): ordered away mid-chase, the avatar
/// walks and neither hunts nor hits while the order runs.
#[test]
fn a_move_order_wins_over_the_avatars_chase() {
    let Some((_, _, mut shell, _)) = idle_hero_under_fire(1) else {
        return;
    };
    let hero = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .avatar_of(play::HERO_OWNER)
        .expect("the avatar");
    let from = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("hero")
        .cell;
    let to = Cell::new(from.x.saturating_sub(12).max(2), from.y);
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .queue(sf_game::Command::Walk {
            figure: hero,
            to,
            run: true,
        });
    let mut seen: Vec<u16> = Vec::new();
    for _ in 0..40 {
        shell.tick();
        let job = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .figure(hero)
            .map(|h| h.job.id.0);
        seen.push(job.unwrap_or(0));
    }
    let now = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("hero")
        .cell;
    println!("ordered from {from:?} to {to:?}; at {now:?}, jobs {seen:?}");
    // The order takes the figure within a few ticks and the chase does not come back over it.
    assert!(
        seen.iter().rev().take(20).all(|j| *j != 39 && *j != 40),
        "the order is not overridden by the chase: {seen:?}"
    );
}
/// F5-9 (lane freefix5-final): a right click on an enemy building with the hero selected orders
/// the attack. The playtest's click on the elf headquarters under construction walked the hero to
/// it and struck nothing: a tall model is drawn above its footprint, and the ground cell under the
/// pointer lies *behind* the building, so the click classified as ground. The pick now takes the
/// building under the pointer the way the left click and the RTS placement do (`building_under`,
/// INPUT-01-04's order for a hostile building is job 141, COMBAT-01-14).
#[test]
fn a_right_click_on_an_enemy_building_orders_an_attack() {
    let Some(mut shell) = free_game_shell("Coop_08_light", false) else {
        return;
    };
    for _ in 0..4_000 {
        shell.tick();
    }
    let viewport = (1920u32, 1080u32);
    let hero = shell.game.as_deref().unwrap().hero();
    let hero_cell = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("the hero")
        .cell;
    let (building, kind, anchor) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        w.rts
            .records
            .iter()
            .filter(|(_, b)| b.owner == 2 && b.health > 0)
            .map(|(i, b)| (*i, b.kind, b.cell))
            .min_by_key(|(_, _, c)| sf_game::buildings::engine_distance(*c, hero_cell))
            .expect("the elf seat's nearest building")
    };
    // The building's screen box, scanning the pixels a player could click on it; keep those whose
    // plain ground pick lands *off* every footprint (the tall model drawn above its cell - the
    // playtest's click), the topmost one first.
    let mut hits: Vec<((f32, f32), Cell)> = Vec::new();
    {
        let game = shell.game.as_deref().unwrap();
        let _scan = game.pixel_scan_caches();
        let mut y = 0.0f32;
        while y < f32::from(u16::try_from(viewport.1).unwrap_or(1080)) {
            let mut x = 0.0f32;
            while x < f32::from(u16::try_from(viewport.0).unwrap_or(1920)) {
                if game.building_under((x, y), viewport) == Some(building) {
                    if let Some(ground) = game.ground_cell_at((x, y), viewport) {
                        if game.world_ref().building_at(ground).is_none() {
                            hits.push(((x, y), ground));
                        }
                    }
                }
                x += 16.0;
            }
            y += 16.0;
        }
    }
    assert!(
        !hits.is_empty(),
        "the building kind {kind} at ({}, {}) is on screen with its model above bare ground",
        anchor.x,
        anchor.y
    );
    let (at, ground) = hits
        .iter()
        .copied()
        .min_by(|a, b| a.0 .1.total_cmp(&b.0 .1))
        .expect("a pixel");
    let cell = {
        let game = shell.game.as_deref().unwrap();
        game.click_cell(at, viewport, None).expect("a click cell")
    };
    println!(
        "building {building} kind {kind} at ({}, {}): {} pixels, top {at:?} -> plain ground \
         ({}, {}) / the pick ({}, {})",
        anchor.x,
        anchor.y,
        hits.len(),
        ground.x,
        ground.y,
        cell.x,
        cell.y
    );
    {
        let game = shell.game.as_deref_mut().unwrap();
        game.world_click(cell, None);
    }
    shell.tick();
    let world = shell.game.as_deref().unwrap().world_ref();
    let h = world.figure(hero).expect("the hero");
    let order = if h.next_job.id == sf_game::JobId::WALK_TO_ATTACK_BUILDING {
        h.next_job
    } else {
        h.job
    };
    println!(
        "hero job {} next {} target {:?} walk_to {:?}",
        h.job.id.0, h.next_job.id.0, order.target, order.walk_to
    );
    assert_eq!(
        order.id,
        sf_game::JobId::WALK_TO_ATTACK_BUILDING,
        "the hero walks to attack the building (job 141), not to the ground behind it"
    );
    assert_eq!(order.target.kind, 2, "the order's target is a building");
    assert_eq!(order.target.index, building);
    let _ = kind;
}

/// F5-6 (lane freefix5-final): the numbers of one standing ranger against a worker - the shot
/// cycle from the unit data (COMBAT-01-11: `J40 13 ticks * 100/weapon speed * 100/fight speed *
/// race FightSpeed/100` plus the 7-tick recovery of job 74), the bow's damage reduced by the
/// worker's armour (COMBAT-01-04) and the worker's life. The playtest saw one worker die per
/// ~100 ticks; this test prints what the data and the code actually give.
#[test]
fn a_ranger_shoots_every_22_ticks_and_a_worker_dies_in_about_430() {
    let Some(mut shell) = free_game_shell("Coop_08_light", false) else {
        return;
    };
    // The human's own monument, its workers and the elf seat's first rangers (the app path).
    use sf_ui::rtspanel::RtsAction;
    let monument = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let start = w.map_start.expect("the start");
        w.rts
            .monuments
            .iter()
            .filter(|(_, m)| !m.is_bindstone())
            .map(|(o, m)| (*o, m.cell))
            .min_by_key(|(_, c)| sf_game::buildings::engine_distance(*c, start))
            .expect("a monument")
    };
    let game = shell.game.as_deref_mut().unwrap();
    game.order_claim(monument.0);
    for _ in 0..900 {
        shell.tick();
        if shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .rts
            .monuments
            .get(&monument.0)
            .is_some_and(|m| m.owner == 1)
        {
            break;
        }
    }
    for _ in 0..600 {
        shell.tick();
    }
    let game = shell.game.as_deref_mut().unwrap();
    game.select_monument(Some(monument.0));
    game.rts_action(RtsAction::QueueWorker);
    let mut rangers: Vec<u16> = Vec::new();
    for _ in 0..6_000 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        rangers = w
            .figures()
            .filter(|(_, f)| f.owner == 2 && on_the_map(f) && f.job.task == 11 && f.unit_id == 550)
            .map(|(i, _)| i)
            .collect();
        if !rangers.is_empty()
            && w.figures().any(|(_, f)| {
                f.owner == 1 && on_the_map(f) && sf_game::rts::is_civilian(f.job.task)
            })
        {
            break;
        }
    }
    let (ranger, worker) = {
        let w = shell.game.as_deref().unwrap().world_ref();
        let ranger = rangers.first().copied().expect("a ranger");
        let worker = w
            .figures()
            .filter(|(_, f)| f.owner == 1 && on_the_map(f) && sf_game::rts::is_civilian(f.job.task))
            .map(|(i, _)| i)
            .next()
            .expect("the human's worker");
        (ranger, worker)
    };
    {
        let w = shell.game.as_deref().unwrap().world_ref();
        let r = w.figure(ranger).expect("the ranger");
        let f = w.figure(worker).expect("the worker");
        let race = w
            .battle
            .as_ref()
            .and_then(|b| b.race(r.race))
            .unwrap_or_default();
        let cycle = 13u32 * 100 * 100 * u32::from(race.fight_speed)
            / (u32::from(r.ranged.speed.max(1)) * 100 * 100);
        println!(
            "ranger {ranger}: unit {} race {} life {}/{} ranged {:?} shoots {} fight_speed(race) {} \
             -> cycle {cycle} + 7 recovery",
            r.unit_id,
            r.race,
            r.stats.life.current(),
            r.stats.life.max(),
            r.ranged,
            r.shoots,
            race.fight_speed
        );
        println!(
            "worker {worker}: unit {} race {} life {}/{} armor {} agility {}",
            f.unit_id,
            f.race,
            f.stats.life.current(),
            f.stats.life.max(),
            f.stats.armor.max(),
            f.stats.agility.max()
        );
    }
    {
        let game = shell.game.as_deref_mut().unwrap();
        // The hero stands out of the ranger's sight: the engine's battle check turns a shooter
        // to the best enemy in reach (the avatar beside the worker), and the seat's scouts walk
        // up and bring the avatar into the fight about 300 ticks after the first ranger. This
        // test pins the bow's cycle and damage against one worker, not the target choice.
        let hero = game.hero();
        let far = game.world_ref().figure(hero).map(|h| h.cell).unwrap();
        game.world_for_script().figure_mut(hero).unwrap().cell =
            Cell::new(far.x.saturating_sub(40), far.y.saturating_sub(40));
        game.world_for_script().order_attack(ranger, worker);
    }
    let mut shots: Vec<u64> = Vec::new();
    let mut last_job = 0u16;
    let mut life_seen: Vec<(u64, i32)> = Vec::new();
    let mut joined_at: Option<u64> = None;
    let start = shell.game.as_deref().unwrap().world_ref().tick;
    for _ in 0..1_200 {
        shell.tick();
        let w = shell.game.as_deref().unwrap().world_ref();
        let r = w.figure(ranger).expect("the ranger");
        if r.job.id == sf_game::JobId(71) && last_job != r.job.id.0 {
            shots.push(w.tick);
        }
        last_job = r.job.id.0;
        let f = w.figure(worker).expect("the worker");
        if joined_at.is_none() && f.job.target.kind != 0 {
            joined_at = Some(w.tick);
        }
        if life_seen
            .last()
            .is_none_or(|(_, l)| *l != f.stats.life.current())
        {
            life_seen.push((w.tick, f.stats.life.current()));
        }
        if f.has_flag(sf_game::figure::figure_flags::DEAD) {
            break;
        }
    }
    let w = shell.game.as_deref().unwrap().world_ref();
    let f = w.figure(worker).expect("the worker");
    let gaps: Vec<u64> = shots
        .windows(2)
        .filter_map(|w| w.first().zip(w.get(1)).map(|(a, b)| b - a))
        .collect();
    // The ranger's arrows land about 43 ticks after the shot starts (the flight). The seat's
    // scouts (melee, AI-01-36's live scouting) walk up to the same worker some 300 ticks after
    // the first ranger and add blows of their own, so only the drops that follow one of the
    // ranger's shots by its flight are the bow's hits.
    // The worker turns on a scout (it takes a target) when the scouts arrive: that tick ends the
    // bow's own measurement.
    let joined = joined_at.unwrap_or(u64::MAX);
    let hits: Vec<i32> = life_seen
        .windows(2)
        .filter(|w| w.get(1).is_some_and(|b| b.0 < joined))
        .filter_map(|w| w.first().zip(w.get(1)).map(|(a, b)| (a.1 - b.1).max(0)))
        .filter(|d| *d > 0)
        .collect();
    let _ = start;
    println!("shots at {shots:?}, gaps {gaps:?}");
    println!("hits {hits:?}, worker life history {life_seen:?}");
    // The engine's cycle (COMBAT-01-11) from the data: J40 13 ticks * race FightSpeed 120 / 100 =
    // 15.6 (15 whole, the fraction carried), plus job 74's 7 ticks, i.e. 22 or 23 ticks a shot.
    assert!(
        gaps.iter().all(|g| (22..=23).contains(g)),
        "the shot cycle from the data is 22/23 ticks: {gaps:?}"
    );
    // The bow rolls 6..11 (its ranged block) and the reduction against the worker's armour 75
    // gives the dealt hits; none may exceed the block's maximum widened by the strength scaling
    // by more than a fifth, and each must be at least the block's minimum. The last drop is the
    // killing shot's, clamped to the life it found (COMBAT-01-04's damage application: life
    // floors at 0), so it is 1..16 where the shot itself was a full 6..16; which tick the last
    // shot falls on, and so what is left, moves with every draw of the sim's one RNG.
    let (full, killing) = hits
        .split_last()
        .map_or((&[][..], None), |(last, rest)| (rest, Some(*last)));
    assert!(
        full.iter().all(|d| (6..=16).contains(d)),
        "each shot deals the bow's damage against armour 75: {full:?} of {hits:?}"
    );
    assert!(
        killing.is_none_or(|d| (1..=16).contains(&d)),
        "the killing shot's drop is its damage clamped to the life left: {hits:?}"
    );
    // Nineteen shots for the worker's 216 life: 19 * 22.5 = about 430 ticks, not one per 100.
    assert!(
        f.has_flag(sf_game::figure::figure_flags::DEAD),
        "the worker dies of the fire"
    );
    let killed_at = life_seen.last().map_or(0, |(t, _)| *t);
    let from = shots.first().copied().unwrap_or(killed_at);
    assert!(
        killed_at.saturating_sub(from) <= 600,
        "the worker of 216 life dies within 600 ticks of the first shot: {}",
        killed_at.saturating_sub(from)
    );
}

#[test]
fn the_free_games_seat_stays_on_its_own_side_and_knows_its_enemy() {
    let Some(mut shell) = free_game_shell("Coop_08_light", true) else {
        return;
    };
    let human_start = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .map_start
        .expect("the seat's start is the map start (FREEGAME-01-05)");
    assert_eq!(
        (human_start.x, human_start.y),
        (269, 245),
        "the human seat's cell on Coop_08_light"
    );
    let human_monument = Cell::new(264, 243);
    let mut first_towers: Option<Vec<Cell>> = None;
    for round in 0..3 {
        for _ in 0..1000 {
            shell.tick();
        }
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        // 1. The seat knows its enemy: the human's seat (pt-free4 F4-1's root cause).
        let seat = game
            .computer()
            .and_then(|c| c.seat(2))
            .expect("the elf seat");
        assert!(
            seat.brain.targets.contains(&human_start),
            "round {round}: the elf seat knows the human's start as an enemy: {:?}",
            seat.brain.targets
        );
        // 2. No tower on the player's side (F4-1): the pass next to the human's base is not the
        //    seat's to guard.
        let towers: Vec<Cell> = world
            .buildings
            .iter()
            .filter(|(_, b)| b.owner != 0)
            .filter(|(_, b)| sf_game::rts::construction::tower_unit(b.kind).is_some())
            .map(|(_, b)| b.cell)
            .collect();
        for c in &towers {
            assert!(
                sf_game::buildings::engine_distance(*c, human_monument) >= 12,
                "round {round}: a tower at ({}, {}) stands {} cells from the player's monument \
                 (the pre-r71 site is (263,249), 6 cells)",
                c.x,
                c.y,
                sf_game::buildings::engine_distance(*c, human_monument)
            );
        }
        assert!(
            !towers.is_empty() || round == 0,
            "the seat still builds towers"
        );
        first_towers.get_or_insert(towers);
        // 3. The rally is on the seat's own side: nearer its own monument than the player's
        //    start (the AI's home point is the seat's monument, not its bindstone cell).
        let own_monument = world
            .rts
            .monuments
            .values()
            .filter(|m| m.owner == 2 && m.race() == Some(3))
            .map(|m| m.cell)
            .min_by_key(|c| sf_game::buildings::engine_distance(*c, seat.setup.home))
            .expect("the seat holds a monument");
        if let Some(rally) = seat.brain.rally {
            assert!(
                sf_game::buildings::engine_distance(rally, own_monument)
                    < sf_game::buildings::engine_distance(rally, human_start),
                "round {round}: rally {rally:?} is on the player's side of the seat's monument \
                 {own_monument:?}"
            );
        }
        // 4. Nobody of the seat stands at the player's start (F4-5), and the player's hero keeps
        //    his life there (F4-2/F4-5: the parked group used to kill him).
        let at_the_start: Vec<(u16, Cell, u8)> = world
            .figures()
            .filter(|(_, f)| f.owner == 2 && !sf_game::rts::is_civilian(f.job.task))
            .map(|(i, f)| (i, f.cell, f.job.task))
            .filter(|(_, c, _)| sf_game::buildings::engine_distance(*c, human_start) <= 10)
            .collect();
        assert!(
            at_the_start.is_empty(),
            "round {round}: seat figures at the player's start: {at_the_start:?}"
        );
        let hero = world
            .avatar_of(play::HERO_OWNER)
            .and_then(|i| world.figure(i))
            .expect("the human's hero");
        assert!(
            hero.stats.life().current() >= 750,
            "round {round}: the player's hero keeps his life at his own start: {}/{}",
            hero.stats.life().current(),
            hero.stats.life().max()
        );
    }
    // The arm: no wave before the script's AttackWaitTime has passed since the pool formed.
    let seat = shell
        .game
        .as_deref()
        .unwrap()
        .computer()
        .and_then(|c| c.seat(2))
        .expect("the elf seat");
    if let Some(first_pool) = seat.brain.first_pool {
        assert!(
            seat.brain.last_wave.is_none_or(|t| t >= first_pool + 6_000),
            "a wave left before the script's 6000-tick attack wait: last {:?} first_pool {}",
            seat.brain.last_wave,
            first_pool
        );
    }
    println!(
        "towers {first_towers:?}, targets {:?}, rally {:?}, waves {}",
        seat.brain.targets, seat.brain.rally, seat.brain.waves
    );
}

/// A wave's whole life through the app's own path (AI-02-26/-32): a wave of `AttackGroupSize` (5)
/// walking soldiers leaves the seat's pool after the script's `AttackWaitTime`, marches to the
/// player's side, fights what it finds there, and its survivors come home to the muster - and the
/// next wave follows `AttackFrequency` after it, not at once.
///
/// The live defect it pins (pt-free6): no wave ever left, so none of this was ever true.
///
/// The avatar is played as a **single game plays it**: `AvatarAutoAttack` 1 gives mode 1 *and* the
/// chase (the app's own coupling, `mp_play_tests.rs` "a single game keeps the player's row: the
/// avatar answers, and it chases"). `free_game_shell_with` sets mode 1 with the chase *off* to keep
/// the chase out of the other side tests, and this test turns it back on: with the chase off the
/// idle avatar stands (the engine's rule, COMBAT-01-33/-40) and the seat's own ranger, which the
/// avatar used to chase down, holds it in the corridor so the wave never reaches the player's side.
/// That is what round 29's `chase29` exposed: on 0.2.2 `battle.rs::may_move` walked the avatar
/// whatever the setting, so the avatar chased and the ranger died.
///
/// The survivors' way home is bounded from their **last fight**, not from the tick the seat's mode
/// leaves Attack (`home_at <= ended + 5000`, AI-02-35's first form of this test): what brings a wave
/// member home is the seat's gather order to an *idle* figure (AI-02-02 `gather_at`), and a member
/// in reach of an enemy does not idle - its own battle check engages (0x0075AECF, AI-02-05). The
/// player's avatar respawns at its bind point, which in a free game is the seat's start (AI-02-29)
/// and here the wave's own target cell (the influence peak, AI-02-35), so the two rangers that
/// survived re-engaged it twice after the seat's attack was over and walked home 268 ticks after
/// their last fight. AI-02-35's 3013-tick measurement was taken when the wave left at t11392 and
/// the hero survived; today's seat (the army of AI-02-32/scenfix-b) leaves at t16372 and kills it.
#[test]
fn a_free_games_wave_leaves_reaches_the_players_side_fights_and_comes_home() {
    // An Extreme seat: since AI-01-36 a wave is the pool above the home crew, so a lesser seat's
    // pool of seven sends two soldiers, which the avatar kills before any comes home.
    let Some(mut shell) = free_game_shell_with("Coop_08_light", false, 3) else {
        return;
    };
    // The avatar played **as a single game plays it** (the app's own coupling, mp_play_tests.rs:457
    // "a single game keeps the player's row: the avatar answers, and it chases"): `AvatarAutoAttack`
    // 1 gives mode 1 *and* the chase. `free_game_shell_with` sets mode 1 with the chase off - a pair
    // no app run produces - to keep the avatar's chase out of the other side tests; this test's
    // crossing was measured with the avatar answering the seat's shooter as that game does, so it
    // turns the chase back on. With the chase off the idle avatar stands (the engine's rule,
    // COMBAT-01-33/-40) and the seat's own ranger holds it in the corridor, so the wave never
    // reaches the player's side (that is what chase29's round-29 fix exposed: on 0.2.2 the avatar
    // chased whatever the setting).
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .world_for_script()
        .set_avatar_chase(true);
    // Since CAMPAIGN-01-15 the first placement hands the seat's start bindstone to the human.
    // An undefended bindstone standing on the active point is reset by the wave's blows and the
    // reset's rebirth hand-over (CAMPAIGN-01-16c, RTS-01-04) re-owns it at power 1000 while the
    // avatar waits inside, so the wave never finds the place empty. This test watches the wave's
    // march, fight and return, not the rebirth cycle: give the stone up and drop the start point
    // so the fixture stays the undefended seat without a bindstone, as before the hand-over.
    {
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        let owner = play::HERO_OWNER;
        let stone = world
            .rts
            .monuments
            .values()
            .find(|m| m.owner == owner && m.is_bindstone())
            .map(|m| m.object);
        if let Some(stone) = stone {
            assert!(world.release_monument(owner, stone));
        }
        world.bind_points.clear();
        world.active_bind_points.clear();
    }
    let (human_start, seat_home) = {
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let home = game
            .computer()
            .and_then(|c| c.seat(2))
            .expect("elf seat")
            .setup
            .home;
        (world.map_start.expect("the player's start"), home)
    };
    let distance = sf_game::buildings::engine_distance;
    let mut wave: Option<(u64, Cell, Vec<u16>)> = None;
    let mut seen_notes = 0usize;
    let mut crossed: Vec<u16> = Vec::new();
    let mut at_target: Vec<u16> = Vec::new();
    let mut fighting: Vec<u16> = Vec::new();
    let mut hurt: Vec<u16> = Vec::new();
    let mut target_hit: Option<(u16, u16)> = None; // (building, health at the first blow)
    let mut ended: Option<u64> = None;
    let mut home_at: Option<u64> = None;
    // The last tick any wave member stood in a fighting job (the seat's gather order only reaches
    // an idle figure; the members' own battle check engages what comes in reach).
    let mut last_fight: Option<u64> = None;
    let mut life: Vec<(u16, i32)> = Vec::new();
    // The pool the wave was drawn from (the wave is the pool above the home crew of 5, AI-01-36).
    let mut wave_pool = 0usize;
    // The pool at the second wave's launch (AI-01-34's formula reads the pool then, and
    // production grows it between waves).
    let mut wave2_pool = 0usize;
    let mut wave2_wave: Vec<u16> = Vec::new();
    // The first wave waits 12000 ticks after the pool (AI-01-36), so the loop runs 18000 longer
    // than when the wait was 6000.
    for _ in 0..40_000u32 {
        shell.tick();
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let seat = game.computer().and_then(|c| c.seat(2)).expect("elf seat");
        if wave.is_none() {
            let mut found = None;
            for (tick, note) in seat.brain.notes.iter().skip(seen_notes) {
                if note.starts_with("attack ") {
                    if let sf_ai::ArmyMode::Attack { target } = seat.brain.mode {
                        found = Some((*tick, target, seat.brain.wave.clone()));
                    }
                }
            }
            seen_notes = seen_notes.max(seat.brain.notes.len());
            if let Some(w) = found {
                println!(
                    "t{}: wave 1 of {} walking soldiers to ({}, {}): {:?}",
                    w.0,
                    w.2.len(),
                    w.1.x,
                    w.1.y,
                    w.2
                );
                for m in &w.2 {
                    let f = world.figure(*m).expect("a wave member");
                    life.push((*m, f.stats.life.current()));
                }
                wave_pool = walking_soldiers(world, 2).len();
                wave = Some(w);
            }
        }
        let Some((_left, target, members)) = wave.clone() else {
            continue;
        };
        for m in &members {
            // A freed slot is reused by another figure (the map's own creatures): a wave member is
            // alive only while its slot still holds a live figure of the seat's - figure 102 of the
            // first Easy wave died at the player's hero and its slot came back as an owner-0
            // creature at (205,122) within 100 ticks.
            let Some(f) = world.figure(*m).filter(|f| f.owner == 2) else {
                continue;
            };
            if f.has_flag(sf_game::figure::figure_flags::DEAD) {
                continue;
            }
            let c = f.cell;
            if distance(c, human_start) < distance(c, seat_home) && !crossed.contains(m) {
                crossed.push(*m);
            }
            if distance(c, target) <= 10 && !at_target.contains(m) {
                at_target.push(*m);
            }
            if matches!(f.job.id.0, 8 | 39 | 40 | 71 | 74 | 141) {
                if !fighting.contains(m) {
                    fighting.push(*m);
                }
                last_fight = Some(world.tick);
            }
            if let Some((_, before)) = life.iter().find(|(i, _)| i == m) {
                if f.stats.life.current() < *before && !hurt.contains(m) {
                    hurt.push(*m);
                }
            }
        }
        // What the wave found there: a building of the player's took a blow.
        if target_hit.is_none() {
            if let Some((index, b)) = world
                .rts
                .records
                .iter()
                .filter(|(_, b)| b.owner != 0 && b.owner != 2 && distance(b.cell, target) <= 20)
                .min_by_key(|(_, b)| distance(b.cell, target))
            {
                let full = b.life_max.max(1);
                if b.health < full {
                    target_hit = Some((*index, b.health));
                }
            }
        }
        if !matches!(seat.brain.mode, sf_ai::ArmyMode::Attack { .. }) && ended.is_none() {
            ended = Some(world.tick);
            println!(
                "t{}: the wave is over at ({}, {}); crossed {crossed:?}, at the target \
                 {at_target:?}, fighting {fighting:?}, hurt {hurt:?}, building {target_hit:?}",
                world.tick, target.x, target.y
            );
        }
        if ended.is_some() {
            let rally = seat.brain.rally.unwrap_or(seat_home);
            let alive: Vec<u16> = members
                .iter()
                .copied()
                .filter(|m| {
                    world.figure(*m).is_some_and(|f| {
                        f.owner == 2 && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                    })
                })
                .collect();
            let everywhere_home = alive.iter().all(|m| {
                world
                    .figure(*m)
                    .is_some_and(|f| distance(f.cell, rally) <= 14)
            });
            if home_at.is_none() && everywhere_home && !alive.is_empty() {
                home_at = Some(world.tick);
                println!(
                    "t{}: {} survivors home at ({}, {}): {:?}",
                    world.tick,
                    alive.len(),
                    rally.x,
                    rally.y,
                    alive
                        .iter()
                        .filter_map(|m| world.figure(*m).map(|f| (*m, f.cell)))
                        .collect::<Vec<_>>()
                );
            }
            // The survivors' walk home can be short (the rally point is the seat's own), so the loop
            // runs on until the seat's second wave has left, as the test's last check needs.
            let waves = seat
                .brain
                .notes
                .iter()
                .filter(|(_, n)| n.starts_with("attack "))
                .count();
            if waves >= 2 && wave2_pool == 0 {
                wave2_pool = walking_soldiers(world, 2).len();
                wave2_wave = seat.brain.wave.clone();
            }
            if home_at.is_some() && waves >= 2 {
                break;
            }
        }
    }
    assert!(
        shell.game.as_deref().unwrap().world_ref().avatar_chase,
        "this test plays the avatar as a single game does at `AvatarAutoAttack` 1: the chase stays \
         on for the whole run (the app's own coupling, mp_play_tests.rs:457)"
    );
    let (left, target, members) = wave.expect("a wave left the seat's pool");
    assert_eq!(
        members.len(),
        wave_pool.saturating_sub(5).max(1),
        "AttackGroupSize is 0: the wave is the pool of {wave_pool} above the home crew of 5 \
         (AI-01-36): {members:?}"
    );
    // One member may stay behind (it was 4 of 5 when the wave was a constant 5).
    let needed = members.len().saturating_sub(1).max(1);
    assert!(
        crossed.len() >= needed,
        "t{left}: the wave to ({}, {}) reached the player's side with {} of its {} members \
         ({needed} needed): {crossed:?}",
        target.x,
        target.y,
        crossed.len(),
        members.len()
    );
    assert!(
        !at_target.is_empty(),
        "t{left}: no wave member came within 10 cells of its target ({}, {}): the wave did not \
         arrive",
        target.x,
        target.y
    );
    assert!(
        !fighting.is_empty() || target_hit.is_some(),
        "t{left}: the wave at ({}, {}) neither struck nor was struck: fighting {fighting:?}, \
         building {target_hit:?}",
        target.x,
        target.y
    );
    assert!(
        hurt.is_empty() || !fighting.is_empty(),
        "a hurt wave member means it fought: hurt {hurt:?}, fighting {fighting:?}"
    );
    let ended = ended.expect("the wave's attack ended (it found the place empty or won)");
    let home_at = home_at.expect("the survivors came home to the muster");
    assert!(
        home_at >= ended,
        "the survivors were home at t{home_at}, before the wave ended at t{ended}"
    );
    // The walk home is measured from the survivors' last fight: a member in reach of an enemy does
    // not idle, and the seat's gather order only reaches idle figures (0x0075AECF, AI-02-02).
    let last_fight = last_fight.unwrap_or(ended);
    assert!(
        home_at <= last_fight + 5_000,
        "the survivors took {} ticks to come home from their last fight at t{last_fight} (the \
         seat's attack ended at t{ended}, target ({})); the second wave left before they did",
        home_at.saturating_sub(last_fight),
        target.x
    );
    // The delta is signed: a survivor that reaches the muster may engage again before the run
    // ends (the seat's second wave), so its last fight can lie after t{home_at} (`home_at` is the
    // tick the last survivor stood at the rally). The bound above only measures a walk home from a
    // fight before the muster.
    let home_delta = home_at as i64 - last_fight as i64;
    // The next wave follows the engine's `AttackFrequency` (3000 ticks). The launch rule is
    // `surplus * 100 / MaximalHomePointCrew + waited * 100 / AttackFrequency >= 101`
    // (AI-01-34, wave routine 0x00772AE0), where the surplus is the pool **at the launch**
    // above the home crew: production and the first wave's survivors join the pool between
    // waves, so the bound derives from the second wave's pool (measured at its launch), not
    // the first wave's. Since rtsjobs117 (bisected: the first merge that moves this test)
    // the pool grows 9 -> 10 before the second launch: spare 25 + waited 76 = 101 at a gap
    // of 2282 ticks, exactly the engine's threshold (the seat's own step is
    // `brain::military`, military.rs:690).
    let game = shell.game.as_deref().unwrap();
    let seat = game.computer().and_then(|c| c.seat(2)).expect("elf seat");
    let times: Vec<u64> = seat
        .brain
        .notes
        .iter()
        .filter(|(_, n)| n.starts_with("attack "))
        .map(|(t, _)| *t)
        .collect();
    let world = game.world_ref();
    let tail: Vec<String> = seat
        .brain
        .notes
        .iter()
        .rev()
        .take(12)
        .map(|(t, n)| format!("t{t} {n}"))
        .collect();
    let owned = |o: u16| world.figures().filter(|(_, f)| f.owner == o).count();
    let soldiers = world
        .figures()
        .filter(|(_, f)| f.owner == 2 && f.job.task == 11)
        .count();
    let builds: Vec<(u8, bool)> = world
        .rts
        .records
        .values()
        .filter(|r| r.owner == 2)
        .map(|r| (r.kind, r.is_complete()))
        .collect();
    assert!(
        times.len() >= 2,
        "a second wave followed the first within 20000 ticks: {times:?}; the seat's last notes \
         {tail:?}; its figures {} (soldiers {soldiers}); its buildings {builds:?}; tick {}",
        owned(2),
        world.tick
    );
    assert!(
        wave2_pool > 0,
        "the second wave's pool was never measured (first wave pool {wave_pool})"
    );
    assert_eq!(
        wave2_wave.len(),
        wave2_pool.saturating_sub(5).max(1),
        "the second wave is the pool of {wave2_pool} above the home crew of 5 (AI-01-36): \
         {wave2_wave:?}"
    );
    let spare = u64::from(wave2_pool.saturating_sub(5) as u16) * 100 / 20;
    let gap = times.get(1).copied().unwrap_or(0) - times.first().copied().unwrap_or(0);
    let waited = gap * 100 / 3_000;
    assert!(
        spare + waited >= 101,
        "the second wave left too soon after the first ({times:?}); the pool of {wave2_pool} \
         at its launch supplies {spare}% of AI-01-34's 101% and the wait {waited}%, so the \
         sum stays under 101"
    );
    println!(
        "wave of {} left t{left} for ({}, {}), fought ({fighting:?}, one hurt {hurt:?}, building \
         {target_hit:?}), ended t{ended}, last fight t{last_fight}, survivors home t{home_at} \
         (home minus last fight {home_delta:+}), waves at {times:?}",
        members.len(),
        target.x,
        target.y
    );
}

/// Whether a figure stands in the world: an owned figure that is neither dead nor waiting inside a
/// monument. A queued figure exists from the click with `RESERVED_ONLY` and cell (0, 0) until its
/// production brings it out (0x006BEC60 clears the flag); the figure pass skips it (FIG-JOB: owner
/// 0xFFFF or `RESERVED_ONLY` continues), the attack validator 0x005BE4D0 refuses it as attacker
/// and as target, and `sf_ai`'s `observe::live` leaves it out of a seat's army.
fn on_the_map(f: &sf_game::Figure) -> bool {
    !f.is_free()
        && !f.has_flag(
            sf_game::figure::figure_flags::DEAD | sf_game::figure::figure_flags::RESERVED_ONLY,
        )
}

/// The seat's **walking soldiers** (AI-02-31): the figures a wave's pool is made of - not the
/// avatar, not a civilian worker, not a figure bound to a building (a builder at its site, a
/// production worker at its bench) and not a tower's archer (job 142). Mirrors
/// `sf_ai::observe::Role` + `brain::military::walks` through the world.
fn walking_soldiers(world: &sf_game::World, owner: u16) -> Vec<u16> {
    let avatar = world.avatar_of(owner);
    let mut v: Vec<u16> = world
        .figures()
        .filter(|&(i, f)| {
            f.owner == owner
                && on_the_map(f)
                && Some(i) != avatar
                && (f.job.task == sf_game::heroes::KIND_HERO || !world.is_worker(i))
                && f.building == 0
                && f.job.id.0 != sf_game::JobId::WAR_TOWER_IDLE.0
        })
        .map(|(i, _)| i)
        .collect();
    v.sort_unstable();
    v
}

/// The seat's second and third tiers wait for `UNITS_BEFORE` soldiers (2, then 5) before their
/// plans go down (`economy::stage_open`), and an easier seat's units are paid for without keeping
/// goods for the next plan while its army is small (`army_small`). Both read
/// `Observation::soldiers`, which counts what the HUD counts: a tower's archer (job 142) and a
/// production worker at its bench (kinds 6/22/30, no civilians by `is_civilian` but no soldiers
/// either). AI-02-31 made the army and the wave read the **walking** soldiers only; this pins the
/// same meaning on the scout, the tier gates and the hero's friends (AI-02-33): the seat's scout
/// must be a walking soldier, and it must not be sent before the seat has three of them.
#[test]
fn the_free_games_scout_is_taken_from_walking_soldiers() {
    // Medium is the lowest difficulty whose seat scouts (`Params::scout`, 2 minutes in).
    let Some(mut shell) = free_game_shell_with("Coop_08_light", false, 1) else {
        return;
    };
    for t in 0..14_000u32 {
        shell.tick();
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let seat = game.computer().and_then(|c| c.seat(2)).expect("elf seat");
        let Some((scout, _)) = seat.brain.scout else {
            continue;
        };
        let walkers = walking_soldiers(world, 2);
        let f = world.figure(scout).expect("the scout");
        println!(
            "t{t}: scout figure {scout} kind {} job {} out of {} walking soldiers {:?}; \
             seat soldiers {:?}",
            f.job.task,
            f.job.id.0,
            walkers.len(),
            walkers,
            world
                .figures()
                .filter(|&(_, f)| f.owner == 2 && !sf_game::rts::is_civilian(f.job.task))
                .map(|(i, f)| (i, f.job.task, f.job.id.0, f.building))
                .collect::<Vec<_>>()
        );
        assert!(
            walkers.contains(&scout),
            "t{t}: the seat's scout is figure {scout} (kind {}, job {}), not a walking soldier: \
             {walkers:?}",
            f.job.task,
            f.job.id.0
        );
        assert!(
            walkers.len() >= 3,
            "t{t}: the seat sent its scout with {} walking soldiers - the count that opened the \
             gate held bystanders (a tower's archer, a production worker): {:?}",
            walkers.len(),
            walkers
        );
        return;
    }
    panic!("the seat never took a scout");
}

/// The free game's raid arm (AI-02-26): every difficulty forms the pool the script's first
/// scouts need (`MinimalHomePointCrew` 5 + `ScoutGroupSize` 2 = 7 walking soldiers), stamps the
/// engine's clock, and sends a first wave of `AttackGroupSize` (5) walking soldiers no earlier
/// than `AttackWaitTime` (6000 ticks) after it.
///
/// The live defect (pt-free6, build 91ddc1338, "Enemies - less"): the seat fielded 40 % of its
/// army cap (`Params::army_share`, AI-02-05), i.e. four soldiers of ten, and stopped there -
/// four idle rangers from t~4000 to t18100, 1870 wood in stock, no pool, no wave, ever. At
/// Medium the pool also read its marchers only, so a seat fielding exactly seven had six and its
/// clock never started. Both are fixed in `brain::economy` (the fielded army never below the
/// script's pool or its own first attack) and `brain::military` (the pool counts the scout).
#[test]
fn the_free_games_seat_reaches_the_scripts_pool_and_sends_its_first_wave() {
    // The script's numbers (AI-01-29/AI-01-34, AI-02-26).
    const POOL: usize = 5 + 2;
    // The MP ctor's values (AI-01-36, 0x00775AD0): the wait is 12000 and the wave is the pool above
    // the home crew of 5 (`AttackGroupSize` 0), not the log text's 6000 and a constant 5.
    const ATTACK_WAIT: u64 = 12_000;
    const HOME_CREW: usize = 5;
    for level in 0..4u8 {
        let Some(mut shell) = free_game_shell_with("Coop_08_light", false, i32::from(level)) else {
            return;
        };
        let mut pool: Option<u64> = None;
        let mut pool_soldiers = 0usize;
        let mut pool_army = 0u16;
        let mut wave: Option<(u64, Vec<u16>)> = None;
        let mut wave_pool = 0usize;
        let mut seen_notes = 0usize;
        for _ in 0..24_000u32 {
            shell.tick();
            let game = shell.game.as_deref().unwrap();
            let world = game.world_ref();
            let seat = game.computer().and_then(|c| c.seat(2)).expect("elf seat");
            if pool.is_none() {
                if let Some(t) = seat.brain.first_pool {
                    pool = Some(t);
                    pool_soldiers = walking_soldiers(world, 2).len();
                    pool_army = world.army_count(2, sf_game::rts::goods::side_of_race(3));
                }
            }
            if wave.is_none() {
                for (t, note) in seat.brain.notes.iter().skip(seen_notes) {
                    if note.starts_with("attack ") {
                        wave = Some((*t, seat.brain.wave.clone()));
                        // The members are still in the pool at the tick the wave is formed.
                        wave_pool = walking_soldiers(world, 2).len();
                    }
                }
                seen_notes = seen_notes.max(seat.brain.notes.len());
            }
            if pool.is_some() && wave.is_some() {
                break;
            }
        }
        let (pool_tick, wave_tick, members) = match (pool, wave) {
            (Some(p), Some((t, m))) => (p, t, m),
            (None, _) => panic!(
                "difficulty {level}: the seat never formed the pool of {POOL} walking soldiers \
                 (`MinimalHomePointCrew` 5 + `ScoutGroupSize` 2): its army is {} of an army cap \
                 of 10, its walkers {:?}",
                shell
                    .game
                    .as_deref()
                    .unwrap()
                    .world_ref()
                    .army_count(2, sf_game::rts::goods::side_of_race(3)),
                walking_soldiers(shell.game.as_deref().unwrap().world_ref(), 2)
            ),
            (Some(p), None) => panic!(
                "difficulty {level}: the pool formed at t{p} but no wave left within {} ticks (the \
                 script's `AttackWaitTime` is {ATTACK_WAIT})",
                24_000 - p
            ),
        };
        // 1. The pool is the script's own: seven walking soldiers, and the seat's army is at
        //    least that many (a difficulty's temperament may not field fewer).
        assert!(
            pool_soldiers >= POOL,
            "difficulty {level}: the pool's clock started at t{pool_tick} with {pool_soldiers} \
             walking soldiers (the script's pool is {POOL})"
        );
        assert!(
            pool_army >= POOL as u16,
            "difficulty {level}: t{pool_tick}: the army holds {pool_army} of the cap, the script's \
             pool is {POOL} soldiers"
        );
        assert!(
            pool_tick <= 9_000,
            "difficulty {level}: the pool formed at t{pool_tick} (the playtest watched 18000 \
             ticks of four idle rangers)"
        );
        // 2. The first wave waits the script's `AttackWaitTime` after the pool.
        assert!(
            wave_tick >= pool_tick + ATTACK_WAIT,
            "difficulty {level}: the first wave left at t{wave_tick}, {} ticks after the pool \
             (t{pool_tick}); the script's `AttackWaitTime` is {ATTACK_WAIT}",
            wave_tick - pool_tick
        );
        // 3. It is the pool above the home crew, walking soldiers (`AttackGroupSize` 0, AI-01-36).
        assert_eq!(
            members.len(),
            wave_pool.saturating_sub(HOME_CREW).max(1),
            "difficulty {level}: the wave at t{wave_tick} took {} members of a pool of \
             {wave_pool} (the pool above the home crew of {HOME_CREW}): {members:?}",
            members.len()
        );
        let world = shell.game.as_deref().unwrap().world_ref();
        let walkers = walking_soldiers(world, 2);
        for m in &members {
            assert!(
                walkers.contains(m),
                "difficulty {level}: the wave at t{wave_tick} takes figure {m}, not a walking \
                 soldier (walkers {walkers:?})"
            );
        }
        println!(
            "difficulty {level}: pool {pool_soldiers} soldiers at t{pool_tick} (army {pool_army} \
             of the cap), first wave at t{wave_tick} (+{}): {members:?}",
            wave_tick - pool_tick
        );
    }
}

/// F6-3 (lane inputfix-final): a right click on one of the elf seat's towers left the hero in job
/// 40 for 1100+ ticks while the tower kept its full life, and nobody retaliated (pt-free6). The
/// tower stands beside its owner's monument: the playtest's click missed the tower's footprint
/// (a tall model is drawn above it), and the RTS layer's stone click is a **radius of six cells
/// around the clicked ground cell** (`World::rts::monument_at`, RTS-01-34's own right-click
/// convenience), so the click became an attack on the STONE (job 8, target kind 3) three cells
/// from the tower. On Coop_08_light the tower b40 (268,256) and the elf stone 1466 (265,256) are
/// three cells apart, and b39 (265,259) is three from the same stone.
///
/// The engine picks the object under the cursor and the pick chooses the behaviour
/// (`CUiMouseBehaviourBuildingAttack`, INPUT-01-04: job 141, target kind 2), so a hostile building
/// under the pointer or under the clicked cell is this click's target before the stone's radius
/// (`Game::right_up`). Proof through the window's own event path (`Shell::event` -> `right_up`):
/// the model click on b40 orders the building, which then falls to the hero's blows, and a ground
/// click on b39's footprint (no model pixel) does the same.
#[test]
fn a_right_click_on_a_tower_beside_its_monument_attacks_the_tower() {
    let Some(mut shell) = free_game_shell("Coop_08_light", false) else {
        return;
    };
    for _ in 0..4_000 {
        shell.tick();
    }
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let hero = shell.game.as_deref().unwrap().hero();
    let player = shell
        .game
        .as_deref()
        .and_then(|g| g.hero_player())
        .expect("a player");
    let hero_cell = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .figure(hero)
        .expect("the hero")
        .cell;
    // The playtest's situation: an enemy building with a monument inside `monument_at`'s six
    // cells of its own footprint, so a click on its model that lands on the ground beside it is
    // inside the stone's radius.
    let (building, anchor, stone) = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        w.rts
            .records
            .iter()
            .filter(|(_, b)| b.owner == 2 && b.health > 0)
            .filter_map(|(i, b)| {
                let stone = w.rts.monument_at(b.cell).filter(|s| {
                    w.rts
                        .monuments
                        .get(s)
                        .is_some_and(|m| m.owner != player && m.power > 0)
                })?;
                Some((*i, b.cell, stone))
            })
            .min_by_key(|(_, c, _)| sf_game::buildings::engine_distance(*c, hero_cell))
            .expect("an enemy building beside its owner's monument")
    };
    let power_before = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .rts
        .monuments
        .get(&stone)
        .map(|m| m.power);
    // The hero beside the tower; the window's camera follows him on the next ticks, so the tower
    // is under the pointer.
    let spot = {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let from = w.figure(hero).expect("the hero").cell;
        w.building_access(building, from).expect("an access cell")
    };
    shell
        .game
        .as_deref_mut()
        .unwrap()
        .world_for_script()
        .teleport_player(player, spot);
    for _ in 0..3 {
        shell.tick();
    }
    // A pixel of the tower's drawn model whose plain ground pick is NOT on its footprint (the
    // tall model above its cells): the playtest's click.
    let mut model_pixel: Option<(f32, f32)> = None;
    let mut base_pixel: Option<(f32, f32)> = None;
    {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let _scan = game.pixel_scan_caches();
        let mut y = 0.0f32;
        while y < f32::from(u16::try_from(viewport.1).unwrap_or(1080)) {
            let mut x = 0.0f32;
            while x < f32::from(u16::try_from(viewport.0).unwrap_or(1920)) {
                let at = (x, y);
                if !game.picks_figure(at, viewport)
                    && game.building_under(at, viewport) == Some(building)
                {
                    if let Some(ground) = game.ground_cell_at(at, viewport) {
                        if w.building_at(ground).is_none() && model_pixel.is_none() {
                            model_pixel = Some(at);
                        }
                        if w.building_at(ground) == Some(building) && base_pixel.is_none() {
                            base_pixel = Some(at);
                        }
                    }
                }
                x += 4.0;
            }
            y += 4.0;
        }
    }
    let model_pixel = model_pixel.expect("the tower's model is on screen above bare ground");
    let base_pixel = base_pixel.expect("a pixel of the tower's own footprint is on screen");
    println!(
        "tower {building} at ({}, {}) with stone {stone} within six cells: model pixel \
         {model_pixel:?}, footprint pixel {base_pixel:?}",
        anchor.x, anchor.y
    );
    // A right prefix through the window's own event path: cursor, press, release, then the ticks
    // the order needs to reach the sim.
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
    // The same click on the tower's own ground CELL (no model pixel needed): the building, not
    // the stone. Both pixels are inside the stone's six cells, so both were the stone before the
    // fix.
    right_click(&mut shell, base_pixel);
    {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let h = w.figure(hero).expect("the hero");
        let order = if h.next_job.id == sf_game::JobId::WALK_TO_ATTACK_BUILDING {
            h.next_job
        } else {
            h.job
        };
        println!(
            "after the footprint click: hero job {} next {} target {:?}",
            h.job.id.0, h.next_job.id.0, order.target
        );
        assert_eq!(
            order.target.kind, 2,
            "a right click on the tower's ground cell orders the tower, not the stone {stone:?}"
        );
        assert_eq!(order.target.index, building);
    }
    // The model click (the playtest's) replaces that order: still the tower.
    right_click(&mut shell, model_pixel);
    {
        let game = shell.game.as_deref().unwrap();
        let w = game.world_ref();
        let h = w.figure(hero).expect("the hero");
        let order = if h.next_job.id == sf_game::JobId::WALK_TO_ATTACK_BUILDING {
            h.next_job
        } else {
            h.job
        };
        println!(
            "after the model click: hero job {} next {} target {:?}",
            h.job.id.0, h.next_job.id.0, order.target
        );
        assert_eq!(
            order.target.kind, 2,
            "the click orders an attack on the TOWER, not on the stone {stone:?} six cells away \
             (job {})",
            order.id.0
        );
        assert_eq!(order.target.index, building);
    }
    // ... and the tower falls to the blows the hero's damage implies.
    const FELL_TICKS: usize = 1_500;
    let mut fell_at = None;
    for tick in 0..FELL_TICKS {
        shell.tick();
        let gone = {
            let game = shell.game.as_deref().unwrap();
            game.world_ref()
                .rts
                .records
                .get(&building)
                .is_none_or(|b| b.health == 0)
        };
        if gone {
            fell_at = Some(tick);
            break;
        }
    }
    let fell_at = fell_at.unwrap_or_else(|| {
        let game = shell.game.as_deref().unwrap();
        let health = game
            .world_ref()
            .rts
            .records
            .get(&building)
            .map(|b| b.health);
        panic!("the tower still stands after {FELL_TICKS} ticks (health {health:?})")
    });
    println!("tower {building} fell {fell_at} ticks after the click");
    // The stone's power never dropped: the click was never an attack on it.
    {
        let game = shell.game.as_deref().unwrap();
        let power = game.world_ref().rts.monuments.get(&stone).map(|m| m.power);
        assert_eq!(power, power_before, "the stone {stone} was never struck");
    }
}

/// The map's creep clans, still: after the map's own script has turned them into the multiplayer
/// goals (7 / 8, `AiChangeGoal` in `RtsCoopSpawnSystem`), they are set to the goal None (9: the clan's trigger does nothing, 0x0076DC80).
///
/// Since AI-01-36 those goals are live (the engine's rule: the ctors, the `AiFreeGame.lua` table,
/// scouts with range 256 on a 512-cell map), so the creeps of a Coop map roam and fight whatever
/// they meet, the computer seat's builders and army included. The tests that use this helper pin
/// the seat's economy, its side, the avatar's answer to fire and the claim of a stone - not the
/// creeps' roaming - and counted units and buildings the creeps now disturb. The creeps' own
/// behaviour is pinned in `sf-game` (`freegame_goal_tests`).
pub(crate) fn quiet_creep_clans(shell: &mut Shell) {
    for _ in 0..600 {
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        let live: Vec<u8> = world
            .ai
            .clans
            .iter()
            .filter(|(_, c)| {
                matches!(
                    c.goal.kind,
                    sf_game::ai::GoalKind::AgressiveMp | sf_game::ai::GoalKind::DefensiveMp
                )
            })
            .map(|(id, _)| *id)
            .collect();
        // The spawn script changes the goals of clans 2..=14 in its first passes.
        if live.len() >= 13 {
            for id in live {
                world.ai_change_goal(id, 9);
            }
            return;
        }
        shell.tick();
    }
    panic!("the map's script never made the creep clans' multiplayer goals");
}

/// A free game's defeat announces itself once and the game runs on (FREEGAME-01-07, the engine's
/// `0x005862B0`): no statistics panel, no stopped world - the dead avatar follows the ordinary
/// player-death rule and comes back at its bind point, which in a free game is the seat's start
/// (FREEGAME-01-05, `0x00628630` -> `0x00630340`), with its life filled, and the defeat is not
/// announced again (the engine's flag latches until a new game start, `0x00599040`).
///
/// Until 2026-12-26 this test asserted that the human owns no bindstone. The first placement
/// hands the free bindstone on the start point to the player (0x00628320 -> `0xFF0`,
/// CAMPAIGN-01-16b), so the avatar's death alone is no defeat; the test gives the stone up first.
/// The rebirth then takes the stone's wait (CAMPAIGN-01-16c), not the bare heartbeat.
#[test]
fn a_lost_free_game_announces_itself_once_and_the_avatar_returns() {
    // Coop_08_light without its scripts: the human's side is the avatar and its start stone;
    // without the stone the avatar's death is the engine's defeat (no bindstone owned, no other
    // live figure; `0x0096780E`).
    let Some(mut shell) = free_game_shell_with("Coop_08_light", true, 0) else {
        return;
    };
    let (start, avatar, death_tick) = {
        {
            let world = shell.game.as_deref().unwrap().world_ref();
            let owner = play::HERO_OWNER;
            let own: Vec<u16> = world
                .figures()
                .filter(|(_, f)| f.owner == owner && !f.is_free())
                .map(|(i, _)| i)
                .collect();
            assert_eq!(
                own.len(),
                1,
                "the human's side is the avatar alone: {own:?}"
            );
            let stones: Vec<(u16, sf_game::Cell)> = world
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.owner == owner && m.is_bindstone())
                .map(|(id, m)| (*id, m.cell))
                .collect();
            assert_eq!(stones.len(), 1, "the human owns its start stone");
            assert_eq!(Some(stones[0].1), world.map_start);
            assert!(
                !freegame::defeated(world, owner),
                "the game starts undecided"
            );
            let world = shell.game.as_deref_mut().unwrap().world_for_script();
            assert!(world.release_monument(owner, stones[0].0));
        }
        assert_eq!(shell.phase(), Phase::InGame);
        let avatar = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .avatar_of(play::HERO_OWNER)
            .expect("the avatar");
        let start = shell
            .game
            .as_deref()
            .unwrap()
            .world_ref()
            .map_start
            .expect("the seat's start");
        // The death through the app's own damage path (the probe's `setup kill`).
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        world.deal_damage(0, avatar, 0x7FFF);
        (start, avatar, world.tick)
    };
    // The check speaks on the frame after the death: the message only, the game goes on.
    shell.tick();
    assert_eq!(
        shell.free_outcome(),
        Some(FreeOutcome::Lost),
        "the avatar's death is the defeat"
    );
    assert_eq!(
        shell.phase(),
        Phase::InGame,
        "a defeat opens no screen: the world runs on"
    );
    let defeat_text = shell
        .boot
        .as_ref()
        .map(|b| b.strings.get(0x1B92))
        .unwrap_or_default();
    {
        let game = shell.game.as_deref().unwrap();
        assert!(
            game.ui()
                .is_some_and(|ui| ui.notice_text() == Some(defeat_text.as_str())),
            "the engine's string 0x1B92 is on the HUD's notice line, got {:?}",
            game.ui().and_then(|ui| ui.notice_text())
        );
        assert!(
            game.world_ref().tick > death_tick,
            "the world ticked past the death: {} vs {death_tick}",
            game.world_ref().tick
        );
    }
    // The world keeps ticking (no stopped sim): forty more ticks advance it.
    let before = shell.game.as_deref().unwrap().tick();
    for _ in 0..40 {
        shell.tick();
    }
    let after = shell.game.as_deref().unwrap().tick();
    assert_eq!(after, before + 40, "the sim still runs after the defeat");
    assert_eq!(shell.phase(), Phase::InGame);
    assert_eq!(shell.free_outcome(), Some(FreeOutcome::Lost));
    // The engine's 0x1F94 heartbeat (200 ticks) closes the death screen and puts the avatar into
    // its bindstone, which lets it out 600 ticks after the death at full rune power: the same
    // figure again, life, mana and stamina filled, by its bind point (the seat's start).
    let stands_again = |shell: &mut Shell| {
        for _ in 0..1500 {
            shell.tick();
            let world = shell.game.as_deref().unwrap().world_ref();
            if world.figure(avatar).is_some_and(|f| {
                f.flags
                    & (sf_game::figure::figure_flags::DEAD
                        | sf_game::figure::figure_flags::RESERVED_ONLY)
                    == 0
            }) {
                return true;
            }
        }
        false
    };
    assert!(
        stands_again(&mut shell),
        "the bindstone lets the avatar out"
    );
    {
        let game = shell.game.as_deref().unwrap();
        let world = game.world_ref();
        let figure = world.figure(avatar).expect("the avatar figure");
        assert!(
            !figure.has_flag(sf_game::figure::figure_flags::DEAD),
            "the avatar came back by the heartbeat"
        );
        assert_eq!(
            figure.stats.life.current(),
            i32::from(figure.stats.life.max())
        );
        assert_eq!(
            figure.stats.mana.current(),
            i32::from(figure.stats.mana.max())
        );
        assert!(
            sf_game::buildings::engine_distance(figure.cell, start) <= 10,
            "it stands at its bind point (the seat's start {start:?}), not {:?}",
            figure.cell
        );
        assert!(game.post_mortem().is_none(), "the death screen is closed");
    }
    // A second death does not announce the defeat again, and the avatar returns once more: the
    // engine latches the flag and never re-runs the check in this game.
    {
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        world.deal_damage(0, avatar, 0x7FFF);
    }
    assert!(stands_again(&mut shell), "the avatar comes back again");
    assert_eq!(shell.free_outcome(), Some(FreeOutcome::Lost), "posted once");
    assert_eq!(shell.phase(), Phase::InGame);
    // Leaving the free game is the session end, and that is where the statistics panel is
    // (`0x00583660`'s free-game branch -> `0x00599B80`): the in-game menu's Main Menu.
    shell.leave_running_game();
    assert_eq!(shell.phase(), Phase::Statistics);
    assert!(shell.stats_ui.is_some(), "the statistics panel is built");
}
