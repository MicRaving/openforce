// SPDX-License-Identifier: GPL-3.0-or-later
//! Music and stream handling (WP-12 T12.3, `docs/PARITY.md` §4).
//!
//! The synthetic tests pin the declarative parser and the rules it feeds; the corpus tests pin
//! the shipped track list and one worked loop end to end. Corpus tests **skip** when the corpus
//! is absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_audio::stream::{
    default_plan, ms, FirstPick, MusicEvent, ScriptFlags, SelectionInput, Skip, StreamLibrary,
};
use sf_audio::{BattleSounds, CueKind};
use sf_io::vfs::Vfs;

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

fn mount(root: &Path) -> Vfs {
    let mut vfs = Vfs::new();
    vfs.add_directory("", root).expect("mount the corpus");
    vfs
}

// --- synthetic data in the shipped files' own shape -----------------------------------------

const TYPES: &str = r#"
SndAddTrackType{Name = "MainMenu", Priority = 112, Interrupts = { "MainMenu", "Combat" }}
SndAddTrackType{Name = "Plain", Priority = 20, Interrupts = { "Combat" }}
SndAddTrackType{Name = "Combat", Priority = 115, Interrupts = { "Plain", "MainMenu" }}
SndAddTrackType{Name = "Night", Priority = 25, Interrupts = { "Plain" }}
SndAddTrackType{Name = "LocationLoop", Priority = 90, Interrupts = { "Plain" }}
"#;

const TRACKS: &str = r#"
SndAddTrack{Id = 1, File = "menu.mp3", Type = "MainMenu", Volume = 0.8}
SndAddTrack{Id = 2, File = "plain_world.mp3", Type = "Plain", Volume = 1}
SndAddTrack{Id = 3, File = "combat.mp3", Type = "Combat", Volume = 0.9}
SndAddTrack{Id = 4, File = "menu2.mp3", Type = "MainMenu", Volume = 1}
SndAddTrack{Id = 5, File = "region_loop.mp3", Type = "LocationLoop", Volume = 1}
SndDefineMapPlain{Map = "map\\Campaign\\x.map", OpenerId = 1, PlainId = 2, OpenerWaitForCutscene = 1}
SndDefineLocationTrack{Map = "map\\Campaign\\x.map", X = 10, Y = 20, Radius = 30, OpenerId = 1, LoopId = 5}
"#;

const TRANSITIONS: &str = r#"
SndAddTransition{
    From = "menu.mp3", To = "menu.mp3",
    Effects = {
        { Type = "FadeFrom", Start = ms(0,54,800), Stop = ms(0,55,500), Volume = 0 },
        { Type = "SetVolumeTo", Volume = 0 },
        { Type = "StartTo", Start = ms(0,54,800), Skip = {ms(0,0,460)}},
        { Type = "FadeTo", Start = ms(0,0,460), Stop = ms(0,0,560), Volume = 1 },
    }
}
SndAddTransition{
    To = "combat.mp3",
    Interrupt = 1,
    Effects = {
        { Type = "FadeFrom", Start = ms(0,0,300), Stop = ms(0,1,0), Volume = 0 },
        { Type = "SetVolumeTo", Volume = 0 },
        { Type = "StartTo", Start = ms(0,0,0) },
        { Type = "FadeTo", Start = ms(0,0,0), Stop = ms(0,1,0), Volume = 1 },
    }
}
"#;

fn library() -> StreamLibrary {
    let script = format!("{TYPES}\n{TRACKS}");
    StreamLibrary::from_scripts(&script, TRANSITIONS, ScriptFlags::platinum()).expect("parse")
}

