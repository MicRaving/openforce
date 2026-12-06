// SPDX-License-Identifier: GPL-3.0-or-later
//! Iron Fields' opening, headless on the Gold install (`SF2-WORLD-NEWGAME-TUTORIAL`,
//! `SF2-SCRIPT-CMD-CUTSCENESAYTIME`): a new Shadow Wars game from [`CampaignGame::start`], 120 s
//! of game time (1,200 steps). The numbers here are the ones the M3 smoke scenario is written
//! against.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::cutscene::SpeechKind;
use sf2_game::{Command, CutsceneEvent, EntityClass, QuestState, DEFAULT_PLAYER};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_save::campaign::{CampaignGame, Files, Tutorial};
use sf2_script::Arg;

const AVATAR: &str = "pl_HumanAvatar";
const SEED: u64 = 0x5F32_0001;

fn new_game(tutorial: Tutorial) -> Option<CampaignGame> {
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
    Some(
        CampaignGame::start_with(Campaign::ShadowWars, stack, files, SEED, None, tutorial)
            .expect("a new campaign"),
    )
}

fn figures(game: &CampaignGame) -> usize {
    game.game()
        .world()
        .entities()
        .iter()
        .filter(|e| e.alive && e.class == EntityClass::Figure)
        .count()
}

fn fired(game: &CampaignGame) -> usize {
    game.host().main.borrow().fired_transitions.len()
}

/// What a run of the opening showed.
#[derive(Debug, Default)]
struct Opening {
    at_load: usize,
    after_5s: usize,
    fired_5s: usize,
    vanished: usize,
    /// `(step, active)` whenever the cutscene latch changes.
    cutscene: Vec<(u32, bool)>,
    /// `(step, kind, speaker, text tag)`.
    lines: Vec<(u32, SpeechKind, String, String)>,
}

fn run(game: &mut CampaignGame, steps: u32) -> Opening {
    let mut out = Opening {
        at_load: figures(game),
        ..Opening::default()
    };
    let mut active = false;
    for step in 1..=steps {
        assert!(game.step().expect("a step").is_none(), "no travel");
        let cutscenes = game.game().world().cutscenes();
        if cutscenes.active().is_some() != active {
            active = !active;
            out.cutscene.push((step, active));
        }
        for line in &cutscenes.lines()[out.lines.len()..] {
            out.lines
                .push((step, line.kind, line.speaker.clone(), line.text_tag.clone()));
        }
        if step == 50 {
            out.after_5s = figures(game);
            out.fired_5s = fired(game);
        }
    }
    out.vanished = game.game().vanished();
    out
}

