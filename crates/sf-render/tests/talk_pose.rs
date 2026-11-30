// SPDX-License-Identifier: GPL-3.0-or-later
//! A speaking figure's talk movie moves its upper body over planted feet. Skips without
//! `SPELLFORCE_INSTALL`.
//!
//! The engine drives every bone with the movie's own keys (0x00ADFCF0, 0x00ADADF0;
//! RENDER-06-FIGURES): the talk movies move the root under the swaying body so the feet stay
//! where they are. Round 47 pinned the root's position to the bind pose and kept its rotation,
//! which pivoted the body at the pelvis: the legs rocked over the ground and the upper body
//! stood still (measured on the hero's `talk3`: feet 0.165, head 0.031 of a 1.95 figure).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::figure_anim::ClipKind;
use sf_render::{Art, FigureModel, HeroLook, RestPose};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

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

fn figures() -> Vec<(&'static str, Figure)> {
    let unit = |id: u16| Figure {
        owner: 1,
        unit_id: id,
        ..Figure::default()
    };
    vec![
        ("hero", hero()),
        ("unit 1", unit(1)),
        ("unit 120", unit(120)),
        ("caster 497", unit(497)),
        ("Rohen 1377", unit(1377)),
    ]
}

fn centroid(v: &[sf_render::scene::Vertex], set: &[usize]) -> [f32; 3] {
    let mut s = [0.0f32; 3];
    for &i in set {
        for (sum, c) in s.iter_mut().zip(v[i].position) {
            *sum += c;
        }
    }
    let n = set.len().max(1) as f32;
    s.map(|c| c / n)
}

/// The largest distance a centroid travels from its first position over the clip.
fn travel(model: &FigureModel, kind: ClipKind, variant: u8, set: &[usize]) -> f32 {
    let Some((_, clip)) = model.clip_variant(kind, variant) else {
        return 0.0;
    };
    let pose = |t: f32| {
        model.pose_variant_carry_rest(
            Some((kind, variant, t)),
            None,
            0.0,
            None,
            RestPose::default(),
        )
    };
    let first = centroid(&pose(0.0), set);
    (0..=40)
        .map(|k| {
            let c = centroid(&pose(clip.duration * k as f32 / 40.0), set);
            ((c[0] - first[0]).powi(2) + (c[1] - first[1]).powi(2) + (c[2] - first[2]).powi(2))
                .sqrt()
        })
        .fold(0.0, f32::max)
}

#[test]
fn a_talking_figure_keeps_its_feet_and_moves_its_upper_body() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut checked = 0;
    for (label, figure) in figures() {
        let Some(recipe) = art.dress(&figure, HeroLook::default()) else {
            continue;
        };
        let Ok(model) = FigureModel::load(&art, &recipe) else {
            continue;
        };
        // Feet and head picked on the standing idle's first frame (y up after the pose).
        let still = model.pose_blended_carry_rest(
            Some((ClipKind::Idle, 0.0)),
            None,
            0.0,
            None,
            RestPose::default(),
        );
        let (lo, hi) = still
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |a, v| {
                (a.0.min(v.position[1]), a.1.max(v.position[1]))
            });
        let h = hi - lo;
        let feet: Vec<usize> = (0..still.len())
            .filter(|&i| still[i].position[1] < lo + 0.08 * h)
            .collect();
        let head: Vec<usize> = (0..still.len())
            .filter(|&i| still[i].position[1] > hi - 0.15 * h)
            .collect();
        // The plain idle stands the same way (the baseline the talk movies are judged against).
        // A dialog's listener stands in the plain idle (`kDrwAnimTalkIdle = "idle"`,
        // vis-fig-r50): the same clip, so the same pose.
        let idle_pose = |kind: ClipKind| {
            model.pose_blended_carry_rest(Some((kind, 0.7)), None, 0.0, None, RestPose::default())
        };
        assert_eq!(
            model.clip_duration(ClipKind::TalkIdle),
            model.clip_duration(ClipKind::Idle),
            "{label}: the listener plays the idle"
        );
        let (a, b) = (idle_pose(ClipKind::TalkIdle), idle_pose(ClipKind::Idle));
        assert!(
            a.iter().zip(&b).all(|(p, q)| p.position == q.position),
            "{label}: the listener's pose is the idle's"
        );
        // Every talk variant the library ships (0x008AEDD0 picks among them).
        let movies = (0..model.variant_count(ClipKind::Talk).max(1))
            .map(|v| (ClipKind::Talk, v as u8))
            .chain([(ClipKind::TalkIdle, 0), (ClipKind::Idle, 0)]);
        for (kind, variant) in movies {
            let Some((resolved, _)) = model.clip_variant(kind, variant) else {
                continue;
            };
            let f = travel(&model, kind, variant, &feet);
            let u = travel(&model, kind, variant, &head);
            eprintln!(
                "{label} {kind:?}#{variant}->{resolved:?}: height {h:.3}, feet travel {f:.4}, head travel {u:.4}"
            );
            checked += 1;
            assert!(
                f < 0.03 * h,
                "{label} {kind:?}: the feet slide {f:.4} (height {h:.3}); they stay planted"
            );
            assert!(
                f <= u,
                "{label} {kind:?}: the feet ({f:.4}) move more than the head ({u:.4})"
            );
        }
    }
    eprintln!("checked {checked} talk clips");
}