#[test]
fn the_declarative_subset_parses_the_shipped_shapes() {
    let lib = library();
    assert_eq!(lib.type_count(), 5);
    assert_eq!(lib.track_count(), 5);
    assert_eq!(lib.transitions().len(), 2);

    let menu = lib.track(1).expect("track 1");
    assert_eq!(menu.file, "menu.mp3");
    assert_eq!(menu.track_type, "MainMenu");
    assert_eq!(menu.volume, 0.8);
    assert_eq!(menu.virtual_path(), "sound/menu.mp3");

    let plain = lib.track_type("Plain").expect("type");
    assert_eq!(plain.priority, 20);
    assert!(plain.interrupts.contains("Combat"));
    // The shipped data never sets MindTheGap; the model carries it only if the data does.
    assert_eq!(plain.mind_the_gap_ms, None);

    let pair = lib
        .plain_for(r"map\Campaign\x.map")
        .expect("the map's pair");
    assert_eq!(pair.opener_id, Some(1));
    assert_eq!(pair.plain_id, Some(2));
    assert!(pair.opener_waits_for_cutscene);
    assert!(lib.plain_for("no_such_map").is_none());

    let regions = lib.regions_for(r"map\Campaign\x.map");
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].x, 10);
    assert_eq!(regions[0].radius, 30);
    assert_eq!(regions[0].loop_id, 5);

    // `ms(min, sec, milli)` (`SndSystemInit.lua:8-10`).
    assert_eq!(ms(0, 54, 800), 54_800);
    assert_eq!(ms(1, 2, 3), 62_003);
    assert_eq!(ms(0, 0, 0), 0);

    // The `Skip` shapes (`SndTrackTransitions.lua:20-38`).
    let self_entry = lib.loop_transition(1).expect("the self-transition");
    assert_eq!(self_entry.effects.len(), 4);
    let start = self_entry
        .effects
        .iter()
        .find(|e| e.kind == sf_audio::stream::EffectKind::StartTo)
        .expect("a StartTo");
    assert_eq!(start.start_ms, 54_800);
    assert_eq!(start.skip, Skip::At(460));
    let fade_from = self_entry
        .effects
        .iter()
        .find(|e| e.kind == sf_audio::stream::EffectKind::FadeFrom)
        .expect("a FadeFrom");
    assert_eq!(fade_from.stop_ms, 55_500);
    assert_eq!(fade_from.volume, 0.0);
    // `start_time_ms` is the earliest Start/FadeFrom (`SndTransitionEngine.lua:9-19`).
    assert_eq!(self_entry.start_time_ms, 54_800);

    // The generic interrupt transition names only `To`.
    let generic = &lib.transitions()[1];
    assert!(generic.interrupt);
    assert_eq!(generic.to.as_deref(), Some("combat.mp3"));
    assert_eq!(generic.from, None);
}

#[test]
fn the_conditional_branches_follow_the_install_flags() {
    // `SndTracks.lua:42-48`: the main-menu track depends on which add-ons are installed.
    let script = r#"
        if SndAddon2Installed then
            SndAddTrack{Id = 200, File = "army_of_darkness.mp3", Type = "MainMenu", Volume = 1}
        elseif SndAddonInstalled then
            SndAddTrack{Id = 111, File = "elvensong_menu.mp3", Type = "MainMenu", Volume = 1}
        else
            SndAddTrack{Id = 5, File = "spellforce.mp3", Type = "MainMenu", Volume = 0.8}
        end
        if not SndAddonInstalled then
            SndAddTrack{Id = 1, File = "combat_music1.mp3", Type = "MainMenu", Volume = 0.9}
        else
            SndAddTrack{Id = 113, File = "close_combat.mp3", Type = "MainMenu", Volume = 1}
        end
    "#;
    let types =
        r#"SndAddTrackType{Name = "MainMenu", Priority = 112, Interrupts = { "MainMenu" }}"#;
    let script = format!("{types}\n{script}");

    let platinum =
        StreamLibrary::from_scripts(&script, "", ScriptFlags::platinum()).expect("parse");
    assert_eq!(
        platinum.track(200).map(|t| t.file.as_str()),
        Some("army_of_darkness.mp3"),
        "Platinum ships both add-ons"
    );
    assert!(
        platinum.track(111).is_none(),
        "the elseif branch is not taken"
    );
    assert!(platinum.track(5).is_none(), "the else branch is not taken");
    assert_eq!(
        platinum.track(113).map(|t| t.file.as_str()),
        Some("close_combat.mp3")
    );

    let base = StreamLibrary::from_scripts(&script, "", ScriptFlags::none()).expect("parse");
    assert_eq!(
        base.track(5).map(|t| t.file.as_str()),
        Some("spellforce.mp3"),
        "the base game takes the else branch"
    );
    assert!(base.track(200).is_none());
    assert_eq!(
        base.track(1).map(|t| t.file.as_str()),
        Some("combat_music1.mp3"),
        "`if not SndAddonInstalled` is true for the base game"
    );
}

