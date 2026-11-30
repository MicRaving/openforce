// SPDX-License-Identifier: GPL-3.0-or-later
//! Phase-0 proof on the free game's statistics panel (`statistics.rs`, UiStatistics, UI-01-91c):
//! the tree's picture equals the legacy paint code's (whole and after every partial repaint of a
//! scripted run), every canvas pixel hits the same control with the same tip, and the hidden
//! benchmark times a mark + repaint against today's path. Needs the install and the corpus
//! (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`); skips without them.

use std::time::Instant;

use sf_render::hud::{Rect, Surface};

use super::verify::{compare, pointer_grid};
use super::Tree;
use crate::assets::AssetLoader;
use crate::skin::UiScale;
use crate::statistics::{StatAction, StatData, StatMode, StatRow, StatisticsPanel};
use crate::text::FontSet;
use crate::widget::{Screen, Widget};

const BLACK: [u8; 4] = [0, 0, 0, 255];

fn data() -> StatData {
    let row = |name: &str, team: u8, slot: u8, k: u32| StatRow {
        name: name.into(),
        team,
        slot,
        efficiency: 40 + k * 7,
        score: 1200 + k * 345,
        units: [10 + k, 3 * k, 5 + k, k, 20 + 2 * k],
        resources: [100 * k, 90 * k, 80 * k, 70 * k, 60 * k, 50 * k, 40 * k],
    };
    StatData {
        seconds: 3725,
        winner: Some("Rohen".into()),
        rows: vec![
            row("Rohen", 1, 0, 1),
            row("Lyrian", 1, 1, 2),
            row("Orc chief", 2, 2, 3),
            row("Troll", 2, 3, 4),
        ],
    }
}

/// The statistics panel with the legacy flat screen it used to own: the phase-0 proof drives the
/// `Screen<A>` adapter (`Tree::from_screen`, `sync_from_screen`) with it. The panel itself now
/// owns a tree (`statistics.rs`, UI-TREE-11).
struct LegacyPanel {
    panel: StatisticsPanel,
    screen: Screen<StatAction>,
}

impl LegacyPanel {
    fn screen(&self) -> &Screen<StatAction> {
        &self.screen
    }
    fn act(&mut self, action: StatAction) -> Option<crate::statistics::StatEvent> {
        let event = self.panel.act(action);
        self.screen = self.panel.legacy_screen();
        event
    }
    fn pointer_move(&mut self, x: i32, y: i32) {
        self.screen.pointer_move(x, y);
    }
    fn pointer_down(&mut self, x: i32, y: i32) {
        self.screen.pointer_down(x, y);
    }
    fn pointer_up(&mut self, x: i32, y: i32) -> Option<crate::statistics::StatEvent> {
        let action = self.screen.pointer_up(x, y)?;
        self.act(action)
    }
}

/// The panel over the install's art, and the loader for its fonts.
fn panel() -> Option<(LegacyPanel, AssetLoader)> {
    let (Ok(install), Ok(corpus)) = (
        std::env::var("SPELLFORCE_INSTALL"),
        std::env::var("SPELLFORCE_CORPUS"),
    ) else {
        eprintln!("skip: no install/corpus");
        return None;
    };
    let db = sf_data::Database::load(
        &std::path::Path::new(&install)
            .join("data")
            .join("GameData.cff"),
    )
    .ok()?;
    let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
    let panel = StatisticsPanel::new(&mut loader, &strings, data()).ok()?;
    let screen = panel.legacy_screen();
    Some((LegacyPanel { panel, screen }, loader))
}

fn fonts(loader: &mut AssetLoader, height: u32) -> FontSet {
    FontSet::load(loader, height, &[6, 7]).expect("menu fonts")
}

fn legacy_picture(screen: &Screen<StatAction>, fonts: &FontSet, w: u32, h: u32) -> Surface {
    crate::render_filling(screen, fonts, w, h)
        .expect("legacy")
        .0
}