#[test]
fn p301_opening() {
    let Some(mut game) = new_game(Tutorial::Full) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    let opening = run(&mut game, 1_200);
    println!("{opening:#?}");
    println!(
        "end: figures {} fired {} unmodelled {:#?}",
        figures(&game),
        fired(&game),
        game.game().unmodelled()
    );

    // The figures the map places, less the ones the opening scripts vanish in the first step
    // (cutscene doubles and later waves, all by `FigureVanish`).
    assert_eq!(opening.at_load, 501);
    assert_eq!(opening.vanished, 326);
    assert_eq!(opening.after_5s, 175);
    assert_eq!(opening.fired_5s, 494);

    // The session start's flags lead the platform script into its tutorial state at once.
    let quests = game.game().world().quests();
    for quest in ["Prolog", "Chapter1ComingHome", "IronFieldsPart1Lya"] {
        assert!(
            quests.matches(DEFAULT_PLAYER, quest, QuestState::ACTIVE),
            "{quest}"
        );
    }

    // Two outcries at once, then the intro cutscene starts, speaks seven lines and ends by
    // itself: nothing needs the player.
    assert_eq!(opening.cutscene, [(14, true), (430, false)]);
    let first = &opening.lines[0];
    assert_eq!((first.0, first.1), (2, SpeechKind::OutCry));
    let spoken: Vec<(u32, &str)> = opening
        .lines
        .iter()
        .filter(|l| l.1 == SpeechKind::CutSceneSay)
        .map(|l| (l.0, l.2.as_str()))
        .collect();
    assert_eq!(
        spoken,
        [
            (113, "Bor"),
            (149, AVATAR),
            (160, "Bor"),
            (190, AVATAR),
            (239, "Bor"),
            (341, "Bor"),
            (393, "Bor"),
        ]
    );

    // The avatar is still the player's: the cutscene moved it, and afterwards it takes orders.
    let avatar = game
        .game()
        .world()
        .living_tagged(AVATAR)
        .next()
        .cloned()
        .expect("the avatar lives");
    assert_eq!(avatar.owner.as_deref(), Some(DEFAULT_PLAYER));
    assert!(
        game.game().staging().talking.is_empty(),
        "the talk job ended"
    );
    assert!(game.game().staging().render_only.is_empty());
    let target = [avatar.position[0] + 8.0, avatar.position[2]];
    game.game_mut().world_mut().push_command(Command::Goto {
        entity: avatar.id,
        target,
    });
    run(&mut game, 60);
    let moved = game.game().world().entity(avatar.id).unwrap().position;
    let distance = (moved[0] - avatar.position[0]).hypot(moved[2] - avatar.position[2]);
    println!("avatar walked {distance} in 6 s");
    assert!(distance > 5.0, "{distance}");

    // Nothing the opening asks is unmodelled any more: the tutorial's screen block
    // (`SF2-WORLD-TUTORIAL`) answers its five classes (`sf2tutstate`).
    let left: BTreeMap<&str, u64> = game
        .game()
        .unmodelled()
        .iter()
        .map(|(k, v)| (k.as_str(), *v))
        .collect();
    let names: Vec<&str> = left.keys().copied().collect();
    assert!(
        names.is_empty(),
        "the opening still asks unmodelled classes: {names:?}"
    );
}

#[test]
fn p301_hands_the_tutorial_headquarter_over_by_its_kit() {
    let Some(mut game) = new_game(Tutorial::Full) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let headquarter = game
        .game()
        .world()
        .entities()
        .iter()
        .find(|entity| {
            entity.class == EntityClass::Building
                && entity.kind == 131
                && (entity.position[0] - 516.0).abs() < 2.0
                && (entity.position[2] - 420.0).abs() < 2.0
        })
        .map(|entity| entity.id)
        .expect("the tutorial headquarter stands at (516, 420)");
    assert_eq!(
        game.game().world().entity(headquarter).unwrap().owner,
        None,
        "the map parks it on a team nobody links: the player starts without an HQ"
    );
    let craftsmen = |game: &CampaignGame| {
        game.game()
            .world()
            .entities()
            .iter()
            .filter(|entity| {
                entity.alive
                    && entity.class == EntityClass::Figure
                    && entity.owner.as_deref() == Some(DEFAULT_PLAYER)
                    && entity.unit.is_some_and(|unit| unit.id == 69)
            })
            .count()
    };
    let before = craftsmen(&game);

    // The tutorial's own sequence: a craftsman spawned into `pk_Give`, then the kit handed over
    // (`tutorial.lua`: `FigureRtsKitSpawn{PlayerKit="pk_Give"}` then `PlayerKitTransfer`).
    game.script_action(
        "CScriptActionSpawnRTS",
        &[
            Arg::str("KitHand"),
            Arg::Int(69),
            Arg::Int(1),
            Arg::Num(516.0),
            Arg::Num(430.0),
            Arg::str("pk_Give"),
        ],
    );
    let spawned = game
        .game()
        .world()
        .living_tagged("KitHand")
        .next()
        .map(|entity| entity.id)
        .expect("the craftsman spawned into the kit");
    assert_eq!(
        game.game().world().entity(spawned).unwrap().owner,
        None,
        "a figure spawned into a kit belongs to the kit until it is handed over"
    );
    game.script_action(
        "CScriptActionTransferPlayerkit",
        &[Arg::str("pl_Human"), Arg::str("pk_Give")],
    );
    assert_eq!(
        game.game()
            .world()
            .entity(spawned)
            .unwrap()
            .owner
            .as_deref(),
        Some(DEFAULT_PLAYER)
    );

    // The headquarter arrives by `pk_GiveTutorialHQ`: 131 with the unit limit 10 and the five
    // craftsmen of its type-14 aspect.
    game.script_action(
        "CScriptActionTransferPlayerkit",
        &[Arg::str("pl_Human"), Arg::str("pk_GiveTutorialHQ")],
    );
    let world = game.game().world();
    assert_eq!(
        world.entity(headquarter).unwrap().owner.as_deref(),
        Some(DEFAULT_PLAYER)
    );
    assert_eq!(world.population(DEFAULT_PLAYER).limit, 10);
    assert_eq!(
        craftsmen(&game),
        before + 6,
        "one kit spawn and five workers"
    );
    assert_eq!(
        world.script_flags().kits().len(),
        2,
        "the two accepted transfers are recorded"
    );
    assert!(
        !game
            .game()
            .unmodelled()
            .keys()
            .any(|key| key.ends_with("CScriptActionTransferPlayerkit")),
        "the transfer class is modelled"
    );

    // A kit is one-shot: the second transfer changes nothing.
    let hash = game.game().world().state_hash();
    game.script_action(
        "CScriptActionTransferPlayerkit",
        &[Arg::str("pl_Human"), Arg::str("pk_GiveTutorialHQ")],
    );
    assert_eq!(game.game().world().state_hash(), hash);
    assert_eq!(craftsmen(&game), before + 6);
    assert_eq!(game.game().world().script_flags().kits().len(), 2);
}

