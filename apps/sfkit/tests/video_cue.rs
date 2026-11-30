// SPDX-License-Identifier: GPL-3.0-or-later
//! `video.cue`: a cutscene named the way the **game** names it (wave AL-11's cue, wired here).
//!
//! The mapping is the engine's, measured from the shipped binary and pinned in
//! `sf_script::cutscene_cue` (`evidence/wave-al-11-cue.md`): a 0-based campaign slot plus
//! `intro`/`outro` reaches the six campaign movies, `credits` is a plain name, and the
//! `prelude` slot has no file in v1.66. This suite pins the command to that table:
//!
//! * the published trigger enum is the engine's eight, in the engine's order (an explicit table
//!   is written in the test, so a drifting table fails rather than agreeing with itself);
//! * every trigger resolves to the file the cue lane pinned - 7 of 7, each once;
//! * `prelude` and an out-of-range slot are refused **by name**, and a refusal never names a
//!   playable file;
//! * a wrong slot picks a different file, so the table is exercised rather than bypassed;
//! * a trigger's identifier is a name that resolves back to that same trigger;
//! * on the real corpus, the trigger drives the play path: a matching trigger plays its own
//!   file, and a wrong slot is refused by the **container's frame count**, which is the
//!   evidence that the trigger, not the caller's stream, chose the expectation.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-vcue-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

fn ctx(root: &Path) -> sfkit::commands::Context {
    sfkit::commands::Context::new_cli(root.to_path_buf())
}

fn schema(id: &str) -> Value {
    let spec = sfkit::commands::by_id(id).unwrap_or_else(|| panic!("{id} is registered"));
    serde_json::from_str(spec.params).expect("its schema is JSON")
}

/// The engine's eight triggers, written out here: the test's own table, not the crate's.
const ENGINE_TRIGGERS: [&str; 8] = [
    "campaign:0:intro",
    "campaign:0:outro",
    "campaign:1:intro",
    "campaign:1:outro",
    "campaign:2:intro",
    "campaign:2:outro",
    "credits",
    "prelude",
];

// ---- the command surface --------------------------------------------------------------------

#[test]
fn the_command_publishes_the_engines_eight_triggers_and_no_second_name() {
    let params = schema("video.cue");
    let published: Vec<&str> = params["properties"]["trigger"]["enum"]
        .as_array()
        .expect("the trigger is an enum")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        published, ENGINE_TRIGGERS,
        "the published enum is the engine's"
    );

    // And it is still the engine's own table: a trigger the mapping gains or loses must move
    // both. This is the teeth against a hand-written enum drifting away from the code.
    let engine: Vec<String> = sf_script::cutscene_cue::triggers()
        .iter()
        .map(sf_script::cutscene_cue::CutsceneTrigger::identifier)
        .collect();
    assert_eq!(
        published,
        engine.iter().map(String::as_str).collect::<Vec<_>>(),
        "the enum drifted from sf_script::cutscene_cue"
    );

    // One name only: the trigger is the name, so there is no cue to disagree with it.
    assert_eq!(params["required"], json!(["trigger", "video"]));
    assert!(
        params["properties"].get("cue").is_none(),
        "video.cue must not accept a cue as well as a trigger"
    );
    assert_eq!(params["additionalProperties"], json!(false));

    // Every other parameter it forwards is one `video.play` publishes, so the sibling hands the
    // play path no key the play path would refuse.
    let play = schema("video.play");
    for key in params["properties"].as_object().expect("properties").keys() {
        if key == "trigger" {
            continue;
        }
        assert!(
            play["properties"].get(key).is_some(),
            "video.cue forwards '{key}', which video.play does not accept"
        );
    }

    // The positive control: an unknown parameter is refused at the boundary, not ignored.
    let root = scratch("schema");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.cue",
        &json!({"trigger": "credits", "video": "x.av1", "cue": "credits.bik"}),
    )
    .expect_err("a second name is an unknown parameter");
    assert!(err.to_string().contains("unknown parameter 'cue'"), "{err}");
    let _ = std::fs::remove_dir_all(root);
}

// ---- the mapping, trigger by trigger -------------------------------------------------------

