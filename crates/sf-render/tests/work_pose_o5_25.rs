// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-25 (RTS-01-97): every race's worker, in every object-work job its library plays, against
//! every target look of the job's kind, from every one of the eight neighbour cells: the drawn
//! place stays within the clamp of its cell, the figure faces the target (its posed tool tip on
//! the line to the target), and at the hit frame the posed tip meets the target's surface. And
//! every building kind whose skeleton carries work bones places its worker on a finite bone by
//! the building. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::neg_cmp_op_on_partial_ord
)]

use sf_game::rts::objects::Deposit;
use sf_game::Figure;
use sf_render::figure_anim::ClipKind;
use sf_render::objects::ObjectLibrary;
use sf_render::std_camera::CELL_SIZE;
use sf_render::work_pose as wp;
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The job, a building the job's worker works for (its tools: `work_tools`), and the deposits it
/// works (`None`: a corpse, a figure target without a mesh).
const JOBS: [(u16, u8, &[Deposit]); 8] = [
    (26, 4, &[Deposit::Tree]),
    (35, 7, &[Deposit::Stone]),
    (113, 0x0E, &[Deposit::Iron, Deposit::Moonsilver]),
    (98, 0x0A, &[Deposit::Fish]),
    (54, 0x10, &[Deposit::AriaSpring, Deposit::LenyaHerb]),
    (60, 0x21, &[Deposit::BerryBush]),
    (122, 9, &[]),
    (87, 0x52, &[]),
];

/// How close the posed tip comes to the surface it should meet (metres).
const TOLERANCE: f32 = 0.12;

fn worker(art: &Art, race: u8, building: u8) -> Option<FigureModel> {
    let mut f = Figure {
        race,
        ..Figure::default()
    };
    f.job.task = 3;
    let body = sf_game::rts::workers::worker_body(f.race);
    sf_game::rts::workers::dress_worker(&mut f, body, true);
    let (hand, ranged) = sf_game::rts::workers::work_tools(building, race, race)
        .unwrap_or((sf_game::rts::workers::HAND_TOOL, 0));
    for (slot, column) in [
        (sf_game::units::MELEE_SLOT, hand),
        (sf_game::units::RANGED_SLOT, ranged),
    ] {
        if let Some(s) = f.equipment.get_mut(slot) {
            *s = sf_game::rts::workers::tool(race, column);
        }
    }
    let recipe = art.dress(&f, HeroLook::default())?;
    FigureModel::load(art, &recipe).ok()
}

/// The posed tip at the hit frame, the figure on `point` (cells) facing `heading`: the tool
/// vertex (or the hand) farthest along the line the reach points, in game metres.
fn posed_tip(
    model: &FigureModel,
    kind: ClipKind,
    r: &wp::Reach,
    point: [f32; 2],
    heading: f32,
) -> [f32; 3] {
    // The measure's tip is the farthest along the figure's own facing.
    let (dy, dx) = heading.sin_cos();
    let origin = [point[0] * CELL_SIZE, point[1] * CELL_SIZE];
    let tools = model.hand_tool_ranges();
    if tools.is_empty() {
        let p = model.bone_points(
            Some(kind),
            r.seconds,
            &[sf_render::BoneLookup::Name(" R Hand")],
        )[0]
        .unwrap();
        // Mesh space faces game +y: turn by heading - MESH_FORWARD_YAW.
        let (s, c) = (heading - sf_render::figure_model::MESH_FORWARD_YAW).sin_cos();
        return [
            origin[0] + p[0] * c - p[1] * s,
            origin[1] + p[0] * s + p[1] * c,
            p[2],
        ];
    }
    let posed = model.pose(Some(kind), r.seconds, heading);
    tools
        .iter()
        .flat_map(|range| posed[range.clone()].iter())
        .map(|v| {
            [
                origin[0] + v.position[0],
                origin[1] + v.position[2],
                v.position[1],
            ]
        })
        .max_by(|a, b| {
            let pa = (a[0] - origin[0]) * dx + (a[1] - origin[1]) * dy;
            let pb = (b[0] - origin[0]) * dx + (b[1] - origin[1]) * dy;
            pa.total_cmp(&pb)
        })
        .unwrap()
}