#[test]
fn p301_opening_carries_the_cutscene_takes() {
    // The opening ends its cutscene at step 430 (`p301_opening`'s `opening.cutscene`), so the take
    // sequence is read over exactly those steps (`SF2-CUT-TRACK`).
    let Some(mut game) = new_game(Tutorial::Full) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    /// What one take did, as the run showed it.
    #[derive(Debug)]
    struct Shown {
        first_step: u32,
        last_step: u32,
        name: String,
        /// The `.tak`'s own duration while the take was active (`SF2-CUT-TAKEDUR`).
        duration: f64,
        /// The first sampled eye position, when the file resolved.
        placement: Option<[f64; 3]>,
    }
    let mut shown: Vec<Shown> = Vec::new();
    let mut last: Option<String> = None;
    for step in 1..=430u32 {
        assert!(game.step().expect("a step").is_none(), "no travel");
        let frame = game.game().camera_frame(f64::from(step) / 10.0);
        if frame.take != last {
            last.clone_from(&frame.take);
            let duration = game
                .game()
                .staging()
                .camera
                .takes()
                .first()
                .map_or(0.0, |take| take.duration);
            shown.push(Shown {
                first_step: step,
                last_step: step,
                name: frame.take.unwrap_or_default(),
                duration,
                placement: frame.placement.map(|camera| camera.position),
            });
        } else if let Some(entry) = shown.last_mut() {
            entry.last_step = step;
        }
    }
    println!("takes: {shown:#?}");

    // The opening's first shot starts with the scene (step 14) and every later shot starts the
    // step after the previous one stopped: the script clears and adds each take itself.
    assert_eq!(shown.first().map(|entry| entry.first_step), Some(14));
    for pair in shown.windows(2) {
        assert_eq!(
            pair[1].first_step,
            pair[0].last_step + 1,
            "{} then {}",
            pair[0].name,
            pair[1].name
        );
    }

    // One take per script state, in the intro's order. The parameter layer
    // (`ktCameraFileParam`, `GetCameraPath()` + `.tak`) hands the world a whole path, which is
    // what these names are.
    let names: Vec<&str> = shown
        .iter()
        .map(|entry| entry.name.rsplit('/').next().unwrap_or(&entry.name))
        .collect();
    assert_eq!(
        names,
        [
            "CS_A_01_Take06.tak",
            "CS_A_01_Take07.tak",
            "CS_A_01_Take08.tak",
            "CS_A_01_Take09.tak",
            "CS_A_01_Take10.tak",
            "CS_A_01_Take11.tak",
            "CS_A_01_Take12.tak",
            "",
        ]
    );
    // The durations are each file's own source-track last key (`SF2-CUT-TAKEDUR`); the script
    // cuts every take at its state's timer before that, which is why a take's span is shorter.
    let durations: Vec<f64> = shown.iter().map(|entry| entry.duration).collect();
    assert_eq!(durations, [10.0, 15.0, 0.0, 15.0, 25.0, 30.0, 22.0, 0.0]);
    // Every shot samples a real placement from its file (the eye leaves the last one when the
    // track is cleared at the scene's end).
    for entry in &shown[..shown.len() - 1] {
        let placement = entry
            .placement
            .unwrap_or_else(|| panic!("{} shows no placement", entry.name));
        assert!(
            placement.iter().all(|value| value.is_finite()),
            "{}: {placement:?}",
            entry.name
        );
    }
    // The first shot is `CS_A_01_Take06`, whose first key is at (174.55, 20.82, 323.88); the
    // frame one tick in is a little along that key (`Take::camera_at`).
    let first = shown[0].placement.expect("the first shot samples");
    assert!((first[0] - 174.55).abs() < 1.0, "{first:?}");
    assert!((first[1] - 20.82).abs() < 1.0, "{first:?}");
    assert!((first[2] - 323.88).abs() < 1.0, "{first:?}");
    // The picture is the player's again after `CameraTrackClear` at the scene's end
    // (`SF2-CUT-HANDOVER`).
    assert!(shown.last().expect("a last entry").placement.is_none());
}