fn tree_picture(tree: &Tree<StatAction>, fonts: &FontSet, w: u32, h: u32) -> Surface {
    let mut s = Surface::new(w, h).expect("surface");
    s.fill(BLACK);
    tree.draw_scaled(&mut s, fonts, UiScale::filling(w, h));
    s
}

/// The centre of a control, in canvas pixels.
fn centre(tree: &Tree<StatAction>, path: &str) -> (i32, i32) {
    let r = tree.find(path).expect(path).canvas_rect();
    (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
}

#[test]
fn statistics_tree_draws_the_legacy_pixels() {
    let Some((mut panel, mut loader)) = panel() else {
        return;
    };
    for (w, h) in [(1024, 768), (3840, 2160)] {
        let fonts = fonts(&mut loader, h);
        for mode in [StatMode::Overview, StatMode::Units, StatMode::Resources] {
            panel.act(StatAction::Mode(mode));
            let tree = Tree::from_screen(panel.screen());
            assert_eq!(tree.len(), panel.screen().widgets().len() + 1);
            let diff = compare(
                &tree_picture(&tree, &fonts, w, h),
                &legacy_picture(panel.screen(), &fonts, w, h),
            )
            .unwrap();
            eprintln!(
                "statistics {mode:?} at {w}x{h}: {} differing pixels",
                diff.differing
            );
            assert_eq!(diff.differing, 0, "{mode:?} at {w}x{h}: {diff:?}");
        }
    }
}

#[test]
fn statistics_partial_repaints_equal_a_whole_draw() {
    let Some((mut panel, mut loader)) = panel() else {
        return;
    };
    let (w, h) = (3840, 2160);
    let fonts = fonts(&mut loader, h);
    let scale = UiScale::filling(w, h);
    let mut tree = Tree::from_screen(panel.screen());
    assert_eq!(tree.take_damage(&fonts, scale), None);
    let mut kept = tree_picture(&tree, &fonts, w, h);
    let m1 = centre(&tree, "btMode1");
    let m2 = centre(&tree, "btMode2");
    let m0 = centre(&tree, "btMode0");
    let close = centre(&tree, "btClose");
    // The tree's own route fires what the legacy screen fires.
    let mut probe = tree.clone();
    assert_eq!(
        probe.click(m1.0, m1.1),
        Some(StatAction::Mode(StatMode::Units))
    );
    assert_eq!(probe.click(close.0, close.1), Some(StatAction::Close));
    assert_eq!(probe.click(5, 5), None);
    // (x, y, 0 move / 1 down / 2 up)
    let script = [
        (m1, 0),
        (m1, 1),
        (m1, 2),
        (m2, 0),
        (m2, 1),
        (m2, 2),
        (close, 0),
        ((600, 700), 0),
        (m0, 0),
        (m0, 1),
        (m0, 2),
        ((5, 5), 0),
    ];
    let mut partial = 0;
    for (step, ((x, y), what)) in script.into_iter().enumerate() {
        match what {
            0 => panel.pointer_move(x, y),
            1 => panel.pointer_down(x, y),
            _ => assert_eq!(panel.pointer_up(x, y), None),
        }
        tree.sync_from_screen(panel.screen());
        let damage = tree.take_damage(&fonts, scale);
        match &damage {
            Some(rects) => {
                partial += 1;
                tree.repaint(&mut kept, &fonts, scale, rects, BLACK);
            }
            None => kept = tree_picture(&tree, &fonts, w, h),
        }
        let diff = compare(&kept, &legacy_picture(panel.screen(), &fonts, w, h)).unwrap();
        eprintln!(
            "step {step} ({x}, {y}, {what}): damage {:?} -> {} differing pixels",
            damage.as_ref().map(Vec::len),
            diff.differing
        );
        assert_eq!(diff.differing, 0, "step {step}: {diff:?}");
    }
    assert!(partial >= 10, "the run repaints in parts ({partial} of 12)");
}

#[test]
fn statistics_every_pixel_hits_the_same_target() {
    let Some((mut panel, _)) = panel() else {
        return;
    };
    for mode in [StatMode::Overview, StatMode::Units, StatMode::Resources] {
        panel.act(StatAction::Mode(mode));
        let screen = panel.screen();
        let tree = Tree::from_screen(screen);
        let legacy = |x: i32, y: i32| {
            screen
                .hit_test(x, y)
                .and_then(|i| match screen.widgets().get(i) {
                    Some(Widget::Button(b)) => Some((b.name.clone(), b.hint.clone(), b.action)),
                    _ => None,
                })
        };
        let via_tree = |x: i32, y: i32| {
            tree.hit(x, y).and_then(|id| {
                let n = tree.node(id)?;
                Some((
                    tree.local_path(id)?.to_string(),
                    n.tip().map(str::to_string),
                    *n.action()?,
                ))
            })
        };
        let report = pointer_grid(1024, 768, 1, legacy, via_tree);
        eprintln!(
            "statistics {mode:?}: {} pointer positions, {} mismatches",
            report.checked, report.mismatches
        );
        assert_eq!(report.checked, 1024 * 768);
        assert_eq!(report.mismatches, 0, "{:?}", report.examples);
    }
}

/// Median wall time of `runs` calls of `f`, in milliseconds.
fn median_ms(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut times: Vec<f64> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// The shell's partial repaint of a `Screen<A>` (`shell/menu.rs` `repaint_rects`).
fn legacy_repaint(
    screen: &Screen<StatAction>,
    s: &mut Surface,
    fonts: &FontSet,
    scale: UiScale,
    rects: &[Rect],
) {
    for r in rects {
        let (x0, y0) = (scale.x(r.x) - 2, scale.y(r.y) - 2);
        let x1 = scale.x(r.x + r.w as i32) + 2;
        let y1 = scale.y(r.y + r.h as i32) + 2;
        let clip = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        s.set_clip(Some(clip));
        s.fill_rect(clip, BLACK);
        let grow = (2.0 / scale.sx.min(scale.sy)).ceil() as i32 + 1;
        let within = Rect::new(
            r.x - grow,
            r.y - grow,
            r.w + 2 * grow as u32,
            r.h + 2 * grow as u32,
        );
        screen.draw_scaled_within(s, fonts, scale, within);
    }
    s.set_clip(None);
}

/// Hidden benchmark (release): `cargo test -p sf-ui --release --lib tree::proof::bench -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture (about a minute)"]
fn bench_statistics_mark_and_repaint() {
    let Some((mut panel, mut loader)) = panel() else {
        return;
    };
    let (w, h) = (3840, 2160);
    let fonts = fonts(&mut loader, h);
    let scale = UiScale::filling(w, h);
    let runs = 15;
    let mut tree = Tree::from_screen(panel.screen());
    let _ = tree.take_damage(&fonts, scale);
    let mut kept = tree_picture(&tree, &fonts, w, h);
    let mut legacy_kept = legacy_picture(panel.screen(), &fonts, w, h);
    let m1 = centre(&tree, "btMode1");
    let off = (600, 700);
    let mut flip = false;
    let next = |flip: &mut bool| {
        *flip = !*flip;
        if *flip {
            m1
        } else {
            off
        }
    };

    // Hover on / off a mode button.
    let a_hover = median_ms(runs, || {
        let (x, y) = next(&mut flip);
        panel.pointer_move(x, y);
        // Today's shell: every pointer event drops the kept picture (`ui.cache = None`).
        let _ = legacy_picture(panel.screen(), &fonts, w, h);
    });
    let b_hover = median_ms(runs, || {
        let (x, y) = next(&mut flip);
        let before = panel.screen().marks(&fonts, scale);
        panel.pointer_move(x, y);
        match panel.screen().changed_since(&before, &fonts, scale) {
            Some(r) => legacy_repaint(panel.screen(), &mut legacy_kept, &fonts, scale, &r),
            None => legacy_kept = legacy_picture(panel.screen(), &fonts, w, h),
        }
    });
    let c_hover = median_ms(runs, || {
        let (x, y) = next(&mut flip);
        tree.pointer_move(x, y);
        match tree.take_damage(&fonts, scale) {
            Some(r) => {
                tree.repaint(&mut kept, &fonts, scale, &r, BLACK);
            }
            None => kept = tree_picture(&tree, &fonts, w, h),
        }
    });

    // A mode switch (Overview <-> Units): many captions change.
    let mut mode_flip = false;
    let mode = |f: &mut bool| {
        *f = !*f;
        StatAction::Mode(if *f {
            StatMode::Units
        } else {
            StatMode::Overview
        })
    };
    let a_mode = median_ms(runs, || {
        panel.act(mode(&mut mode_flip));
        let _ = legacy_picture(panel.screen(), &fonts, w, h);
    });
    let b_mode = median_ms(runs, || {
        let before = panel.screen().marks(&fonts, scale);
        panel.act(mode(&mut mode_flip));
        match panel.screen().changed_since(&before, &fonts, scale) {
            Some(r) => legacy_repaint(panel.screen(), &mut legacy_kept, &fonts, scale, &r),
            None => legacy_kept = legacy_picture(panel.screen(), &fonts, w, h),
        }
    });
    let mut tree = Tree::from_screen(panel.screen());
    let _ = tree.take_damage(&fonts, scale);
    let mut kept = tree_picture(&tree, &fonts, w, h);
    let c_mode = median_ms(runs, || {
        panel.act(mode(&mut mode_flip));
        tree.sync_from_screen(panel.screen());
        match tree.take_damage(&fonts, scale) {
            Some(r) => {
                tree.repaint(&mut kept, &fonts, scale, &r, BLACK);
            }
            None => kept = tree_picture(&tree, &fonts, w, h),
        }
    });

    // Bookkeeping only, 250 nodes: one caption set + damage, and a hit test; against
    // `Screen::marks` of the same 250 widgets (the per-frame hash the assessment warns of).
    let mut big: Screen<StatAction> = Screen::new("Bench");
    for i in 0..250i32 {
        big.push(Widget::Label(crate::widget::Label {
            name: format!("n{i}"),
            rect: Rect::new(20 + (i % 10) * 95, 20 + (i / 10) * 28, 90, 20),
            text: format!("{}", i * 37),
            font: 6,
            align: crate::widget::Align::Centre,
            colour: [255; 3],
        }));
    }
    let mut bt = Tree::from_screen(&big);
    let _ = bt.take_damage(&fonts, scale);
    let ids: Vec<_> = (0..250).filter_map(|i| bt.id(&format!("n{i}"))).collect();
    let mut k = 0u32;
    let mark_250 = median_ms(201, || {
        k += 1;
        let id = ids[(k as usize * 13) % ids.len()];
        bt.set_text(id, &k.to_string());
        let _ = bt.take_damage(&fonts, scale);
    });
    let hit_250 = median_ms(201, || {
        k += 1;
        let _ = bt.hit((k % 1000) as i32, (k % 700) as i32);
    });
    let marks_250 = median_ms(201, || {
        let _ = big.marks(&fonts, scale);
    });

    eprintln!("== statistics panel at {w}x{h}, median of {runs} (ms) ==");
    eprintln!("hover on/off  : today (whole repaint) {a_hover:8.3} | Screen marks + partial {b_hover:8.3} | tree mark + repaint {c_hover:8.3}");
    eprintln!("mode switch   : today (whole repaint) {a_mode:8.3} | Screen marks + partial {b_mode:8.3} | tree sync + repaint {c_mode:8.3}");
    eprintln!("250 nodes     : tree set_text + take_damage {mark_250:.4} | tree hit {hit_250:.4} | Screen::marks {marks_250:.4}");
    assert!(
        mark_250 < 0.05 && hit_250 < 0.05,
        "acceptance: marks/hit of 250 nodes < 0.05 ms"
    );
}
