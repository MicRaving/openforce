// SPDX-License-Identifier: GPL-3.0-or-later
//! A dead figure's rest pose on the real models (FIG-JOB-14, ours). Skips without
//! `SPELLFORCE_INSTALL`.
//!
//! The engine holds the die clip's last frame on a corpse (0x007DAB80 draws jobs 0x73, 0x7C and
//! 0x89 with clip 0x29). The rest pose adds a roll about the body's long axis and a few
//! centimetres of slide; these checks prove that a real model's resting body touches the ground
//! and stays low, and that the eight blow directions give different rest poses.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::corpse::CorpsePose;
use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::figure_motion::corpse_rest;
use sf_render::{Art, ClipKind, FigureModel, HeroLook};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// T-001's default hero kit (a dagger and an apprentice robe) standing in the field.
fn hero() -> Figure {
    let mut equipment = [0u16; 16];
    equipment[1] = 684;
    equipment[2] = 578;
    Figure {
        equipment,
        melee: Weapon {
            kind: 3,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}

fn corpse(fall: u8, roll: i16) -> CorpsePose {
    CorpsePose {
        fall,
        roll,
        yaw: 0,
        slide: (0, 0),
        settle_ticks: 6,
        settle_from: 0,
        push: (0, 0),
        rest_cell: sf_game::Cell::new(0, 0),
    }
}

fn low(vertices: &[sf_render::scene::Vertex]) -> f32 {
    vertices
        .iter()
        .map(|v| v.position[1])
        .fold(f32::INFINITY, f32::min)
}

fn high(vertices: &[sf_render::scene::Vertex]) -> f32 {
    vertices
        .iter()
        .map(|v| v.position[1])
        .fold(f32::NEG_INFINITY, f32::max)
}

fn centre(vertices: &[sf_render::scene::Vertex]) -> [f32; 2] {
    let n = vertices.len().max(1) as f32;
    let mut sum = [0.0f32; 2];
    for v in vertices {
        sum[0] += v.position[0];
        sum[1] += v.position[2];
    }
    [sum[0] / n, sum[1] / n]
}

#[test]
fn a_real_model_rests_on_the_ground_in_every_fall_direction() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let recipe = art.dress(&hero(), HeroLook::default()).unwrap();
    let model = FigureModel::load(&art, &recipe).unwrap();
    let Some((_, clip)) = model.clip(ClipKind::Die) else {
        eprintln!("skipped: the hero's model ships no die clip");
        return;
    };
    let height = model.height();
    assert!(height > 0.5, "the hero model has a height: {height}");
    let mut centres = Vec::new();
    for fall in 0..8u8 {
        let (yaw, rest) = corpse_rest(&corpse(fall, 78), 0.0, 6);
        let out = model.pose_blended_carry_rest(
            Some((ClipKind::Die, clip.duration)),
            None,
            yaw,
            None,
            rest,
        );
        let low = low(&out);
        assert!(
            low.abs() < 1e-3,
            "fall {fall}: the lowest point is on the ground, not {low}"
        );
        assert!(
            high(&out) < height * 0.8,
            "fall {fall}: the body still stands, top {} of {height}",
            high(&out)
        );
        centres.push(centre(&out));
    }
    // Different blow directions give different rest poses: not one pose turned around a little.
    let mut farthest = 0.0f32;
    for a in &centres {
        for b in &centres {
            farthest = farthest.max((a[0] - b[0]).hypot(a[1] - b[1]));
        }
    }
    assert!(
        farthest > 0.4,
        "the rest poses barely differ: centres {centres:?}"
    );
}

#[test]
fn the_slide_is_a_few_centimetres_inside_the_cell() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let recipe = art.dress(&hero(), HeroLook::default()).unwrap();
    let model = FigureModel::load(&art, &recipe).unwrap();
    let Some((_, clip)) = model.clip(ClipKind::Die) else {
        eprintln!("skipped: the hero's model ships no die clip");
        return;
    };
    // A seeded pose's slide, drawn at its rest.
    let pose = CorpsePose::seed(&hero(), Some(sf_game::Cell::new(3, 4)), 12);
    let (yaw, rest) = corpse_rest(&pose, 0.0, 12 + u64::from(pose.settle_ticks));
    let slid =
        model.pose_blended_carry_rest(Some((ClipKind::Die, clip.duration)), None, yaw, None, rest);
    let still = model.pose_blended_carry_rest(
        Some((ClipKind::Die, clip.duration)),
        None,
        yaw,
        None,
        sf_render::RestPose {
            slide: [0.0, 0.0],
            ..rest
        },
    );
    for (a, b) in slid.iter().zip(&still) {
        let dx = a.position[0] - b.position[0];
        let dz = a.position[2] - b.position[2];
        assert!((dx - rest.slide[0]).abs() < 1e-4);
        assert!((dz - rest.slide[1]).abs() < 1e-4);
    }
    let len = rest.slide[0].hypot(rest.slide[1]);
    assert!(len > 0.02, "the corpse slides at all: {len} m");
    assert!(
        len < sf_render::std_camera::CELL_SIZE / 4.0,
        "the corpse stays within its cell: {len} m"
    );
}
