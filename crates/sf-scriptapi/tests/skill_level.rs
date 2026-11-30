// SPDX-License-Identifier: GPL-3.0-or-later
//! SPAWN-005 / SCRIPT-006 (`HardMode`, `SkillLevel`): a single-player session gives the Lua global
//! `SkillLevel` the game's skill byte (0x008D13D0: `LoadAll` step 1; SCRIPT-01-02). A campaign game
//! carries 0 (the assert 0x00591010 "We are not in FreeGame, so difficultylvl must be 0"), so
//! `GdsBase.lua`'s one-time skill event sets `GDS_SkillEasy` and clears the other two, and the RTS
//! spawn system's `HardMode` stays FALSE. Spec SCRIPT-02-31.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use sf_scriptapi::ScriptApi;

#[test]
fn a_campaign_game_runs_the_scripts_at_skill_level_zero() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let mut api = ScriptApi::new(&install, 2).expect("script host");
    api.load(&[]);
    let out = api
        .eval("return tostring(SkillLevel) .. ',' .. tostring(SkillEasy) .. ',' .. tostring(HardMode)")
        .expect("the globals read");
    let text = match out.first() {
        Some(sf_lua::Value::Str(s)) => String::from_utf8_lossy(s).into_owned(),
        other => panic!("unexpected {other:?}"),
    };
    // HardMode is the spawn system's own global: FALSE (nil is the value of `FALSE` in the Lua
    // defines) when SkillLevel is not SkillHard.
    assert!(text.starts_with("0,0,"), "SkillLevel 0 = SkillEasy: {text}");
    assert!(
        !text.ends_with("true") && !text.ends_with(",1"),
        "HardMode stays off at skill 0: {text}"
    );
}