#[test]
fn p301_without_the_tutorial_gets_the_hero_when_the_cutscene_ends() {
    let Some(mut game) = new_game(Tutorial::Off) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let opening = run(&mut game, 600);
    println!("{opening:#?}");
    assert_eq!(opening.cutscene.first(), Some(&(14, true)));
    assert_eq!(opening.cutscene.len(), 2, "it ends by itself");
    assert!(game
        .game()
        .world()
        .living_tagged("pl_HumanHeroBor")
        .next()
        .is_some());
}

/// One cutscene line as the event stream reported it: the world step it started at, the step its
/// hold ends at (`SF2-CUT-SAY`), its speaker and its tag.
#[derive(Debug, Clone)]
struct ShownLine {
    start: u32,
    until: u64,
    speaker: String,
    tag: String,
}

/// Every event one step of a scenario produced, the world drained.
fn step_events(game: &mut CampaignGame) -> Vec<CutsceneEvent> {
    game.game_mut().world_mut().cutscenes_mut().take_events()
}

#[test]
fn p301_intro_lines_hold_for_their_clips_and_hand_over_to_the_next() {
    // SF2-CUT-SAY: a line holds for its voice clip, then the +0.5 s tail; the script's
    // `CutsceneSayIsDone` chain then starts the next one. The clip's length comes from the
    // install's `base\sound\speech\male\<tag>.mp3` (the campaign attaches the file source, the
    // world times the line with it), so this is the headless number the window shows too.
    let Some(mut game) = new_game(Tutorial::Full) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    let mut lines: Vec<ShownLine> = Vec::new();
    for step in 1..=430u32 {
        assert!(game.step().expect("a step").is_none(), "no travel");
        for event in step_events(&mut game) {
            if let CutsceneEvent::Line {
                tag,
                speaker,
                until,
                ..
            } = event
            {
                lines.push(ShownLine {
                    start: step,
                    until,
                    speaker,
                    tag,
                });
            }
        }
    }
    println!("{lines:#?}");

    // The opening's seven lines, in the order the p301 trace gives (`p301_opening`).
    assert_eq!(lines.len(), 7, "{lines:#?}");
    let speakers: Vec<&str> = lines.iter().map(|line| line.speaker.as_str()).collect();
    assert_eq!(
        speakers,
        ["Bor", AVATAR, "Bor", AVATAR, "Bor", "Bor", "Bor"]
    );
    let starts: Vec<u32> = lines.iter().map(|line| line.start).collect();
    assert_eq!(starts, [113, 149, 160, 190, 239, 341, 393]);

    // Each hold ends exactly on the step the next line starts at: that is the clip's length plus
    // the tail, and the chain does not lose or add a step between two lines.
    for pair in lines.windows(2) {
        assert_eq!(
            pair[0].until,
            u64::from(pair[1].start),
            "{}: {} -> {} then {} starts at {}",
            pair[0].tag,
            pair[0].start,
            pair[0].until,
            pair[1].tag,
            pair[1].start
        );
    }
    // The last line's hold ends at 420; the scene's own end state then runs on its timer and ends
    // at 430 (`p301_opening`'s `opening.cutscene`), which is not the line's business.
    assert_eq!(lines.last().map(|line| line.until), Some(420));
    // A line is at least its own tail: the shortest of the seven beats is longer than a tick.
    for line in &lines {
        assert!(line.until > u64::from(line.start), "{}", line.tag);
    }
}