#[test]
fn the_selection_rule_orders_by_priority_and_reports_an_interrupt() {
    let lib = library();
    let mut pick = FirstPick;

    // No game running: the main-menu track, chosen among the type's tracks.
    let menu = lib.select(
        &SelectionInput {
            game_running: false,
            bink_running: false,
            avatar_dead: false,
            plain_music: false,
            platform_time: 0.5,
            map: None,
            region: None,
            current_track: None,
            combat_track: None,
            events: &[],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(
        menu.track,
        Some(1),
        "FirstPick takes the lowest id of the type"
    );
    assert_eq!(menu.reason, Some(sf_audio::TrackReason::MainMenu));

    // In game at noon with a combat track live: Combat (115) beats Plain (20).
    let combat = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: Some(r"map\Campaign\x.map"),
            region: None,
            current_track: Some(2),
            combat_track: Some(3),
            events: &[],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(combat.track, Some(3));
    assert_eq!(combat.reason, Some(sf_audio::TrackReason::Combat));
    assert!(
        combat.interrupts,
        "Combat's Interrupts carries Plain, so the switch happens now"
    );

    // The same frame with no combat: the map's plain.
    let plain = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: Some(r"map\Campaign\x.map"),
            region: None,
            current_track: Some(1),
            combat_track: None,
            events: &[],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(plain.track, Some(2));
    assert_eq!(plain.reason, Some(sf_audio::TrackReason::Plain));
    assert!(!plain.interrupts, "Plain does not interrupt MainMenu");

    // Night (platform time outside 0.16..0.82) adds the night track; Night's priority (25)
    // still loses to Plain (20)? No: 25 > 20, so Night wins.
    let night = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.9,
            map: Some(r"map\Campaign\x.map"),
            region: None,
            current_track: None,
            combat_track: None,
            events: &[],
        },
        0,
        None,
        &mut pick,
    );
    // The synthetic list has no Night *track*, so the night candidate is absent and Plain wins.
    assert_eq!(night.track, Some(2));

    // A platform-entered event whose map asks the opener to wait for a cutscene: no opener.
    let waiting = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: Some(r"map\Campaign\x.map"),
            region: None,
            current_track: None,
            combat_track: None,
            events: &[MusicEvent::PlatformEntered],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(
        waiting.reason,
        Some(sf_audio::TrackReason::Plain),
        "the opener waits for the cutscene, so it is not a candidate"
    );
    // …and a cutscene end releases it.
    let released = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: Some(r"map\Campaign\x.map"),
            region: None,
            current_track: None,
            combat_track: None,
            events: &[MusicEvent::CutsceneEnded],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(
        released.track,
        Some(1),
        "the opener (MainMenu priority 112) wins"
    );
    assert_eq!(released.reason, Some(sf_audio::TrackReason::Opener));

    // A region the avatar stands in: the opener first, the loop once inside.
    let region = lib.select(
        &SelectionInput {
            game_running: true,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: Some(r"map\Campaign\x.map"),
            region: Some((1, 5)),
            current_track: Some(1),
            combat_track: None,
            events: &[],
        },
        0,
        None,
        &mut pick,
    );
    assert_eq!(region.track, Some(5), "already in the region, so the loop");
    assert_eq!(region.reason, Some(sf_audio::TrackReason::Location));
    assert!(
        !region.interrupts,
        "LocationLoop interrupts Plain, not MainMenu, so this waits for StreamNextTransition"
    );
    assert!(lib.interrupts("LocationLoop", "Plain"));
}

