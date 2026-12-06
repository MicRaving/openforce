// SPDX-License-Identifier: GPL-3.0-or-later
// The multiplayer free game's world build (brief P7 part B, MP-01-20b), headless through the
// app's own free-game panel and loader: two peers built from the same lobby data - one as owner
// 1, one as owner 2 - build the same world (equal `World::sync_hash`, also after ticks), each
// controls its own owner's avatar, and every human's avatar carries its per-owner state from its
// own hero card. And the single free game's world hash is pinned, so the multiplayer plumbing
// changes nothing for one player (the value was taken on the code before P7 part B).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::super::*;
use std::collections::BTreeMap;

fn shell() -> Option<Shell> {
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
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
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
    Some(shell)
}

fn step(shell: &mut Shell, ticks: u32) -> u64 {
    let game = shell.game.as_deref_mut().unwrap();
    for _ in 0..ticks {
        game.step_once();
    }
    game.world_ref().sync_hash()
}

/// The two humans' cards: owner 1 a created hero, owner 2 a predefined multiplayer hero.
fn cards() -> BTreeMap<u16, sf_net::hero::HeroCard> {
    let one = sf_net::hero::HeroCard::decode(&super::hero_blob(
        Some(&AvatarChoice::engine_start()),
        None,
        None,
    ))
    .unwrap();
    let mut two = one.clone();
    two.name = "Joiner".to_string();
    two.template = "pdm_03".to_string();
    BTreeMap::from([(1, one), (2, two)])
}

/// One peer of The_Pit with seats human, human, computer, computer and teams 1, 1, 2, 2. The
/// order-stagger switch is the host's (`MpStart::order_stagger`); `peer` builds the default one.
fn peer(me: u16) -> Option<Shell> {
    peer_with(me, false)
}

/// [`peer`] with the host's order-stagger switch (ours, PERF-01-STAGGER-18, owner 11-24).
fn peer_with(me: u16, order_stagger: bool) -> Option<Shell> {
    peer_built(me, order_stagger, 0)
}

/// [`peer_with`] with this player's `Game.AvatarAutoAttack` row set before the game starts (the
/// session rule, owner 2026-11-28).
fn peer_built(me: u16, order_stagger: bool, avatar_auto_attack: i32) -> Option<Shell> {
    peer_with_cards(me, order_stagger, avatar_auto_attack, cards())
}

/// [`peer_built`] with the lobby's hero cards given (NET-04's imported hero).
fn peer_with_cards(
    me: u16,
    order_stagger: bool,
    avatar_auto_attack: i32,
    heroes: BTreeMap<u16, sf_net::hero::HeroCard>,
) -> Option<Shell> {
    let mut shell = shell()?;
    shell
        .settings
        .set("Game", "AvatarAutoAttack", avatar_auto_attack);
    shell.free_game_network(sf_ui::freegame::NetMode::Lan);
    let mp = super::super::freegame::MpStart {
        me,
        owners: vec![1, 2, 0, 0],
        clans: vec![(1, 0), (2, 0), (3, 1), (4, 1)],
        heroes,
        order_stagger,
    };
    let setup = sf_ui::FreeGameSetup {
        levels: Vec::new(),
        map_stem: "The_Pit".to_string(),
        slots: vec![
            if me == 1 {
                sf_ui::SlotKind::Human
            } else {
                sf_ui::SlotKind::Remote { player: 1 }
            },
            if me == 2 {
                sf_ui::SlotKind::Human
            } else {
                sf_ui::SlotKind::Remote { player: 2 }
            },
            sf_ui::SlotKind::Computer,
            sf_ui::SlotKind::Computer,
        ],
        difficulty: 1,
        template: String::new(),
    };
    shell.start_free_game_with(setup, Some(mp));
    shell.load_game().unwrap();
    Some(shell)
}

/// A single free game on Coop_05_light with this player's `Game.AvatarAutoAttack` row set before
/// the game starts (the session rule's single-player half, owner 2026-11-28).
fn solo_with_avatar_row(avatar_auto_attack: i32) -> Option<Shell> {
    let mut shell = shell()?;
    shell
        .settings
        .set("Game", "AvatarAutoAttack", avatar_auto_attack);
    let setup = sf_ui::FreeGameSetup {
        levels: Vec::new(),
        map_stem: "Coop_05_light".to_string(),
        slots: vec![
            sf_ui::SlotKind::Human,
            sf_ui::SlotKind::Closed,
            sf_ui::SlotKind::Closed,
            sf_ui::SlotKind::Closed,
        ],
        difficulty: 1,
        template: String::new(),
    };
    shell.start_free_game_with(setup, None);
    shell.load_game().unwrap();
    Some(shell)
}

