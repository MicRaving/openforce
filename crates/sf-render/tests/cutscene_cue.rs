// SPDX-License-Identifier: GPL-3.0-or-later
//! The presentation half of the cutscene cue.
//!
//! The **mapping** lives in `sf_script::cutscene_cue` (the layer that knows the campaign table
//! and the script conditions). This test walks it: every trigger that names a shipped file
//! becomes a presentation cue with the trigger's own identifier and the engine's own path, and
//! every trigger that is refused by name never reaches the presentation at all.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::cutscene::CutsceneCue;
use sf_render::video::{run_video_bounded, VideoRunRequest};
use sf_script::cutscene_cue::{triggers, CutsceneTrigger};

#[test]
fn every_resolvable_trigger_becomes_a_presentation_cue() {
    let mut cues = 0usize;
    for trigger in triggers() {
        let Ok(file) = trigger.resolve() else {
            continue;
        };
        let cue = CutsceneCue::new(trigger.identifier(), file.relative_path())
            .expect("a resolved trigger becomes a cue");
        assert_eq!(cue.trigger(), trigger.identifier());
        assert_eq!(cue.relative_path(), file.relative_path());
        assert_eq!(cue.stem(), file.stem);
        assert_eq!(
            cue.line(),
            format!("{} -> {}", trigger.identifier(), file.relative_path())
        );
        cues += 1;
    }
    assert_eq!(cues, 7, "seven of the eight triggers name a shipped file");
}

#[test]
fn a_refused_trigger_never_reaches_the_presentation() {
    let refusal = CutsceneTrigger::Prelude
        .resolve()
        .expect_err("the shipped installation carries no prelude");
    let message = refusal.message();
    assert!(message.contains("prelude"));
    // The refusal is a sentence, not a file name: the presentation refuses it too, so a
    // refused trigger cannot be turned into a cue by accident.
    assert!(
        CutsceneCue::new(CutsceneTrigger::Prelude.identifier(), message).is_err(),
        "a refusal must not become a cue"
    );
}

#[test]
fn a_cue_without_a_trigger_is_refused() {
    let error = CutsceneCue::new("   ", "videos\\intro").expect_err("an empty trigger is refused");
    assert!(error.to_string().contains("trigger"), "{error}");
}

#[test]
fn a_cue_without_a_file_is_refused() {
    let error = CutsceneCue::new("campaign:0:intro", "").expect_err("an empty path is refused");
    assert!(error.to_string().contains("file name"), "{error}");
}

#[test]
fn the_presentation_report_names_the_cue() {
    let trigger = CutsceneTrigger::CampaignIntro { slot: 1 };
    let file = trigger.resolve().expect("slot 1 resolves");
    let cue = CutsceneCue::new(trigger.identifier(), file.relative_path()).expect("a cue");
    let (sender, receiver) = std::sync::mpsc::channel();
    drop(sender);
    let request = VideoRunRequest::new(receiver, 25.0, 0).with_cutscene(cue);
    let report = run_video_bounded(request).expect("the run reports");
    let named = report.cutscene.expect("the report names the cue");
    assert_eq!(named.trigger(), "campaign:1:intro");
    assert_eq!(named.relative_path(), "videos\\intro2");
    assert_eq!(named.stem(), "intro2");
}

#[test]
fn a_run_without_a_cue_reports_none() {
    let (sender, receiver) = std::sync::mpsc::channel();
    drop(sender);
    let request = VideoRunRequest::new(receiver, 25.0, 0);
    let report = run_video_bounded(request).expect("the run reports");
    assert!(
        report.cutscene.is_none(),
        "a stream no cue asked for names no cue"
    );
}
