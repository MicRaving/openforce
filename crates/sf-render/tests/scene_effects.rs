// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene's own effects (lane vis-objects2-r50) evaluate to what their scripts draw: the rally
//! click's `RallyFade` (RTS-01-43) and the ground click's `Cursor` dust (EFFECT-02-16). Skips
//! without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::effects::movie::Frame;
use sf_render::effects::{evaluate, Draw, EffectInstance, EffectLibrary, Emitted, Placement};
use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn instance(object: usize, begin: f32, end: f32, power: f32) -> EffectInstance {
    EffectInstance {
        object,
        key: 11,
        begin,
        end,
        power,
        alpha: 1.0,
        kind: 0,
        line: 0,
        target: Placement::Point(Frame::at([100.0, 100.0, 5.0])),
        source: None,
    }
}

/// The ground wave's draws at `t` seconds into a `RallyFade` played from 0 to 2 s.
fn wave_at<'a>(lib: &'a EffectLibrary, object: usize, t: f32) -> Vec<Draw<'a>> {
    let floor = |_: f32, _: f32| 5.0;
    let mut out = Emitted::default();
    evaluate(lib, &instance(object, 0.0, 2.0, 1.0), t, &floor, &mut out);
    out.draws
        .into_iter()
        .filter(|d| matches!(d, Draw::Decal { .. }))
        .collect()
}

#[test]
fn the_rally_fade_lays_its_ground_wave_and_lets_it_go() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let fade = lib.named("RallyFade").expect("RallyFade resolves");
    // The wave: `groundwave`, alpha 0.4 -> 0 and scale 0.1 -> 3 over its first second.
    let early = wave_at(&lib, fade, 0.1);
    let late = wave_at(&lib, fade, 0.6);
    for d in early.iter().chain(&late) {
        eprintln!("{d:?}");
    }
    let alpha_scale = |draws: &[Draw<'_>]| match draws.first() {
        Some(Draw::Decal { frame, colour, .. }) => (colour[3], frame.axis_length(0)),
        _ => panic!("the wave draws one decal: {draws:?}"),
    };
    let (a0, s0) = alpha_scale(&early);
    let (a1, s1) = alpha_scale(&late);
    assert!(a0 > a1 && a1 > 0.0, "the wave fades: {a0} -> {a1}");
    assert!(s1 > s0, "the wave grows: {s0} -> {s1}");
    // Past its second the wave is gone (its colour clamps at alpha 0, which the batch skips);
    // the flag skin is the scene's node, not a draw here.
    let over = wave_at(&lib, fade, 1.5);
    assert!(
        over.iter()
            .all(|d| matches!(d, Draw::Decal { colour, .. } if colour[3] <= 0.0)),
        "the wave is over: {over:?}"
    );
}

/// The ground click's dust (`Cursor`, 2001; EFFECT-02-16): a dust cloud, a burst of stones
/// and a dark disc over the 1.0 s window the move tool hands the client effect list
/// (`object_effect_init.lua` "cursor").
#[test]
fn the_cursor_puff_draws_its_cloud_stones_and_disc_inside_its_window() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let cursor = lib.named("Cursor").expect("Cursor resolves");
    let floor = |_: f32, _: f32| 5.0;
    let draws_at = |t: f32| {
        let mut out = Emitted::default();
        evaluate(&lib, &instance(cursor, 0.0, 1.0, 1.0), t, &floor, &mut out);
        out.draws
    };
    // Early: the dark disc decal and the cloud/stones draw.
    let early = draws_at(0.2);
    for d in &early {
        eprintln!("{d:?}");
    }
    assert!(!early.is_empty(), "the puff draws inside its window");
    let disc_alpha = |draws: &[Draw<'_>]| {
        draws
            .iter()
            .filter_map(|d| match d {
                Draw::Decal { colour, .. } => Some(colour[3]),
                _ => None,
            })
            .next()
            .expect("the dark disc draws")
    };
    let a0 = disc_alpha(&early);
    // Late in the window the disc has faded toward its max (alpha 0 over 1 s, clamped).
    let late = draws_at(0.85);
    let a1 = disc_alpha(&late);
    assert!(a0 > a1, "the disc fades: {a0} -> {a1}");
}