#[test]
fn two_peers_build_the_same_world_and_each_controls_its_own_owner() {
    let (Some(mut a), Some(mut b)) = (peer(1), peer(2)) else {
        return;
    };
    let (ga, gb) = (a.game.as_deref().unwrap(), b.game.as_deref().unwrap());
    let (wa, wb) = (ga.world_ref(), gb.world_ref());
    assert_eq!(
        wa.sync_report(),
        wb.sync_report(),
        "the built worlds differ"
    );
    assert_eq!(wa.figure(ga.hero()).map(|f| f.owner), Some(1));
    assert_eq!(wb.figure(gb.hero()).map(|f| f.owner), Some(2));
    // Every human's avatar, on every peer, with its per-owner state (not keyed to owner 1).
    for owner in [1u16, 2] {
        let avatar = wa.avatar_of(owner).expect("an avatar per human");
        assert!(wa.xp.hero(owner).is_some(), "owner {owner}: hero progress");
        assert!(wa.xp.abilities(owner).is_some(), "owner {owner}: abilities");
        assert!(
            wa.heroes.equipment.contains_key(&(owner, 0)),
            "owner {owner}: worn set"
        );
        assert!(
            wa.loot.inventory(owner).is_some(),
            "owner {owner}: the plan board's items"
        );
        let near = |seat: (u16, u16)| {
            sf_game::buildings::engine_distance(
                wa.figure(avatar).unwrap().cell,
                sf_game::Cell::new(seat.0, seat.1),
            ) <= 12
        };
        // The_Pit's seats 1 and 2 (the `0x35` first group): (64, 353) and (176, 443).
        assert!(near(if owner == 1 { (64, 353) } else { (176, 443) }));
    }
    // Owner 2 is the predefined multiplayer hero of its card, named by it.
    let two = wa.figure(wa.avatar_of(2).unwrap()).unwrap();
    let pdm = a
        .boot
        .as_ref()
        .unwrap()
        .catalogs
        .predefined
        .get("pdm_03")
        .unwrap();
    assert_eq!(two.level, pdm.choice.level.max(1));
    // The computers come after the humans, the teams from the lobby.
    assert!(wa.avatar_of(3).is_some() && wa.avatar_of(4).is_some());
    assert_eq!(
        wa.computer_seats().keys().copied().collect::<Vec<u16>>(),
        [3, 4],
        "the computer seats play (a versus map's platform row did not refuse them)"
    );
    assert_eq!(wa.clan_of(1), wa.clan_of(2));
    assert_ne!(wa.clan_of(1), wa.clan_of(3));
    assert_eq!(wa.clan_of(3), wa.clan_of(4));
    // Lockstep without commands: the worlds stay equal tick for tick.
    for _ in 0..40 {
        let (ha, hb) = (step(&mut a, 8), step(&mut b, 8));
        if ha != hb {
            let ra = a.game.as_deref().unwrap().world_ref().sync_report();
            let rb = b.game.as_deref().unwrap().world_ref().sync_report();
            panic!(
                "diverged by tick {}:\n  owner 1's peer {ra:?}\n  owner 2's peer {rb:?}",
                a.game.as_deref().unwrap().tick()
            );
        }
    }
}