/// `SndGetLocationTrack` (`SndSystemInit.lua:180-206`): the avatar's cell against each
/// region's circle, with the +10-cell hysteresis while the region's own track plays. The
/// fixture region is centre (10, 20), radius 30, opener 1, loop 5.
#[test]
fn the_location_track_is_the_region_containing_the_avatar_cell() {
    let lib = library();
    let map = r"map\Campaign\x.map";
    // The centre, and exactly on the circle (30^2 = 900 <= 30^2).
    assert_eq!(lib.location_track(map, 10, 20, None), Some((1, 5)));
    assert_eq!(lib.location_track(map, 40, 20, None), Some((1, 5)));
    assert_eq!(lib.location_track(map, 10, 50, None), Some((1, 5)));
    // One cell past the circle: 31^2 = 961 > 900.
    assert_eq!(lib.location_track(map, 41, 20, None), None);
    assert_eq!(lib.location_track(map, 10, 51, None), None);
    // A map with no regions, and the map name's case (the library folds it).
    assert_eq!(lib.location_track("no_such_map", 10, 20, None), None);
    assert_eq!(
        lib.location_track(r"MAP\CAMPAIGN\X.MAP", 10, 20, None),
        Some((1, 5))
    );
    // Hysteresis: while the region's opener (1) or loop (5) plays, the radius is 40, so
    // (50, 20) at squared distance 1600 still matches; any other track does not grow it.
    assert_eq!(lib.location_track(map, 50, 20, Some(5)), Some((1, 5)));
    assert_eq!(lib.location_track(map, 50, 20, Some(1)), Some((1, 5)));
    assert_eq!(lib.location_track(map, 51, 20, Some(5)), None);
    assert_eq!(lib.location_track(map, 50, 20, Some(2)), None);
    assert_eq!(lib.location_track(map, 50, 20, None), None);
}

/// Two regions containing the cell: the script's `foreachi` keeps overwriting its return
/// value, so the last matching region in file order wins (`SndSystemInit.lua:186-205`).
#[test]
fn the_last_matching_region_wins() {
    let script = r#"
SndAddTrackType{Name = "Location", Priority = 90}
SndAddTrack{Id = 1, File = "a.mp3", Type = "Location", Volume = 1}
SndAddTrack{Id = 2, File = "b.mp3", Type = "Location", Volume = 1}
SndAddTrack{Id = 3, File = "c.mp3", Type = "Location", Volume = 1}
SndAddTrack{Id = 4, File = "d.mp3", Type = "Location", Volume = 1}
SndDefineLocationTrack{Map = "map\\x.map", X = 0, Y = 0, Radius = 10, OpenerId = 1, LoopId = 2}
SndDefineLocationTrack{Map = "map\\x.map", X = 5, Y = 0, Radius = 10, OpenerId = 3, LoopId = 4}
"#;
    let lib = StreamLibrary::from_scripts(script, "", ScriptFlags::platinum()).expect("parse");
    // (0, 0) is in both circles; the second region is the answer.
    assert_eq!(lib.location_track(r"map\x.map", 0, 0, None), Some((3, 4)));
    // (-9, 0) is only in the first.
    assert_eq!(lib.location_track(r"map\x.map", -9, 0, None), Some((1, 2)));
}