/// **The pin.** Every trigger resolves to the file the cue lane measured, and the file is one of
/// the seven the installation carries.
#[test]
#[ignore = "heavy: opens the real cutscenes, minutes"]
fn every_trigger_resolves_to_the_file_the_cue_lane_pinned() {
    // trigger, the engine's path, the installation's file name, the stem
    let expected = [
        ("campaign:0:intro", "videos\\intro", "intro.bik", "intro"),
        ("campaign:0:outro", "videos\\extro", "extro.bik", "extro"),
        ("campaign:1:intro", "videos\\intro2", "intro2.bik", "intro2"),
        ("campaign:1:outro", "videos\\extro2", "extro2.bik", "extro2"),
        ("campaign:2:intro", "videos\\intro3", "intro3.bik", "intro3"),
        ("campaign:2:outro", "videos\\extro3", "extro3.bik", "extro3"),
        ("credits", "videos\\credits", "credits.bik", "credits"),
    ];
    let mut reached: Vec<&str> = Vec::new();
    for (trigger, path, file_name, stem) in expected {
        let resolved =
            sfkit::video::resolve_trigger(trigger).unwrap_or_else(|e| panic!("{trigger}: {e}"));
        assert_eq!(resolved.file.relative_path(), path, "{trigger}");
        assert_eq!(resolved.file.file_name(), file_name, "{trigger}");
        assert_eq!(resolved.file.stem, stem, "{trigger}");
        // The presentation cue carries the same two facts, so a report and the run agree.
        assert_eq!(resolved.cue.trigger(), trigger, "{trigger}");
        assert_eq!(resolved.cue.relative_path(), path, "{trigger}");
        assert_eq!(resolved.cue.stem(), stem, "{trigger}");
        assert_eq!(resolved.trigger.identifier(), trigger, "{trigger}");
        // The cue lane's own pin of the seven: a stem outside it would be a file nobody measured.
        assert!(
            sf_testkit::cutscenes::by_name(stem).is_some(),
            "{stem} is not one of the seven pinned cutscenes"
        );
        reached.push(resolved.file.stem);
    }

    // 7 of 7, each exactly once: the set, not the count - a duplicate would collapse it.
    assert_eq!(reached.len(), 7);
    let mut distinct = reached.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        7,
        "a file was reached by two triggers: {reached:?}"
    );

    // The control that makes the set comparison meaningful: two entries that are the same stem
    // must collapse, so a duplicated trigger in the table above could not pass.
    let mut duplicate = vec!["intro", "intro"];
    duplicate.sort_unstable();
    duplicate.dedup();
    assert_eq!(duplicate.len(), 1);
}

/// **The prelude.** The engine has the slot; v1.66 ships no file for it, so it is refused by
/// name - at the resolution and at the command boundary.
#[test]
fn the_prelude_is_refused_by_name() {
    let err = sfkit::video::resolve_trigger("prelude").expect_err("no prelude.bik ships");
    let text = err.to_string();
    assert!(text.contains("prelude"), "{text}");
    assert!(text.contains("no prelude.bik"), "{text}");
    // A refusal must not name a file that could be played instead.
    assert!(!text.contains("videos\\"), "a refusal named a path: {text}");

    let root = scratch("prelude");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.cue",
        &json!({"trigger": "prelude", "video": "x.av1"}),
    )
    .expect_err("the command refuses the prelude");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(err.to_string().contains("no prelude.bik"), "{err}");
    let _ = std::fs::remove_dir_all(root);
}

/// **The slot.** A slot the game does not have is refused, and never falls back to the first
/// campaign's movie - which is what the shipped engine's own selector does.
#[test]
fn an_out_of_range_slot_is_refused_by_name_not_defaulted() {
    for slot in [3u16, 7, 255] {
        for part in ["intro", "outro"] {
            let trigger = format!("campaign:{slot}:{part}");
            let err = sfkit::video::resolve_trigger(&trigger)
                .expect_err("the game has three campaign slots");
            let text = err.to_string();
            assert!(
                text.contains(&format!("no such campaign slot: {slot}")),
                "{trigger}: {text}"
            );
            assert!(
                text.contains("the game has 3 slots, 0..2"),
                "{trigger}: {text}"
            );
            // No file, and no plausible-looking substitute either: a refusal names what was
            // asked for and why, never a path to play instead.
            assert!(!text.contains("videos\\"), "{trigger}: {text}");
            assert!(!text.contains(".bik"), "{trigger}: {text}");
        }
    }
}