/// NET-04 (FREEGAME-01-03): an imported hero joins a LAN game from its **character save**, not
/// from the card's summary. The card carries the level-43 `MicRaving~AUTOSAVE.sav` blob beside a
/// summary of level 1; every peer builds that avatar from the save - the level, the experience,
/// the worn items, the purse, the bag and the spell bar are the file's - for owner 2 (the
/// other-humans path, `add_other_humans`) as for owner 1 (the loader's own start), and the two
/// worlds agree at build and after ticks.
#[test]
fn an_imported_heroes_character_save_reaches_every_peer() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: no install");
        return;
    };
    let path = install
        .join("save")
        .join("CHAR")
        .join("MicRaving~AUTOSAVE.sav");
    if !path.is_file() {
        println!("skip: no character save at {}", path.display());
        return;
    }
    let carry = crate::saves::import_from_file(&path).expect("the character save parses");
    // The card's summary is what the sender's screen carried: level 1, default attributes. The
    // save's own sheet and experience must win on every peer.
    let mut summary = AvatarChoice::engine_start();
    summary.name = carry.choice.name.clone();
    summary.level = 1;
    let created = sf_net::hero::HeroCard::decode(&super::hero_blob(
        Some(&AvatarChoice::engine_start()),
        None,
        None,
    ))
    .unwrap();
    let imported =
        sf_net::hero::HeroCard::decode(&super::hero_blob(Some(&summary), None, Some(&path)))
            .unwrap();
    assert_eq!(
        imported.save.len(),
        std::fs::metadata(&path).unwrap().len() as usize,
        "the card carries the file byte for byte"
    );
    assert_eq!(imported.level, 1, "the summary alone is level 1");
    // Owner 2 imported: the other-humans path; then owner 1 imported: the loader's own start.
    for owner in [2u16, 1] {
        let heroes = if owner == 2 {
            BTreeMap::from([(1u16, created.clone()), (2u16, imported.clone())])
        } else {
            BTreeMap::from([(1u16, imported.clone()), (2u16, created.clone())])
        };
        let (Some(mut a), Some(mut b)) = (
            peer_with_cards(1, false, 0, heroes.clone()),
            peer_with_cards(2, false, 0, heroes),
        ) else {
            return;
        };
        for shell in [&a, &b] {
            assert_imported_hero(shell, owner, &carry);
        }
        let (wa, wb) = (
            a.game.as_deref().unwrap().world_ref().sync_report(),
            b.game.as_deref().unwrap().world_ref().sync_report(),
        );
        assert_eq!(wa, wb, "owner {owner}: both peers build it the same");
        for _ in 0..8 {
            assert_eq!(
                step(&mut a, 4),
                step(&mut b, 4),
                "owner {owner}: lockstep with an import"
            );
        }
    }
}

/// The imported hero of `owner` on `shell`'s world: the save's sheet, experience, worn set,
/// purse, bag and spell bar (NET-04).
fn assert_imported_hero(shell: &Shell, owner: u16, carry: &crate::saves::ImportedAvatar) {
    let world = shell.game.as_deref().unwrap().world_ref();
    let slot = world.avatar_of(owner).expect("the imported hero's avatar");
    let figure = world.figure(slot).unwrap();
    assert_eq!(figure.level, carry.choice.level, "the save's level");
    assert_ne!(figure.level, 1, "not the card summary's level");
    let progress = world.xp.hero(owner).expect("the hero record");
    assert_eq!(progress.level, carry.progress.level);
    assert_eq!(progress.xp, carry.progress.xp, "the save's experience");
    assert!(
        carry.progress.xp > 0,
        "the fixture save carries experience: {progress:?}"
    );
    for (slot, item) in &carry.worn {
        assert_eq!(
            figure.equipment.get(usize::from(*slot)),
            Some(item),
            "equipment slot {slot} is the save's"
        );
    }
    assert_eq!(world.loot.copper(owner), carry.copper, "the save's purse");
    let bag = world.loot.inventory(owner).expect("the save's bag");
    for wanted in &carry.bag.entries {
        assert!(
            bag.entries
                .iter()
                .any(|e| e.page == wanted.page && e.slot == wanted.slot && e.item == wanted.item),
            "the save's bag entry {wanted:?} is in the bag"
        );
    }
    assert!(
        world.has_spell_memory(owner, 0),
        "the save's spell bar is the imported one"
    );
    assert!(world.xp.abilities(owner).is_some(), "an ability record");
}

/// The host's order-stagger switch is every peer's (ours, PERF-01-STAGGER-18, owner 11-24): the
/// lobby's setup carries it, the host and the joiner build their worlds with it (the joiner's own
/// settings row stays off), and the two worlds agree at build and hash for tick - the lockstep
/// the option must not break.
#[test]
fn every_peer_plays_the_hosts_order_stagger() {
    let (Some(mut host), Some(mut joiner)) = (peer_with(1, true), peer_with(2, true)) else {
        return;
    };
    assert_eq!(
        joiner.settings.int("Game", "OrderStagger", 0),
        0,
        "the joiner's own row is off"
    );
    assert!(
        host.game.as_deref().unwrap().world_ref().order_stagger(),
        "the host's world has the option on"
    );
    assert!(
        joiner.game.as_deref().unwrap().world_ref().order_stagger(),
        "the joiner plays the host's value, not its own row"
    );
    // A peer's own row cannot move the session: an options accept on the joiner (its row is off)
    // leaves the host's value alone.
    let mut own = joiner.settings.clone();
    own.set("Game", "OrderStagger", 0);
    joiner
        .game
        .as_deref_mut()
        .unwrap()
        .apply_settings(&own, &sf_game::Rules::default());
    assert!(
        joiner.game.as_deref().unwrap().world_ref().order_stagger(),
        "the joiner's own row turned the host's value off"
    );
    assert_eq!(
        host.game.as_deref().unwrap().world_ref().sync_report(),
        joiner.game.as_deref().unwrap().world_ref().sync_report(),
        "the two windows' worlds differ"
    );
    for _ in 0..20 {
        let (ha, hb) = (step(&mut host, 8), step(&mut joiner, 8));
        assert_eq!(
            ha,
            hb,
            "the session with the option on desynced at tick {}",
            host.game.as_deref().unwrap().tick()
        );
    }
}