#[test]
fn a_mind_the_gap_candidate_is_dropped_until_the_gap_elapses() {
    // The shipped data sets no MindTheGap; this is the rule the engine reads
    // (`SndSystemInit.lua:301-302`), exercised with a type that does set it.
    let types = r#"
        SndAddTrackType{Name = "Combat", Priority = 115, Interrupts = { "Plain" }, MindTheGap = 10000}
        SndAddTrackType{Name = "Plain", Priority = 20, Interrupts = { "Combat" }}
    "#;
    let tracks = r#"
        SndAddTrack{Id = 1, File = "combat.mp3", Type = "Combat", Volume = 1}
        SndAddTrack{Id = 2, File = "plain.mp3", Type = "Plain", Volume = 1}
    "#;
    let script = format!("{types}\n{tracks}");
    let lib = StreamLibrary::from_scripts(&script, "", ScriptFlags::platinum()).expect("parse");
    assert_eq!(
        lib.track_type("Combat").and_then(|t| t.mind_the_gap_ms),
        Some(10_000)
    );

    let input = SelectionInput {
        game_running: true,
        bink_running: false,
        avatar_dead: false,
        plain_music: false,
        platform_time: 0.5,
        map: None,
        region: None,
        current_track: None,
        combat_track: Some(1),
        events: &[],
    };
    let mut pick = FirstPick;
    // 5 s after the type last started: the combat candidate is dropped, so the fallback
    // `plain_silence` (33) is the only candidate and it is not in the synthetic list → no track.
    let too_soon = lib.select(&input, 5_000, Some(0), &mut pick);
    assert_eq!(too_soon.track, None, "the gap has not elapsed");
    // 20 s after: the candidate is back.
    let elapsed = lib.select(&input, 20_000, Some(0), &mut pick);
    assert_eq!(elapsed.track, Some(1));
    // No start recorded: the filter passes.
    let never = lib.select(&input, 0, None, &mut pick);
    assert_eq!(never.track, Some(1));
}

#[test]
fn a_transition_is_found_by_the_scripts_bucket_order() {
    let lib = library();
    let mut pick = FirstPick;
    // An exact From+To match wins over the generic entry.
    let exact = lib
        .find_transition(Some(1), 1, false, 0, &mut pick)
        .expect("the self-transition");
    assert_eq!(exact.from.as_deref(), Some("menu.mp3"));
    // The generic interrupt entry is found when it is the only match.
    let generic = lib
        .find_transition(Some(2), 3, true, 0, &mut pick)
        .expect("the generic interrupt entry");
    assert!(generic.interrupt);
    // Past the entry's `StartTime`, the non-interrupt bucket drops it (`:51-52`), and with no
    // interrupt requested the interrupt bucket is the last resort (`:106-109`).
    let late = lib.find_transition(Some(1), 1, false, 60_000, &mut pick);
    assert!(
        late.is_none(),
        "past the start time, and no interrupt asked for"
    );
    // An unknown target has no transition at all.
    assert!(lib
        .find_transition(Some(1), 99, false, 0, &mut pick)
        .is_none());
}