/// **The grammar.** A name that is not one of the engine's triggers is refused with the accepted
/// names listed - there is no fuzzy match, no prefix match and no default.
///
/// `campaign:0:extro` is in the list on purpose: the *file* is `extro`, the *trigger* is
/// `outro` (the identifier a report prints), and one trigger has one name. Accepting both would
/// be two names for one cue, which is what the sibling command exists to avoid.
#[test]
fn an_unknown_trigger_is_refused_and_the_accepted_names_are_listed() {
    for name in [
        "epilogue",
        "campaign:0:extro",
        "campaign:1",
        "campaign:1:intro:twice",
        "campaign::intro",
        "campaign:x:intro",
        "Campaign:1:intro",
        "videos\\intro2",
    ] {
        let err =
            sfkit::video::parse_trigger(name).expect_err("only the engine's identifiers are names");
        let text = err.to_string();
        assert!(
            text.contains(&format!("unknown cutscene trigger '{name}'")),
            "{text}"
        );
        assert!(text.contains("accepted triggers:"), "{text}");
        assert!(text.contains("campaign:1:intro"), "{text}");
    }

    // The positive control on the same check: a real identifier does parse.
    assert!(sfkit::video::parse_trigger("campaign:1:intro").is_ok());
}

/// **The table is exercised, not bypassed.** A different slot names a different file, and a
/// slot's two movies are not each other.
#[test]
fn a_wrong_slot_picks_a_different_file() {
    let mut intros = Vec::new();
    let mut outros = Vec::new();
    for slot in 0..3u8 {
        let intro = sfkit::video::resolve_trigger(&format!("campaign:{slot}:intro"))
            .unwrap_or_else(|e| panic!("slot {slot} intro: {e}"));
        let outro = sfkit::video::resolve_trigger(&format!("campaign:{slot}:outro"))
            .unwrap_or_else(|e| panic!("slot {slot} outro: {e}"));
        assert_ne!(
            intro.file.stem, outro.file.stem,
            "slot {slot} opens and closes with the same movie"
        );
        // The campaign folder the same index selects is the corroboration that the slot is the
        // engine's own index, so a shifted table would show here as well. The folders are the
        // three the parent knowledge base records as the campaigns' save paths.
        let directory = intro
            .campaign_directory()
            .unwrap_or_else(|| panic!("slot {slot} has no campaign folder"));
        assert_eq!(
            directory,
            ["Campaign", "Campaign2", "Campaign3"][usize::from(slot)]
        );
        assert_eq!(outro.campaign_directory(), Some(directory));
        intros.push(intro.file.stem);
        outros.push(outro.file.stem);
    }
    assert_eq!(intros, vec!["intro", "intro2", "intro3"]);
    assert_eq!(outros, vec!["extro", "extro2", "extro3"]);
}

/// A report line is a **name**: the identifier a run prints resolves back to the same trigger.
#[test]
fn a_reported_identifier_is_a_name_that_resolves_back_to_the_same_trigger() {
    for trigger in sf_script::cutscene_cue::triggers() {
        let name = trigger.identifier();
        assert_eq!(
            sfkit::video::parse_trigger(&name).expect("its own identifier parses"),
            trigger
        );
        if let Ok(resolved) = sfkit::video::resolve_trigger(&name) {
            assert_eq!(
                resolved.cue.line(),
                format!("{name} -> {}", resolved.file.relative_path()),
                "the cue's line is the trigger, then the file"
            );
        }
    }
}

/// The report block says *why* the file: the trigger, its kind, the slot, the part, and the
/// campaign folder that index also selects.
#[test]
fn the_report_block_names_the_trigger_the_file_and_the_campaign_folder() {
    let report = sfkit::video::resolve_trigger("campaign:1:intro")
        .expect("slot 1 opens with intro2")
        .report();
    assert_eq!(report["trigger"], json!("campaign:1:intro"));
    assert_eq!(report["kind"], json!("campaign_slot"));
    assert_eq!(report["campaign_slot"], json!(1));
    assert_eq!(report["part"], json!("intro"));
    assert_eq!(report["campaign_directory"], json!("Campaign2"));
    assert_eq!(report["relative_path"], json!("videos\\intro2"));
    assert_eq!(report["file_name"], json!("intro2.bik"));
    assert_eq!(report["stem"], json!("intro2"));
    assert_eq!(report["line"], json!("campaign:1:intro -> videos\\intro2"));

    // A plain name carries no slot and no campaign folder - it is not a slot with a default.
    let credits = sfkit::video::resolve_trigger("credits")
        .expect("credits is a plain file name")
        .report();
    assert_eq!(credits["trigger"], json!("credits"));
    assert_eq!(credits["kind"], json!("file_name"));
    assert_eq!(credits["campaign_slot"], Value::Null);
    assert_eq!(credits["part"], Value::Null);
    assert_eq!(credits["campaign_directory"], Value::Null);
    assert_eq!(credits["relative_path"], json!("videos\\credits"));
}

// ---- on the real corpus: the trigger drives the play path -----------------------------------

fn videos_dir() -> Option<PathBuf> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ]
    .into_iter()
    .find(|dir| dir.join("intro3.bik").is_file())
}