/// The owner's rule (2026-11-28): a networked session plays the avatar's auto-attack OFF whatever
/// the player's row says - the avatar's answer to ranged fire is hashed world state, so a session
/// must not differ by a peer's row - while a single game keeps the player's row. The hero's byte
/// is not the avatar's.
#[test]
fn a_session_pins_the_avatars_auto_attack_off_and_a_solo_game_keeps_the_row() {
    let (Some(mut host), Some(mut joiner)) = (peer_built(1, false, 1), peer_built(2, false, 1))
    else {
        return;
    };
    for shell in [&host, &joiner] {
        assert_eq!(
            shell.settings.int("Game", "AvatarAutoAttack", 0),
            1,
            "the player's row asked for it on"
        );
        let game = shell.game.as_deref().unwrap();
        assert!(game.in_session(), "the game is one peer of a session");
        let world = game.world_ref();
        assert_eq!(
            world.auto_attack.avatar, 0,
            "the session plays the avatar's auto-attack off, not the row's"
        );
        assert!(
            !world.avatar_chase,
            "and the chase our rule ties to that byte is off too"
        );
        assert_eq!(
            world.auto_attack.hero, 2,
            "the hero's byte stays the player's (default 2)"
        );
    }
    assert_eq!(
        host.game.as_deref().unwrap().world_ref().sync_report(),
        joiner.game.as_deref().unwrap().world_ref().sync_report(),
        "the two peers' worlds differ on the setting"
    );
    for _ in 0..20 {
        assert_eq!(
            step(&mut host, 8),
            step(&mut joiner, 8),
            "the session with the row on desynced at tick {}",
            host.game.as_deref().unwrap().tick()
        );
    }
    // A single game keeps the player's row: the avatar answers, and it chases.
    let Some(solo) = solo_with_avatar_row(1) else {
        return;
    };
    let game = solo.game.as_deref().unwrap();
    assert!(!game.in_session(), "a single game is no session");
    let world = game.world_ref();
    assert_eq!(
        world.auto_attack.avatar, 1,
        "a single game keeps the player's auto-attack row"
    );
    assert!(
        world.avatar_chase,
        "and the chase our rule gives a solo avatar"
    );
    assert_eq!(world.auto_attack.hero, 2, "the hero's byte is the row's");
}