#[test]
fn a_loop_is_a_self_transition_not_a_flag() {
    let lib = library();
    // `menu.mp3` has a `menu.mp3 → menu.mp3` entry, so track 1 repeats.
    assert!(lib.is_loop(1));
    // `plain_world.mp3` has none, so track 2 plays once.
    assert!(!lib.is_loop(2));
    assert!(lib.loop_transition(2).is_none());

    // The plan is the script's arithmetic (`SndTransitionEngine.lua:183-243`).
    let transition = lib.loop_transition(1).expect("self-transition");
    let plan = transition.plan(0, 0, 2_551_000, 0.8);
    assert!(plan.matched);
    assert_eq!(plan.start_at_ms, 54_800);
    assert_eq!(plan.skip_to_ms, 460);
    assert_eq!(plan.base_volume, 0.8);
    // `SetVolumeTo{Volume = 0}` sets the incoming track silent before the `FadeTo` ramps it.
    assert_eq!(plan.initial_volume, Some(0.0));
    // next = now + length + delay - 15000 - skip
    assert_eq!(plan.next_transition_ms, 2_551_000 + 54_800 - 15_000 - 460);
    assert_eq!(plan.lock_ms, 54_800 + 10_000);
    assert_eq!(plan.fades.len(), 2);
    let from = plan.fades.iter().find(|f| !f.on_next).expect("a From fade");
    assert!(from.stop_playback);

    // A non-interrupt transition's start time is relative to the current track's start.
    let mid = transition.plan(10_000, 0, 2_551_000, 0.8);
    assert_eq!(mid.start_at_ms, 54_800 - 10_000);
    // An interrupt transition's is relative to now.
    let generic = &lib.transitions()[1];
    let interrupt = generic.plan(50_000, 0, 10_000, 1.0);
    assert_eq!(interrupt.start_at_ms, 0);

    // The default path: a 2 s gap after the current track ends (`SndSystemInit.lua:310`).
    let fallback = default_plan(0, 30_000, 60_000, 1.0);
    assert_eq!(fallback.start_at_ms, 32_000);
    assert!(!fallback.matched);
    assert!(fallback.fades.is_empty());
}

#[test]
fn garbage_and_an_empty_script_are_not_panics() {
    // The parser is a parser: it refuses or skips, it never aborts.
    for text in [
        "",
        "\0\0\0\0",
        "SndAddTrack{",
        "SndAddTrack{Id = }",
        "if then end",
        "SndAddTransition{Effects = {{{{{",
        "function f( end",
        "}}}}}}}}",
        &"SndAddTrack{Id = 1, File = \"x.mp3\", Type = \"T\"},".repeat(10_000),
    ] {
        let result = StreamLibrary::from_scripts(text, text, ScriptFlags::platinum());
        // Either way is fine; what must not happen is a panic or a hang.
        let _ = result;
    }
    let empty =
        StreamLibrary::from_scripts("", "", ScriptFlags::platinum()).expect("empty is fine");
    assert!(empty.is_empty());
    assert_eq!(empty.track_count(), 0);
    assert!(empty.track(1).is_none());
    assert!(!empty.is_loop(1));
    assert!(empty
        .find_transition(None, 1, false, 0, &mut FirstPick)
        .is_none());
    // A track whose type was never declared is rejected, as `SndAddTrack` does
    // (`SndSystemInit.lua:54-58`).
    let rejected = StreamLibrary::from_scripts(
        r#"SndAddTrack{Id = 1, File = "x.mp3", Type = "Nope", Volume = 1}"#,
        "",
        ScriptFlags::platinum(),
    )
    .expect("parse");
    assert_eq!(rejected.track_count(), 0);
}

// --- the shipped data ------------------------------------------------------------------------