#[test]
fn every_worker_meets_every_target_kind_from_every_side() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut checked = 0usize;
    let mut clamped = 0usize;
    let mut worst: f32 = 0.0;
    let mut slowest = std::time::Duration::ZERO;
    let mut slowest_surface = std::time::Duration::ZERO;
    let mut lines = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    macro_rules! check {
        ($ok:expr, $($msg:tt)+) => {
            if !$ok {
                failures.push(format!($($msg)+));
            }
        };
    }
    for race in 1..=6u8 {
        for (job, building, deposits) in JOBS {
            let Some(model) = worker(&art, race, building) else {
                continue;
            };
            let kind = ClipKind::Work(job);
            if !model.clip_kinds().contains(&kind) {
                continue;
            }
            let began = std::time::Instant::now();
            let reach = wp::measure_reach(&model, kind)
                .unwrap_or_else(|| panic!("race {race} job {job}: no reach measured"));
            // The one-off cost of a (model, clip) the first time a worker shows (a frame hitch
            // once per kind): reported, and bounded well under a second.
            let spent = began.elapsed();
            slowest = slowest.max(spent);
            assert!(
                spent < std::time::Duration::from_secs(1),
                "race {race} job {job}: the reach took {spent:?}"
            );
            lines.push(format!(
                "race {race} job {job:3}: forward {:.2} side {:+.2} height {:.2} at {:.2}s ({})",
                reach.forward,
                reach.side,
                reach.height,
                reach.seconds,
                if reach.tool { "tool" } else { "hand" }
            ));
            // The target looks: every object row of the deposits' ranges (first step), or a
            // target without a mesh (a corpse).
            let mut targets: Vec<(u16, Vec<sf_render::scene::Mesh>)> = library
                .object_rows()
                .map(|(id, _)| id)
                .chain(0x80..0x780)
                .filter(|id| Deposit::of_type(*id).is_some_and(|d| deposits.contains(&d)))
                .collect::<std::collections::BTreeSet<u16>>()
                .into_iter()
                .map(|id| (id, wp::target_meshes(&art, &library, id, 0)))
                .filter(|(_, meshes)| !meshes.is_empty())
                .collect();
            if deposits.is_empty() || targets.is_empty() {
                targets.push((0, Vec::new()));
            }
            for (look, meshes) in &targets {
                for d in 0..8u8 {
                    let (dx, dy) = sf_game::Direction::new(d).delta();
                    let target = [50.0, 50.0];
                    let cell = [50.0 + dx as f32, 50.0 + dy as f32];
                    let bearing = (dy as f32).atan2(dx as f32);
                    let began = std::time::Instant::now();
                    let radius = &wp::surface_distance(meshes, 1.0, 0.0, reach.height, bearing);
                    slowest_surface = slowest_surface.max(began.elapsed());
                    let (point, heading) =
                        wp::object_place(cell, target, Some(reach), *radius, 0.5).unwrap();
                    let free = {
                        // The place the rule wants, before the clamp.
                        let len = (radius + reach.length()) / CELL_SIZE;
                        let ul = (dx as f32).hypot(dy as f32);
                        let want = [
                            target[0] + dx as f32 / ul * len,
                            target[1] + dy as f32 / ul * len,
                        ];
                        (want[0] - cell[0]).abs() <= wp::reach_clamp(&reach)
                            && (want[1] - cell[1]).abs() <= wp::reach_clamp(&reach)
                    };
                    // Reachable: within the clamp of its own cell.
                    assert!(
                        (point[0] - cell[0]).abs() <= wp::reach_clamp(&reach) + 1e-4
                            && (point[1] - cell[1]).abs() <= wp::reach_clamp(&reach) + 1e-4,
                        "race {race} job {job} look {look:#x} dir {d}: {point:?} off {cell:?}"
                    );
                    let tip = posed_tip(&model, kind, &reach, point, heading);
                    let t = [target[0] * CELL_SIZE, target[1] * CELL_SIZE];
                    let (vx, vy) = (tip[0] - t[0], tip[1] - t[1]);
                    let off_line = {
                        // The tip's distance from the line target -> figure.
                        let (ux, uy) = (point[0] * CELL_SIZE - t[0], point[1] * CELL_SIZE - t[1]);
                        let ul = ux.hypot(uy);
                        (vx * uy - vy * ux).abs() / ul
                    };
                    let gap = (vx.hypot(vy) - radius).abs();
                    check!(
                        off_line < TOLERANCE,
                        "race {race} job {job} look {look:#x} dir {d}: the tip is {off_line:.3} m \
                         beside the target"
                    );
                    if free {
                        worst = worst.max(gap.max(off_line));
                        check!(
                            gap < TOLERANCE,
                            "race {race} job {job} look {look:#x} dir {d}: the tip is {gap:.3} m \
                             from the surface (at {radius:.2})"
                        );
                    } else {
                        // The clamp holds the figure on its side of the cell: the tip is inside
                        // the target's outline (a wide bush, a low crown), never short of it.
                        clamped += 1;
                        check!(
                            vx.hypot(vy) <= radius + TOLERANCE,
                            "race {race} job {job} look {look:#x} dir {d}: clamped and short \
                             (tip {:.2} m, surface {radius:.2} m)",
                            vx.hypot(vy)
                        );
                    }
                    checked += 1;
                }
            }
        }
    }
    for l in &lines {
        eprintln!("{l}");
    }
    eprintln!("{checked} placements ({clamped} held by the clamp), worst free gap {worst:.3} m");
    eprintln!(
        "slowest one-off reach measurement: {slowest:?}; slowest surface ray walk (cached per \
         look and bearing in `WorkPoses`): {slowest_surface:?}"
    );
    for f in failures.iter().take(60) {
        eprintln!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} placements fail", failures.len());
    assert!(checked > 1000, "only {checked} placements checked");
}

