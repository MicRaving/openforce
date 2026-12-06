// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's speech, headless: P301's opening says its seven intro lines, in order, and every
//! one of them resolves its voice (`SF2-AUDIO-SPEECH-WINDOW`, `-CUTSCENE`).
//!
//! A scripted run creates no device (a null path), so the queue, the resolved voice keys and the
//! displayed text are the proof; nothing here listens. Skips without `SPELLFORCE2_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use openforce_sf2::{BootOptions, GameOptions, Sf2Game};
use sf2_game::SpeechKind;

fn installed() -> bool {
    let found = std::env::var_os("SPELLFORCE2_INSTALL")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_dir());
    if !found {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
    }
    found
}

fn boot(save_dir: PathBuf) -> Sf2Game {
    Sf2Game::new(
        &BootOptions {
            seed: 1,
            ..BootOptions::default()
        },
        GameOptions {
            save_dir,
            scripted: true,
        },
    )
    .expect("p301 boots")
}

fn key(name: &str) -> String {
    // The cutscene voice a resolve ends on, as the mount spells it (`base\sound\speech\...`).
    name.rsplit('\\').next().unwrap_or_default().to_string()
}

#[test]
fn the_p301_opening_queues_its_seven_intro_lines_with_their_voices() {
    if !installed() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("openforce-sf2-audio-{}", std::process::id()));
    let mut game = boot(dir.clone());
    assert_eq!(
        game.audio_probe().cutscene_entries,
        118,
        "P301's cutscene takes"
    );

    // 45 s of the opening (450 ticks at the sim's 100 ms), collecting what the screen showed: the
    // overlay's notices before and after the scene, the scene's own subtitle during it
    // (`SF2-CUT-LETTERBOX`).
    let mut shown = String::new();
    for step in 0..450 {
        game.sim_tick();
        if step % 5 == 0 {
            shown.push_str(&game.overlay_content().speech.join("\n"));
            shown.push_str(&game.probe().cutscene_text);
            shown.push('\n');
        }
    }
    let probe = game.audio_probe();
    println!("{probe:#?}");
    assert!(!probe.device, "a scripted run uses the null path");
    assert_eq!(
        probe.requested, 9,
        "2 opening outcries + the 7 CutsceneSay lines"
    );
    assert_eq!(probe.unvoiced, 0, "every opening line's voice file ships");
    assert_eq!(probe.resolved, 9);
    assert_eq!(probe.undecoded, 0);
    assert_eq!(probe.started, 9, "each started on the speech queue");
    assert_eq!(
        key(&probe.last_voice),
        "p301_cut_01intro_t007_bor.mp3",
        "the last intro line's voice"
    );

    // The lines the world recorded, in call order, and the take each one's text came from.
    let lines: Vec<(String, String)> = game
        .campaign()
        .game()
        .world()
        .cutscenes()
        .lines()
        .iter()
        .filter(|line| line.kind == SpeechKind::CutSceneSay)
        .map(|line| (line.text_tag.clone(), line.speaker.clone()))
        .collect();
    let tags: Vec<&str> = lines.iter().map(|(tag, _)| tag.as_str()).collect();
    assert_eq!(
        tags,
        [
            "P301_CUT_01INTRO_T001_BOR",
            "P301_CUT_01INTRO_T002_AVATAR",
            "P301_CUT_01INTRO_T003_BOR",
            "P301_CUT_01INTRO_T004_AVATAR",
            "P301_CUT_01INTRO_T005_BOR",
            "P301_CUT_01INTRO_T006_BOR",
            "P301_CUT_01INTRO_T007_BOR",
        ],
        "the intro says its lines in order; the shipped Lua builder has already named the takes"
    );

    // The text of a cutscene line is its take's 9050 record, not the short developer tag.
    assert!(
        shown.contains("Brother."),
        "the second line's text: {shown}"
    );
    assert!(
        !shown.contains("[Bor0") && !shown.contains("[P301_CUT"),
        "a cutscene tag is mapped to its record: {shown}"
    );
    assert!(
        !shown.contains('\u{fffd}') && !shown.contains('<'),
        "{shown}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// A script's `AtmoZoneChangeType` changes a zone's two sets, and the window's ambience probe
/// plays the script's set on the next tick (`SF2-SCRIPT-CMD-ATMOZONE`, `SF2-AUDIO-ATMO-ZONE`,
/// `SF2-WORLD-ATMOZONE`).
///
/// The test uses P302's `AtmoUndead01`: the class needs a **tagged** zone, and P301's sixteen zones
/// carry no tag (measured: every `AtmoZone.tag()` of P301 is `None`), while P302's holy-flame
/// scripts re-point `AtmoUndead01..07`. Nothing here listens: a scripted run keeps the null path
/// and the probe reports the chosen set.
#[test]
fn a_scripts_atmo_zone_change_reaches_the_ambience_probe() {
    if !installed() {
        return;
    }
    const MAP: &str = "base\\map\\campaign\\p302_norimar.map";
    const SILENCE: &str = "base/sound/00_atmoset_silence.xml";
    let mount = sf2_pak::Installs::from_env()
        .open(sf2_pak::Product::Gold)
        .expect("the Gold install mounts");
    let bytes = mount.read(MAP).expect("p302's map");
    let map = sf2_map::Map::parse(&bytes).expect("the map parses");
    let layout = sf2_audio::Ambience::read(&map).expect("the map's zones read");
    let stack = sf2_data::layers::LayerStack::from_mount(&mount).expect("the Gold layers stack");

    // The first tagged zone that names two sets other than silence, with a point inside it.
    let Some((index, tag, at, map_day)) =
        layout.zones().iter().enumerate().find_map(|(index, zone)| {
            let tag = zone.entity().tag()?;
            let shape = sf2_audio::ambience::ZoneShape::of(zone);
            let at = [shape.position[0], shape.position[2]];
            if !shape.contains([at[0], 0.0, at[1]]) {
                return None;
            }
            let day = layout.zone_set(zone, 10.0).to_string();
            (day != SILENCE).then(|| (index, tag.to_string(), at, day))
        })
    else {
        eprintln!("skip: P302 has no tagged zone that names another set than silence");
        return;
    };
    // The world the scripts run on. Its atmo store only accepts tags the map carries, so a tag no
    // zone has would change nothing (`SF2-WORLD-ATMOZONE`).
    let world = sf2_game::World::load(&map, &stack, sf2_game::Product::Gold).expect("the world");
    let mut game = sf2_script::GameWorld::new(world);
    sf2_script::ScriptWorld::action(
        &mut game,
        "CScriptActionAtmoZoneChangeType",
        &[
            sf2_script::Arg::str(&tag),
            sf2_script::Arg::str(SILENCE),
            sf2_script::Arg::str(SILENCE),
        ],
    );
    let overrides: Vec<(String, String, String)> = game
        .world()
        .atmo_zones()
        .iter()
        .map(|(tag, sets)| (tag.to_string(), sets.day.clone(), sets.night.clone()))
        .collect();
    assert_eq!(
        overrides,
        vec![(tag.clone(), SILENCE.to_string(), SILENCE.to_string())],
        "the script's change is the world's one override"
    );

    // The window's own ambience, on the same map and with the null output device.
    let mut audio = openforce_sf2::Audio::open(std::rc::Rc::new(mount), true);
    audio.set_map(MAP);
    let listener = Some([at[0], 0.0, at[1]]);
    audio.ambience_tick(listener, 10.0 / 24.0, 0, false);
    let before = audio.probe();
    println!(
        "before: zone {:?} of the map ({tag}) plays {:?} at {:.1} h, the map's own set is {map_day}",
        before.ambient_zone, before.ambient_set, before.day_hour
    );
    assert_eq!(
        before.ambient_zone,
        Some(index),
        "the listener is in that zone"
    );
    assert_eq!(before.ambient_set, map_day, "the map's own set plays");

    // What `apps/openforce-sf2/src/app.rs` does each tick, then the selection again.
    for (tag, day, night) in &overrides {
        audio.atmo_override(tag, day, night);
    }
    audio.ambience_tick(listener, 10.0 / 24.0, 0, false);
    let after = audio.probe();
    println!(
        "after: zone {:?} plays {:?} at {:.1} h",
        after.ambient_zone, after.ambient_set, after.day_hour
    );
    assert_eq!(
        after.ambient_zone,
        Some(index),
        "the listener stays in its zone"
    );
    assert_eq!(
        after.ambient_set, SILENCE,
        "the script's set is the one the ambience plays"
    );
}