/// What a checkpoint is (MP-01-21): the host's save of the two-human world, written through the
/// shell's own save and carried with the hero cards, loads on every peer as the same world
/// whichever owner the window controls (equal `sync_report`, equal again after 200 ticks), each
/// window controls its own owner's avatar, and every human has its own records after the load
/// (the retail save holds owner 1's only; the others are rebuilt from the cards).
#[test]
fn every_peer_loads_the_checkpoint_as_the_same_world() {
    let Some(mut a) = peer(1) else {
        return;
    };
    step(&mut a, 120);
    let game = a.game.as_deref().unwrap();
    let live = game.world_ref().sync_report();
    let (bytes, warnings) = a.save_bytes(game, "MPCHECKPOINT").unwrap();
    println!(
        "checkpoint: {} bytes at tick {}, warnings {warnings:?}",
        bytes.len(),
        live.tick
    );
    // The container round trips: the save byte for byte, the cards by owner.
    let packed = crate::play::mp::pack_checkpoint(&bytes, &cards());
    let (save, got_cards) = crate::play::mp::unpack_checkpoint(&packed).unwrap();
    assert_eq!(save, bytes.as_slice());
    assert_eq!(got_cards.keys().copied().collect::<Vec<_>>(), [1, 2]);
    let dir = std::env::temp_dir().join(format!("of-mp-checkpoint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Test~MPRESUME.sav");
    std::fs::write(&path, save).unwrap();
    a.mp_cards = got_cards;
    let mut loaded = Vec::new();
    for me in [1u16, 2] {
        a.mp_resume_me = Some(me);
        let built = a.build_game(Some(&path)).unwrap();
        let world = built.game.world_ref();
        assert_eq!(world.tick, live.tick);
        assert_eq!(
            world.figure(built.game.hero()).map(|f| f.owner),
            Some(me),
            "the loaded game controls the owner it was told"
        );
        for owner in [1u16, 2] {
            assert!(
                world.xp.hero(owner).is_some(),
                "owner {owner}: hero progress"
            );
            assert!(
                world.xp.abilities(owner).is_some(),
                "owner {owner}: abilities"
            );
            assert!(
                world.loot.inventory(owner).is_some(),
                "owner {owner}: items"
            );
            assert!(world.avatar_of(owner).is_some(), "owner {owner}: avatar");
        }
        let parts: Vec<&str> = live
            .differing(&world.sync_report())
            .iter()
            .filter(|s| **s != sf_game::sync::Subsystem::Outputs)
            .map(|s| s.name())
            .collect();
        println!("loaded as owner {me}: parts that differ from the live world: {parts:?}");
        loaded.push(built);
    }
    a.mp_resume_me = None;
    let mut two = loaded.pop().unwrap();
    let mut one = loaded.pop().unwrap();
    assert_eq!(
        one.game.world_ref().sync_report(),
        two.game.world_ref().sync_report(),
        "the two windows' loaded worlds differ"
    );
    for _ in 0..25 {
        for _ in 0..8 {
            one.game.step_once();
            two.game.step_once();
        }
        assert_eq!(
            one.game.world_ref().sync_hash(),
            two.game.world_ref().sync_hash(),
            "diverged at tick {}",
            one.game.tick()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A checkpoint that fails to load leaves no session to resume (mpresume26): the shell's
/// `mp_resume_me` (the hero/camera path), `mp_cards` and `mp_attach` (the socket `install_game`
/// hands to the next game) are cleared with the bytes, and the next start is an ordinary game -
/// before the fix the next load took the checkpoint's path and the old session was attached.
#[test]
fn a_failed_checkpoint_load_drops_the_session_resume() {
    let Some(mut a) = peer(1) else {
        return;
    };
    step(&mut a, 8);
    // The session the failed load would have attached: its parts, as `mp_update` takes them
    // (a socket of this test's own, the two humans and their cards).
    let link = sf_net::udp::UdpLink::bind("127.0.0.1:0".parse().unwrap()).expect("a socket");
    let parts = crate::play::mp::MpParts {
        link,
        me: 1,
        players: vec![1, 2],
        names: std::collections::BTreeMap::new(),
        alliances: std::collections::BTreeMap::new(),
        cards: cards(),
        host: None,
        guard: None,
        child: None,
        child_exit: None,
        go_pending: std::collections::BTreeSet::new(),
        rejoins: 0,
    };
    let dir = std::env::temp_dir().join(format!("of-mp-failed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Test~MPRESUME.sav");
    std::fs::write(&path, b"this is not a save").unwrap();
    a.mp_resume_me = Some(1);
    a.mp_cards = cards();
    a.mp_attach = Some(super::MpAttach {
        parts,
        epoch: 1,
        file: path.clone(),
    });
    a.options.load = Some(path.clone());
    let failed = a.load_game();
    assert!(failed.is_err(), "a broken checkpoint must not load");
    let failed = failed.err().unwrap();
    a.loading_failed(&failed);
    assert!(
        a.mp_resume_me.is_none(),
        "the session's hero/camera path survived the failed load"
    );
    assert!(a.mp_attach.is_none(), "the old session stayed attached");
    assert!(
        a.mp_cards.is_empty(),
        "the checkpoint's hero cards survived"
    );
    assert!(
        a.options.load.is_none(),
        "the shell would try the broken checkpoint again"
    );
    assert!(!path.exists(), "the checkpoint bytes were left behind");
    // The next start is a single free game and runs no session.
    let setup = sf_ui::FreeGameSetup {
        levels: Vec::new(),
        map_stem: "Coop_05_light".to_string(),
        slots: vec![
            sf_ui::SlotKind::Human,
            sf_ui::SlotKind::Closed,
            sf_ui::SlotKind::Closed,
            sf_ui::SlotKind::Closed,
        ],
        difficulty: 1,
        template: String::new(),
    };
    a.start_free_game_with(setup, None);
    a.load_game().expect("a single game still starts");
    assert!(
        !a.mp_session_running(),
        "the failed checkpoint's session was attached to a single game"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// MP-01-30 (MP-01-21, CAM-01-10): a checkpoint is the host's save, so its camera block
/// is the host's view - and the view is per window (MP-01-20a). A peer that loads the checkpoint
/// keeps its own view: the default one on its own avatar, not the host's target. Before this rule
/// every peer's window took the host's block, so `mp_saveload`'s joiner came up on the host's area
/// behind its own fog and its next order was off screen.
#[test]
fn a_checkpoint_load_leaves_each_window_on_its_own_avatar() {
    let Some(mut a) = peer(1) else {
        return;
    };
    step(&mut a, 40);
    // The host looks somewhere else before it saves, so the save's block is not the default.
    let host_view = sf_gamesave::camera::CameraSave::Standard {
        target: [123.5, 456.25, 0.0],
        yaw: 1.2,
        roll: 0.0,
        step: 3,
    };
    a.game.as_deref_mut().unwrap().restore_camera(&host_view);
    let (bytes, _warnings) = {
        let game = a.game.as_deref().unwrap();
        a.save_bytes(game, "MPCHECKPOINT").unwrap()
    };
    let packed = crate::play::mp::pack_checkpoint(&bytes, &cards());
    let (save, got_cards) = crate::play::mp::unpack_checkpoint(&packed).unwrap();
    let dir = std::env::temp_dir().join(format!("of-mp-camera-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Test~MPRESUME.sav");
    std::fs::write(&path, save).unwrap();
    a.mp_cards = got_cards;
    for me in [1u16, 2] {
        a.mp_resume_me = Some(me);
        let built = a.build_game(Some(&path)).unwrap();
        let game = &built.game;
        let hero = game
            .world_ref()
            .figure(game.hero())
            .expect("the window's avatar");
        let side = sf_render::std_camera::CELL_SIZE;
        assert_eq!(
            game.camera_save(),
            sf_gamesave::camera::CameraSave::Standard {
                target: [
                    f32::from(hero.cell.x) * side,
                    f32::from(hero.cell.y) * side,
                    0.0
                ],
                yaw: 0.0,
                roll: 0.0,
                step: 2,
            },
            "owner {me}: the checkpoint load took the host's view instead of this window's own"
        );
    }
    a.mp_resume_me = None;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A single game's saves are what they were: the quicksave and the menu's save write the `.sav`
/// and **no** `.mp` sidecar (`write_mp_sidecar` writes only for a running session), and a load
/// with no session takes the single-game path (MP-01-21).
#[test]
fn a_single_games_saves_write_no_multiplayer_sidecar() {
    let Some(mut shell) = shell() else {
        return;
    };
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem("Coop_05_light"));
    use sf_ui::freegame::Combo;
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    let dir = std::env::temp_dir().join(format!("of-single-nosidecar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    shell.options.save_dir = Some(dir.clone());
    shell.start_free_game(setup);
    shell.load_game().unwrap();
    assert!(!shell.mp_session_running(), "a single game has no session");
    let quick = shell.quicksave().expect("the quicksave is written");
    let menu = shell
        .save_with_label("MENU")
        .expect("the menu save is written");
    assert!(quick.is_file() && menu.is_file());
    assert!(!Shell::mp_sidecar_path(&quick).exists());
    assert!(!Shell::mp_sidecar_path(&menu).exists());
    let stray: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "mp"))
        .collect();
    assert!(stray.is_empty(), "sidecars written: {stray:?}");
    // The quickload is the single-game load, which replaces the game and keeps no session.
    shell.quickload().expect("the quicksave loads");
    assert!(!shell.mp_session_running());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The single free game is unchanged: Coop_05_light, a created hero, one computer seat, 320
/// ticks. Pinned from the code before P7 part B (`mp-v1` f254e040e).
#[test]
fn a_single_free_games_world_hash_is_unchanged() {
    let Some(mut shell) = shell() else {
        return;
    };
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem("Coop_05_light"));
    use sf_ui::freegame::Combo;
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    shell.start_free_game(setup);
    shell.load_game().unwrap();
    let built = shell.game.as_deref().unwrap().world_ref().sync_hash();
    let after = step(&mut shell, 320);
    println!("single free game: built {built:016x}, after 320 ticks {after:016x}");
    // The per-subsystem hashes, so a re-pin names what moved (the lane's note below).
    for (subsystem, hash) in shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .sync_report()
        .parts()
    {
        println!("  {subsystem:?}: {hash:016x}");
    }
    // The claim records the opener's own AI made (RTS-01-109): a claim by 0x006B9D30 spawns the
    // open-ended kind-21 record, and the world's effects are hashed, so a run with a claim moves
    // the Effects part. Printed so a re-pin can name it.
    let claims: Vec<(u64, u64)> = shell
        .game
        .as_deref()
        .unwrap()
        .world_ref()
        .visual_effects
        .iter()
        .filter(|(_, r)| r.kind == sf_game::effects::kind::MONUMENT_CLAIMED)
        .map(|(_, r)| (r.start, u64::from(r.length)))
        .collect();
    println!("claim records (start tick, length): {claims:?}");
    assert_eq!(format!("{built:016x}/{after:016x}"), SINGLE_PIN);
}

/// `built/after-320` of [`a_single_free_games_world_hash_is_unchanged`] before P7 part B.
///
/// Re-pinned on main 4826e951c+ (was `93304b3ea10ffb90/a302da75dcb20399`, taken on the mp-v1
/// branch at 1e4386a64 before it merged main). Bisected: the pin held at 1e4386a64 and broke
/// at the merge of main 132223e4e (5177dbddf), whose main-side commits (rtsfix13, workpos13,
/// gatefix, ...) changed the single-player sim by their own cited rules. Against that main
/// (132223e4e) the MP branch alone moves only the `players` subsystem part - MP-02-01 hashes
/// `World::player_clans` there - every other subsystem hash is identical after 320 ticks, so
/// no single-player rule changed. Seatwave13 (d3eb28826) and widgets-pregame did not move it.
///
/// Re-pinned on main 9bd71d959 (was `105591b2adf7b686/fd3f322ebb68614d`, taken at a5a8147b1).
/// Bisected with this test as the predicate over `a5a8147b1..f99ed5379`: the pin holds through
/// `fd8f48565` and first breaks at `02b78f073` (plans15, O5-16/UI-01-182) - a plan a script gives
/// takes its own page's lowest free slot (the engine's add, 0x0064F1C0); the free game's starter
/// kit puts each held plan at the kit's slot, so the hashed `Loot` state moves by that cited rule.
/// The rest of the range gives `f522bf7f353e86e4/28069a995cd008e4` (measured at 0fb1adc62,
/// 4137112ca and a18520899).
///
/// stagger17 (`0612c273f`, PERF-01-STAGGER-18) made group-order staggering the default, which
/// hashed `World::plan_queue` into this test's world and gave
/// `4cf200dd44bde3b3/b0521b798565b3ca`. stagger19 (owner 11-24) turned that back into an option,
/// off by default: a default world writes no queue bytes into its hash, and this test measures the
/// pre-stagger17 value again - `f522bf7f353e86e4/28069a995cd008e4`, exactly the base commit's
/// value named above (docs/spec/PERF-01.md PERF-01-STAGGER-18). The option-on value stays the
/// stagger17 one. workers19 (owner 11-24, UI-01-183 / RTS-01-103) gave a plain worker its race's
/// hand tool (tool 1) when it is made, leaves a trade or finishes a build, as the original's
/// 0x006FD767 does: the starter workers now carry an equipped item, so the built world is the same
/// and the world after 320 ticks hashes `17fcd06e4c2001d7` (bisected to `d8c8673cb` alone; the
/// lane's later commits leave it unchanged).
///
/// vfx12 (`polish12/vfx12`, EFFECT-02-08) gave every produced worker and army unit the engine's
/// kind-8 appearing record (0x006BEC60, 20 ticks) in `monument_pass`: the records are hashed
/// (`Subsystem::Effects`, sync.rs:645, `h_debug(&self.visual_effects)`), and the free game's
/// computer seat has released a worker inside 320 ticks, so the after-320 value moves to
/// `0db1690f7d0dbbb6`. The built value is unchanged (`f522bf7f353e86e4`: the load state holds no
/// records), and no other sim state is touched - the lane's other sim edit (the mindbreaker's
/// kind-32 record at completion, EFFECT-02-10) needs a finished building of kind 0x67, which this
/// opener does not build. Visual-only re-pin.
///
/// Round 23 (chase23, COMBAT-01-40 item 6): the production release no longer writes the figure's
/// base point, so the after-320 value moved to `6f5e36fb48349b9f`. Measured per tick and per
/// subsystem: the `figures` part first differs at **t157** for exactly one figure, slot **141**
/// (owner 2, the seat's produced **worker**, kind 2, job 38 walking at (120,427)): its
/// `destination` was (120,427) - the release cell standing in for the base point - and is now
/// (0,0). No other figure and no other subsystem differs in the 320 ticks; the built value is
/// unchanged (`f522bf7f353e86e4`). The moved state is the rule the spec asks for: a produced
/// figure that has not fought has no base point (0x006FA35B marks one at its first fight).
///
/// Round 23 (rts-p1-23, RTS-01-10/-41) then gave every map building the level of its chunk-0x0B
/// record and the life that level gives: Coop_05_light's 18 starting buildings stand at level 6
/// (HealthFactor 234) with `life_max = LifePoints * 234 / 100`, where they stood at level 1 with
/// the row's life. The map add also sets the life and its current maximum to that scaled
/// `life_max` (0x006D6A80's unpaid branch), not `life_max + 1`. `World::rts.records` is hashed,
/// so the built value moves too. A re-pin for a cited rule change (0x006DA6E0 -> 0x006D6A80 ->
/// 0x006DABB0), not a refactor.
///
/// Measured on `main` after both merges (the lane's own base predates chase23, so its after-320
/// value `fd1f392584036fbf` lacks the base-point change): `f2b55315147316f3/ae6fcc161f1b0659`.
///
/// claim25 (round 25, SIM-09/RTS-01-109) gave every monument claim the engine's own record
/// (0x006B9D30 -> 0x006DC880 with 0x15, open-ended), which the `effects` part hashes. The
/// opener's computer seat claims its race stone with its hero (AI-01-05), so the after-320 value
/// moves to `46234607e5c459b2` while the built value is unchanged (`f2b55315147316f3`: the load
/// state holds no record). The test prints the claim records it finds, so the cause stays
/// visible; no other sim state is touched (the guard and the attack slot only read figures).
///
/// aisync25 (round 25, MP-01-24 / AI-01-60..64) took the strategy AI out of the
/// `players` part's opaque `Debug` blob and gave it its own `ai` part, hand-walked in the
/// engine's order (the AI main's sum 0x006CD500: first-trigger word, per clan node the race byte
/// and the goal's checksum; the goal's groups and their activities, the scout's 16 x 16 visit
/// grid and the lookout's watch among them). Only the hash input changed - no sim rule is
/// touched, and `World::state_hash` (the captures' digest) is unchanged - so both values move
/// with the stream: `26e9f7b7f8d04906/d24da544011fce98`.
///
/// netproof25 (round 25, NET-03) gave the fog its LAN decay mode (`0x0089A3B1`, FOG-01): the
/// hashed `visibility` part gains `Visibility::lan` and each seat's `FogOfWar::lan`, and the
/// per-cell decay timer start is the field's. The **built** value moves too
/// (`f2b55315147316f3` -> `74550d0c2b938f47`, `46234607e5c459b2` -> `c113a28ba81fb9b6`): the
/// built world runs no tick, so the change is the hash stream's extra words and not a tick's
/// result - no single-player rule changed (the single game keeps `lan = false`, the timer
/// `0x96`; `a_lan_game_fades_a_cell_after_thirty_periods` pins that in `sf-game`).
/// Both together (the merge of aisync25 and netproof25): `8c1619c9d8d50a74/a91a4901ffa35b28`.
///
/// fight25 (round 25, FIG-JOB-56/RTS-01-118): the battle changes of that lane reach the free game's
/// figures within 320 ticks - a fight's cycle end now re-picks through the check's own score
/// (`World::repick_at_cycle_end`, 0x0075C5C1 -> 0x0075BB20) instead of the retired retarget scan
/// 0x0075EDA1, a failed chase idles instead of switching on the failure tick (0x007693A0 ->
/// 0x006DF980), and the "hunts me" candidate arm (0x0075C5C1's last collection) no longer costs 0
/// while the figure already holds a target. The computer seat's opener and the map's own fights
/// therefore land on different jobs, cells and RNG draws: the after-320 value moves to
/// `31244fc379f58a55` while the built value stays `f2b55315147316f3` (the load state has no fight).
/// All three together (aisync25, netproof25 and fight25, measured on main after the merge):
/// `8c1619c9d8d50a74/7a85b1a9db860287` (the built value is netproof25's; the after-320 value moves with fight25).
///
/// herospell29 (round 29, SPELL-01-52): the start's character-sheet sync now runs, so the free
/// game's created hero has its heavy-combat level-1 art (item 3207, spell 1584) in the book and
/// the memory at build time. Measured per subsystem on this branch, with the sync call off and
/// on: **only `Subsystem::Spells` moves** (`f554f7b21ebc4534` -> `468dd66158ab957b`; the other 16
/// parts are identical), as `handlers::Handlers::sync_hash` hashes the spell books. The after-320
/// part is the same world run on with that hero's art on its bar. Both values therefore move
/// together: built `681e00d741235dd1`, after 320 ticks `071f3bb3c5ad04bf`.
const SINGLE_PIN: &str = "681e00d741235dd1/071f3bb3c5ad04bf";