/// Extract one cutscene's engine-side pair, so a play can be asked for it by trigger.
fn extract(root: &Path, stem: &str) -> (String, Option<String>) {
    let extracted = sfkit::commands::dispatch(
        &ctx(root),
        "video.extract",
        &json!({"cue": stem, "out_dir": "videos"}),
    )
    .unwrap_or_else(|e| panic!("extract {stem}: {e}"));
    let video = extracted["video"]
        .as_str()
        .expect("a video path")
        .to_string();
    let audio = extracted["audio"].as_str().map(str::to_string);
    (video, audio)
}

/// **The wire.** A campaign trigger plays the file it names, and the report says why; a wrong
/// slot is refused by the **container's** frame count, which is the trigger's expectation and
/// not the caller's.
#[test]
#[ignore = "heavy: decodes a real cutscene, up to 6 min"]
fn a_campaign_trigger_plays_its_own_file_and_a_wrong_slot_is_refused_by_the_frames() {
    let Some(_dir) = videos_dir() else {
        eprintln!("SKIP a_campaign_trigger: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP a_campaign_trigger: ffmpeg is absent");
        return;
    }
    let root = scratch("slot");
    // Slot 1's opening movie: `videos\intro2`, 1,566 frames.
    let (video, audio) = extract(&root, "intro2");
    let audio = audio.expect("intro2 carries audio");

    let played = sfkit::commands::dispatch(
        &ctx(&root),
        "video.cue",
        &json!({
            "trigger": "campaign:1:intro",
            "video": video,
            "audio": audio,
            "device": false,
            "realtime": false,
        }),
    )
    .expect("slot 1 opens with the streams of intro2");
    // `video.play`'s own top-level status distinguishes a device play from a rendered one; the
    // memory sink is the headless path, so the audio statement is the one that carries weight.
    assert_eq!(played["audio"]["status"], json!("rendered"));
    assert_eq!(played["audio"]["render_exact"], json!(true));
    assert_eq!(played["pacing"]["realtime"], json!(false));
    assert_eq!(played["cue"], json!("intro2"), "the play path read intro2");
    assert_eq!(played["cutscene"]["trigger"], json!("campaign:1:intro"));
    assert_eq!(played["cutscene"]["campaign_slot"], json!(1));
    assert_eq!(played["cutscene"]["campaign_directory"], json!("Campaign2"));
    assert_eq!(
        played["cutscene"]["relative_path"],
        json!("videos\\intro2"),
        "the report names the file the trigger resolved"
    );
    assert_eq!(played["container"]["frames"], json!(1_566));

    // The control: slot 0's opening movie is `intro`, 5,890 frames. The same streams cannot be
    // it, and the refusal names the container's frame count - so the trigger, not the caller,
    // chose the expectation.
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.cue",
        &json!({
            "trigger": "campaign:0:intro",
            "video": video,
            "audio": audio,
            "device": false,
            "realtime": false,
        }),
    )
    .expect_err("intro2's streams are not the first campaign's opening movie");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(
        err.to_string().contains("frames: container states 5890"),
        "{err}"
    );

    let _ = std::fs::remove_dir_all(root);
}

/// **The plain name.** `credits` is not a slot: it resolves by name, and it is the one silent
/// cutscene, so the play report carries no audio and still plays.
#[test]
#[ignore = "heavy: decodes a real cutscene, up to 6 min"]
fn credits_is_a_plain_name_and_plays_without_an_audio_track() {
    let Some(_dir) = videos_dir() else {
        eprintln!("SKIP credits: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP credits: ffmpeg is absent");
        return;
    }
    let root = scratch("credits");
    let (video, audio) = extract(&root, "credits");
    assert!(audio.is_none(), "credits is the silent cutscene");

    let played = sfkit::commands::dispatch(
        &ctx(&root),
        "video.cue",
        &json!({
            "trigger": "credits",
            "video": video,
            "device": false,
            "realtime": false,
        }),
    )
    .expect("credits plays without an audio stream");
    assert_eq!(played["status"], json!("played"));
    assert_eq!(played["cue"], json!("credits"));
    assert_eq!(played["cutscene"]["kind"], json!("file_name"));
    assert_eq!(
        played["cutscene"]["relative_path"],
        json!("videos\\credits")
    );
    assert_eq!(played["cutscene"]["campaign_slot"], Value::Null);
    assert_eq!(played["audio"]["status"], json!("none"));
    assert_eq!(played["container"]["frames"], json!(5_974));
    assert_eq!(played["container"]["audio"], json!(false));

    let _ = std::fs::remove_dir_all(root);
}