/// The building side: every building kind the library draws whose skeletons carry work bones
/// gets its worker placed on a finite point within a few cells of the anchor (0x007DCC30), and the
/// door dwell's path ends there (0x007DC850).
#[test]
fn every_building_with_work_bones_places_its_worker_on_the_last() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut with = 0;
    for kind in 0..=u8::MAX {
        let Some(row) = library.building(kind) else {
            continue;
        };
        let bones = wp::work_bones(&art, &row.meshes);
        if bones.is_empty() {
            continue;
        }
        with += 1;
        let frame = sf_render::building_effects::turn_y(0.0);
        let wp::WorkPlace::Stand {
            point,
            heading,
            height,
        } = wp::building_place(&frame, &bones, [0.0, 0.0])
        else {
            panic!("kind {kind}: not a stand");
        };
        eprintln!(
            "kind {kind:3} {:?}: {} bones, last at ({:+.2}, {:+.2}) cells, height {:.2} m, heading {:+.0} deg",
            row.meshes.first(),
            bones.len(),
            point[0],
            point[1],
            height.unwrap_or(f32::NAN),
            heading.to_degrees()
        );
        assert!(
            point.iter().all(|c| c.is_finite() && c.abs() < 8.0),
            "kind {kind}: {point:?}"
        );
        assert!(heading.is_finite());
        let wp::WorkPlace::Path { points } =
            wp::enter_path(&frame, &bones, [0.0, -3.0], 0.0).unwrap()
        else {
            panic!()
        };
        let (end, _) = wp::along(&points, 1.0).unwrap();
        assert!((end[0] - point[0]).abs() < 1e-4 && (end[1] - point[1]).abs() < 1e-4);
    }
    eprintln!("{with} building kinds with work bones");
    assert!(with >= 20, "only {with} building kinds carry work bones");
}