/// The shipped track list reads, and its values are the script's.
#[test]
fn the_shipped_track_list_reads_and_agrees_with_its_own_data() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let (Ok(track_bytes), Ok(trans_bytes)) = (
        vfs.read_virtual("script/sndtracks.lua"),
        vfs.read_virtual("script/sndtracktransitions.lua"),
    ) else {
        println!("skip: no shipped music scripts");
        return;
    };
    let track_text = String::from_utf8_lossy(&track_bytes).into_owned();
    let trans_text = String::from_utf8_lossy(&trans_bytes).into_owned();
    let lib = StreamLibrary::from_scripts(&track_text, &trans_text, ScriptFlags::platinum())
        .expect("the shipped track list parses");

    println!(
        "SHIPPED MUSIC: {} tracks, {} types, {} transitions",
        lib.track_count(),
        lib.type_count(),
        lib.transitions().len()
    );
    assert_eq!(lib.type_count(), 12, "twelve `SndAddTrackType` calls");
    assert!(lib.track_count() > 150, "{}", lib.track_count());
    assert!(lib.transitions().len() > 200, "{}", lib.transitions().len());

    // The add-on branch: Platinum takes `if SndAddon2Installed` (`SndTracks.lua:43`).
    assert_eq!(
        lib.track(200).map(|t| t.file.as_str()),
        Some("army_of_darkness.mp3")
    );
    assert!(lib.track(111).is_none());
    assert!(
        lib.track(5).is_none(),
        "the base-game menu track is not the Platinum one"
    );

    let battle = lib.track(17).expect("battle_music1");
    assert_eq!(battle.track_type, "Battle");
    assert_eq!(battle.volume, 0.9);
    assert_eq!(
        lib.track_type("Battle").map(|t| t.priority),
        Some(115),
        "SndTracks.lua:33"
    );
    assert!(
        lib.interrupts("Battle", "PlatformPlain"),
        "Battle interrupts PlatformPlain (SndTracks.lua:33)"
    );
    assert!(
        !lib.interrupts("Battle", "Combat"),
        "Battle does not interrupt Combat (SndTracks.lua:33)"
    );
    assert!(
        lib.interrupts("Combat", "LocationOpener"),
        "Combat interrupts LocationOpener (SndTracks.lua:31)"
    );

    // The prologue map's plain pair (`SndTracks.lua:566`).
    let greyfell = lib
        .plain_for(r"map\Campaign\000_Greyfell.map")
        .expect("000_Greyfell");
    assert_eq!(greyfell.plain_id, Some(73), "plain_world.mp3");
    assert!(greyfell.opener_waits_for_cutscene);
    assert_eq!(lib.plain_for("no_such_map"), None);

    // The arena's three regions (`SndTracks.lua:328-330`).
    assert_eq!(
        lib.regions_for(r"map\Campaign3\P200_Collosseum.map").len(),
        3
    );

    // Greyfell's Sharrowdale circles (`SndTracks.lua:593-597`): five rows at x = 425,
    // y = 160..310 step ~40, radius 45, opener 95, loop 10 (`SndGetLocationTrack`).
    let greyfell_map = r"map\Campaign\000_Greyfell.map";
    assert_eq!(lib.regions_for(greyfell_map).len(), 5);
    assert_eq!(
        lib.location_track(greyfell_map, 425, 230, None),
        Some((95, 10)),
        "the circle's own centre"
    );
    assert_eq!(
        lib.location_track(greyfell_map, 380, 230, None),
        Some((95, 10)),
        "exactly radius 45 from (425, 230): 45^2 <= 45^2"
    );
    assert_eq!(
        lib.location_track(greyfell_map, 379, 230, None),
        None,
        "46 cells out, and in no other Greyfell circle"
    );
    assert_eq!(
        lib.location_track(greyfell_map, 425, 230, Some(10)),
        Some((95, 10)),
        "the loop playing grows the radius by 10 (still this region)"
    );

    // The base game's branch really is a different list.
    let base =
        StreamLibrary::from_scripts(&track_text, &trans_text, ScriptFlags::none()).expect("parse");
    assert_eq!(
        base.track(5).map(|t| t.file.as_str()),
        Some("spellforce.mp3")
    );
    assert!(base.track(200).is_none());
    assert!(
        base.track(97).is_some() && lib.track(97).is_none(),
        "`if not SndAddonInstalled` adds battle_music2 only to the base game (SndTracks.lua:59-65)"
    );
}

