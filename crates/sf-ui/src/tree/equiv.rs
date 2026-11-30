// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-screen equivalence checks of UI-TREE-06, shared by the migrated menu screens' tests: a
//! tree equals the legacy `Screen<A>` it replaces in pixels (whole, and after every partial
//! repaint of a scripted pointer run) and in what every canvas pixel hits. Needs the install and
//! the corpus (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`); callers skip without them.

use std::fmt::Debug;
use std::time::Instant;

use sf_render::hud::Surface;

use super::verify::{compare, pointer_grid};
use super::Tree;
use crate::assets::AssetLoader;
use crate::skin::UiScale;
use crate::text::{FontSet, UiStrings};
use crate::widget::{Screen, Widget};

pub(crate) const BLACK: [u8; 4] = [0, 0, 0, 255];
/// The two window sizes every proof runs at.
pub(crate) const SIZES: [(u32, u32); 2] = [(1024, 768), (3840, 2160)];

/// The install's art and strings, or `None` (the test then skips).
pub(crate) fn setup() -> Option<(AssetLoader, UiStrings)> {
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
    let strings = UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
    let loader = AssetLoader::new(crate::DirSource::new(corpus));
    Some((loader, strings))
}

/// The menu fonts for a window of `height`.
pub(crate) fn fonts(loader: &mut AssetLoader, height: u32) -> FontSet {
    FontSet::load(loader, height, &[6, 7]).expect("menu fonts")
}

pub(crate) fn legacy_picture<A: Copy>(
    screen: &Screen<A>,
    fonts: &FontSet,
    w: u32,
    h: u32,
) -> Surface {
    crate::render_filling(screen, fonts, w, h)
        .expect("legacy")
        .0
}

pub(crate) fn tree_picture<A: Copy>(tree: &Tree<A>, fonts: &FontSet, w: u32, h: u32) -> Surface {
    let mut s = Surface::new(w, h).expect("surface");
    s.fill(BLACK);
    tree.draw_scaled(&mut s, fonts, UiScale::filling(w, h));
    s
}

/// Panic unless the tree draws the legacy screen's pixels at both sizes; returns nothing.
pub(crate) fn assert_same_pixels<A: Copy>(
    what: &str,
    loader: &mut AssetLoader,
    tree: &Tree<A>,
    legacy: &Screen<A>,
) {
    for (w, h) in SIZES {
        let fonts = fonts(loader, h);
        let diff = compare(
            &tree_picture(tree, &fonts, w, h),
            &legacy_picture(legacy, &fonts, w, h),
        )
        .expect("same size");
        eprintln!("{what} at {w}x{h}: {} differing pixels", diff.differing);
        assert_eq!(diff.differing, 0, "{what} at {w}x{h}: {diff:?}");
    }
}

/// The centre of a node on the canvas.
pub(crate) fn centre<A: Copy>(tree: &Tree<A>, path: &str) -> (i32, i32) {
    let r = tree.find(path).expect(path).canvas_rect();
    (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
}

/// One step of a pointer script: where, and 0 move / 1 down / 2 up.
pub(crate) type Step = ((i32, i32), u8);

/// Drive a legacy screen and a tree with the same pointer script at 4K: the tree's kept picture,
/// repainted by its own damage after every step, must equal the legacy screen's whole draw, and
/// both must fire the same action. Returns how many steps repainted in parts.
pub(crate) fn assert_partial_repaints<A: Copy + PartialEq + Debug>(
    what: &str,
    loader: &mut AssetLoader,
    tree: &mut Tree<A>,
    legacy: &mut Screen<A>,
    script: &[Step],
) -> usize {
    let (w, h) = SIZES[1];
    let fonts = fonts(loader, h);
    let scale = UiScale::filling(w, h);
    assert_eq!(
        tree.take_damage(&fonts, scale),
        None,
        "a fresh tree draws whole"
    );
    let mut kept = tree_picture(tree, &fonts, w, h);
    let mut partial = 0;
    for (n, ((x, y), what_)) in script.iter().copied().enumerate() {
        let (want, got) = match what_ {
            0 => {
                legacy.pointer_move(x, y);
                tree.pointer_move(x, y);
                (None, None)
            }
            1 => {
                legacy.pointer_down(x, y);
                tree.pointer_down(x, y);
                (None, None)
            }
            _ => (legacy.pointer_up(x, y), tree.pointer_up(x, y)),
        };
        assert_eq!(want, got, "{what} step {n}: the action fired");
        let damage = tree.take_damage(&fonts, scale);
        match &damage {
            Some(rects) => {
                partial += 1;
                tree.repaint(&mut kept, &fonts, scale, rects, BLACK);
            }
            None => kept = tree_picture(tree, &fonts, w, h),
        }
        let diff = compare(&kept, &legacy_picture(legacy, &fonts, w, h)).expect("same size");
        eprintln!(
            "{what} step {n} ({x}, {y}, {what_}): damage {:?} -> {} differing pixels",
            damage.as_ref().map(Vec::len),
            diff.differing
        );
        assert_eq!(diff.differing, 0, "{what} step {n}: {diff:?}");
    }
    partial
}

/// Every canvas pixel: the legacy screen and the tree hit the same control (compared by its
/// rectangle and tag, since a tree names its nodes by group), give the same tooltip and fire the
/// same action.
pub(crate) fn assert_same_hits<A: Copy + PartialEq + Debug>(
    what: &str,
    tree: &Tree<A>,
    legacy: &Screen<A>,
) {
    let key = |r: sf_render::hud::Rect, tag: u32| (r.x, r.y, r.w, r.h, tag);
    let old = |x: i32, y: i32| {
        legacy
            .hit_test(x, y)
            .and_then(|i| match legacy.widgets().get(i) {
                Some(Widget::Button(b)) => Some((key(b.rect, b.tag), b.hint.clone(), b.action)),
                _ => None,
            })
    };
    let new = |x: i32, y: i32| {
        tree.hit(x, y).and_then(|id| {
            let n = tree.node(id)?;
            Some((
                key(n.canvas_rect(), n.tag()),
                n.tip().map(str::to_string),
                *n.action()?,
            ))
        })
    };
    let report = pointer_grid(1024, 768, 1, old, new);
    eprintln!(
        "{what}: {} pointer positions, {} mismatches",
        report.checked, report.mismatches
    );
    assert_eq!(report.checked, 1024 * 768);
    assert_eq!(report.mismatches, 0, "{what}: {:?}", report.examples);
}

/// Median wall time of `runs` calls of `f`, in milliseconds.
pub(crate) fn median_ms(runs: usize, mut f: impl FnMut()) -> f64 {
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
