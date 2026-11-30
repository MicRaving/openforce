// SPDX-License-Identifier: GPL-3.0-or-later
//! The equivalence harness (UI-TREE-06): pixels of the tree against the legacy paint code, and
//! pointer targets of the tree against a legacy hit function, over every canvas pixel.
//! `OPENFORCE_WIDGET_VERIFY=1` makes a host compare every partial repaint with a whole draw.

use sf_render::hud::Surface;
use sf_render::R;

use super::Tree;
use crate::skin::UiScale;
use crate::text::FontSet;

/// The switch a host reads to verify each partial repaint.
pub const ENV: &str = "OPENFORCE_WIDGET_VERIFY";

/// Whether `OPENFORCE_WIDGET_VERIFY` is set to something other than `0` (read once).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// How two pictures differ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PixelDiff {
    /// Pixels whose RGBA differ.
    pub differing: u64,
    /// The first one, row by row: `(x, y, a, b)`.
    pub first: Option<(u32, u32, [u8; 4], [u8; 4])>,
}

/// Compare two pictures pixel by pixel; `None` when their sizes differ.
pub fn compare(a: &Surface, b: &Surface) -> Option<PixelDiff> {
    if (a.width(), a.height()) != (b.width(), b.height()) {
        return None;
    }
    let mut diff = PixelDiff::default();
    let width = a.width().max(1);
    for (i, (pa, pb)) in a
        .rgba8()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba8().as_chunks::<4>().0)
        .enumerate()
    {
        if pa != pb {
            diff.differing += 1;
            if diff.first.is_none() {
                let i = u32::try_from(i).unwrap_or(u32::MAX);
                diff.first = Some((i % width, i / width, *pa, *pb));
            }
        }
    }
    Some(diff)
}

/// Draw `tree` whole on a fresh surface of `kept`'s size cleared to `clear`, and compare it with
/// `kept` (a picture kept and repainted in parts). Logs a difference with the screen's name.
pub fn verify_repaint<A: Copy>(
    tree: &Tree<A>,
    kept: &Surface,
    fonts: &FontSet,
    scale: UiScale,
    clear: [u8; 4],
) -> R<PixelDiff> {
    verify_repaint_over(tree, kept, fonts, scale, clear, &|_, _, _, _| {})
}

/// [`verify_repaint`] for a screen with an [`super::Overlay`] drawn over its nodes.
pub fn verify_repaint_over<A: Copy>(
    tree: &Tree<A>,
    kept: &Surface,
    fonts: &FontSet,
    scale: UiScale,
    clear: [u8; 4],
    overlay: &super::Overlay,
) -> R<PixelDiff> {
    let mut whole = Surface::new(kept.width(), kept.height())?;
    whole.fill(clear);
    tree.draw_scaled(&mut whole, fonts, scale);
    overlay(&mut whole, fonts, scale, None);
    let diff = compare(kept, &whole).unwrap_or(PixelDiff {
        differing: u64::from(kept.width()) * u64::from(kept.height()),
        first: None,
    });
    if diff.differing > 0 {
        eprintln!(
            "spellforce: {ENV}: {} differs from a whole draw in {} pixel(s), first {:?}",
            tree.name(),
            diff.differing,
            diff.first
        );
    }
    Ok(diff)
}

/// What a pointer-grid walk found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridReport<T> {
    /// Points compared.
    pub checked: u64,
    /// Points where the two routes disagree.
    pub mismatches: u64,
    /// The first few of them: `(x, y, legacy, tree)`.
    pub examples: Vec<(i32, i32, T, T)>,
}

/// Compare a legacy pointer route with the tree's at every `step`-th point of a `width` x
/// `height` canvas (step 1 = every pixel).
pub fn pointer_grid<T: PartialEq + Clone>(
    width: i32,
    height: i32,
    step: usize,
    mut legacy: impl FnMut(i32, i32) -> T,
    mut tree: impl FnMut(i32, i32) -> T,
) -> GridReport<T> {
    let mut report = GridReport {
        checked: 0,
        mismatches: 0,
        examples: Vec::new(),
    };
    let step = step.max(1);
    for y in (0..height).step_by(step) {
        for x in (0..width).step_by(step) {
            report.checked += 1;
            let (a, b) = (legacy(x, y), tree(x, y));
            if a != b {
                report.mismatches += 1;
                if report.examples.len() < 16 {
                    report.examples.push((x, y, a, b));
                }
            }
        }
    }
    report
}