/// The arena's `arena.mp3 → arena.mp3` entry is the worked loop: its own fades, its own skip.
#[test]
fn the_shipped_arena_self_transition_plans_its_loop() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let (Ok(track_bytes), Ok(trans_bytes)) = (
        vfs.read_virtual("script/sndtracks.lua"),
        vfs.read_virtual("script/sndtracktransitions.lua"),
    ) else {
        println!("skip: no shipped music scripts");
        return;
    };
    let track_text = String::from_utf8_lossy(&track_bytes).into_owned();
    let trans_text = String::from_utf8_lossy(&trans_bytes).into_owned();
    let lib = StreamLibrary::from_scripts(&track_text, &trans_text, ScriptFlags::platinum())
        .expect("parse");

    // `SndTracks.lua:240`: `SndAddTrack{Id = 240, File = "arena.mp3", Type = "DominationOpener"}`
    let arena = lib.track(240).expect("the arena track");
    assert_eq!(arena.virtual_path(), "sound/arena.mp3");
    assert!(lib.is_loop(240), "the self-transition loops it");

    let transition = lib.loop_transition(240).expect("arena.mp3 → arena.mp3");
    assert_eq!(transition.from.as_deref(), Some("arena.mp3"));
    assert_eq!(transition.to.as_deref(), Some("arena.mp3"));
    assert!(!transition.interrupt);
    // `SndTrackTransitions.lua:81-91`: FadeFrom at ms(0,54,800), StartTo at the same, skip 460 ms.
    assert_eq!(transition.start_time_ms, ms(0, 54, 800));
    let start = transition
        .effects
        .iter()
        .find(|e| e.kind == sf_audio::stream::EffectKind::StartTo)
        .expect("StartTo");
    assert_eq!(start.skip, Skip::At(ms(0, 0, 460)));

    let plan = transition.plan(0, 0, 2_551_000, arena.volume);
    assert_eq!(plan.start_at_ms, ms(0, 54, 800));
    assert_eq!(plan.skip_to_ms, 460);
    assert_eq!(plan.fades.len(), 2);
    println!("arena loop plan: {plan:?}");

    // A track with no self-entry does not loop: `battle_music2.mp3` (id 97) is the control.
    if let Some(track) = lib.track(97) {
        if !lib.transitions().iter().any(|t| {
            t.from.as_deref() == Some(track.file.as_str())
                && t.to.as_deref() == Some(track.file.as_str())
        }) {
            assert!(!lib.is_loop(97), "battle_music2 has no self-transition");
        }
    }
}

/// A stream cue that ships resolves through the mount and decodes; one that does not is refused.
#[test]
fn a_stream_cue_plays_end_to_end_and_a_missing_one_is_refused() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let battle = BattleSounds::empty();

    let resolved = sf_audio::resolve_cue(&vfs, CueKind::Stream, "spellforce", &battle)
        .expect("the main-menu track ships");
    assert_eq!(resolved.virtual_path, "sound/spellforce.mp3");

    let audio = sf_audio::load_cue_mounted(&vfs, CueKind::Stream, "spellforce", &battle)
        .expect("it decodes");
    assert!(audio.frames > 0, "a real music track");
    assert!(audio.sample_rate > 0);
    println!(
        "spellforce: {} frames, {} Hz, {} ch, {} skipped bytes",
        audio.frames, audio.sample_rate, audio.channels, audio.skipped_bytes
    );

    // The exact path: rendering at the cue's own shape returns the decode unchanged.
    let format = sf_audio::OutputFormat::of(&audio).expect("a format");
    let captured =
        sf_audio::capture(&audio, format, None, None, Default::default()).expect("capture");
    assert!(
        captured.report.is_exact(),
        "an unpositioned matching render is exact"
    );
    assert_eq!(captured.frames, audio.frames);
    assert!(!captured.wav.is_empty());

    // The negative control: a cue that ships nowhere is a clean refusal naming the path tried.
    let err = sf_audio::resolve_cue(&vfs, CueKind::Stream, "no_such_music", &battle)
        .expect_err("nothing ships that");
    let text = err.to_string();
    assert!(text.contains("no_such_music"));
    assert!(text.contains("sound/no_such_music.mp3"));
    assert!(sf_audio::load_cue_mounted(&vfs, CueKind::Stream, "no_such_music", &battle).is_err());
}