#[test]
fn a_skip_releases_the_rest_of_the_intro_with_no_hold() {
    // SF2-CUT-SKIP: the app's skip command arms the line player's word; every following line
    // plays no speech and holds nothing, so the rest of the scene fires one line a step and ends.
    let Some(mut game) = new_game(Tutorial::Full) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    // Run to the third line (step 160) and read what the stream said.
    let mut lines_before: Vec<ShownLine> = Vec::new();
    for step in 1..=160u32 {
        assert!(game.step().expect("a step").is_none(), "no travel");
        for event in step_events(&mut game) {
            if let CutsceneEvent::Line {
                tag,
                speaker,
                until,
                ..
            } = event
            {
                lines_before.push(ShownLine {
                    start: step,
                    until,
                    speaker,
                    tag,
                });
            }
        }
    }
    assert_eq!(
        lines_before
            .iter()
            .map(|line| line.start)
            .collect::<Vec<_>>(),
        [113, 149, 160]
    );
    assert!(game.game().world().cutscenes().active().is_some());

    // The app's command: the line being shown ends now, and the word is armed for the rest.
    let main = Rc::clone(&game.host().main);
    game.game_mut().skip_cutscene(&mut main.borrow_mut(), true);
    let skipped = step_events(&mut game);
    assert!(
        skipped.contains(&CutsceneEvent::Skip),
        "the command is in the stream"
    );
    assert!(game.game().world().cutscenes().skip());

    // Lines 4..7 follow one a step, each with no hold, and the scene ends.
    let mut after: Vec<ShownLine> = Vec::new();
    let mut ended_at = None;
    for step in 161..=200u32 {
        assert!(game.step().expect("a step").is_none(), "no travel");
        for event in step_events(&mut game) {
            match event {
                CutsceneEvent::Line {
                    tag,
                    speaker,
                    until,
                    ..
                } => after.push(ShownLine {
                    start: step,
                    until,
                    speaker,
                    tag,
                }),
                CutsceneEvent::End => ended_at = Some(step),
                _ => {}
            }
        }
    }
    println!("after the skip: {after:#?} (ended at {ended_at:?})");
    assert_eq!(
        after.iter().map(|line| line.start).collect::<Vec<_>>(),
        [161, 162, 163, 164]
    );
    for line in &after {
        assert_eq!(
            line.until,
            u64::from(line.start),
            "{} holds nothing when skipped",
            line.tag
        );
    }
    assert!(ended_at.is_some(), "the scene runs out by itself");
    assert!(game.game().world().cutscenes().active().is_none());
    assert!(!game.game().world().cutscenes().skip(), "the end clears it");
}
