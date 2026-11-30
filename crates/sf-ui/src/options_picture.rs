// SPDX-License-Identifier: GPL-3.0-or-later
//! The options screen's kept picture (UI-TREE-17). The dialog stays `Paint` code with its
//! measured text placement (a node rebuild could not be held to 0 px against it); what changes is
//! how much of it is painted. The window-sized picture is kept, a [`Look`] of everything the
//! picture shows is compared with the one last painted, and only the canvas rectangles whose look
//! changed are cleared and painted again under a clip (`Kept::image_over`, the route of the
//! save/load popup, UI-TREE-16). A pointer move that changes no look repaints nothing.

use std::sync::Arc;

use sf_render::gpu::Frame;
use sf_render::hud::{Rect, Surface};
use sf_render::R;

use super::{Area, Hit, Kind, OptionsWindow, KEYS_MODE};
use crate::skin::UiScale;
use crate::text::FontSet;
use crate::tree::{Kept, Painted, Tree};
use crate::viewport::Viewport;
use crate::{Paint, CANVAS_HEIGHT, CANVAS_WIDTH};

/// A canvas area as a rectangle grown by `by` pixels each way (the skin and glyph slack).
fn grown(a: Area, by: i32) -> Rect {
    let grow = u32::try_from(2 * by).unwrap_or(0);
    Rect::new(
        a.0 - by,
        a.1 - by,
        a.2.saturating_add(grow),
        a.3.saturating_add(grow),
    )
}

/// What the dialog's picture shows, by value: two looks that are equal paint the same pixels
/// (the pointer matters only through the pressed button, the lit entry and the tooltip).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Look {
    /// Everything that changes the whole picture: the page, the mode, the open list, the confirm
    /// box, the binding being waited for, the restart note, the context, the words' epoch.
    frame: u64,
    /// Per row of the page: what its control and label show (value, greyed, head text) and the
    /// canvas box they fall in.
    rows: Vec<(String, Rect)>,
    /// What else the page shows of the values (the figure-detail note): a change repaints the page.
    extra: Vec<String>,
    /// The button drawn pressed (pressed and still under the pointer), its area.
    pressed: Option<Area>,
    /// The entry or binding row drawn lit by the pointer, its area.
    lit: Option<Area>,
    /// The tooltip's identity: what the pointer is over and where it is (the box follows both).
    tip: Option<(Option<Hit>, (i32, i32))>,
}

impl OptionsWindow {
    /// What the picture shows now ([`Look`]).
    fn look(&self) -> Look {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.context as u8,
            self.page,
            self.mode,
            self.open,
            self.confirm.map(|x| x as u8),
            self.rebind,
            self.restart_note,
            self.epoch,
        )
            .hash(&mut h);
        let mut rows = Vec::new();
        let mut extra = Vec::new();
        if self.page == 1 {
            if self.mode == KEYS_MODE {
                for i in 0..crate::keymap::listed_actions() {
                    let Some(info) = crate::keymap::ACTIONS.get(i) else {
                        break;
                    };
                    let text = self
                        .keys
                        .get(info.action)
                        .first()
                        .map(crate::keymap::Binding::text)
                        .unwrap_or_default();
                    let a = self.key_row_area(i);
                    rows.push((text, grown((a.0, a.1, a.2.max(256), a.3), 8)));
                }
            } else {
                for (i, spec) in self.specs().iter().enumerate() {
                    let head = match spec.kind {
                        Kind::Choice(list) => self.head_text(list, spec),
                        _ => String::new(),
                    };
                    let state = format!("{}|{}|{head}", self.work.value(spec), self.greyed(spec));
                    let o = self.origin();
                    let la = super::shift(super::label_rect_in(self.mode, i), o);
                    let ra = self.row_area(i);
                    let (x0, y0) = (la.0.min(ra.0), la.1.min(ra.1));
                    let x1 = (la.0 + la.2 as i32).max(ra.0 + ra.2 as i32);
                    let y1 = (la.1 + la.3 as i32).max(ra.1 + ra.3 as i32);
                    let both = (x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
                    rows.push((state, grown(both, 8)));
                }
                if self.mode == 1 {
                    extra.push(format!(
                        "{}",
                        crate::options_levels::figure_conversion_pending(&self.work)
                    ));
                }
            }
        }
        let button = |hit: Hit| {
            matches!(
                hit,
                Hit::MenuButton(_)
                    | Hit::Mode(_)
                    | Hit::Reset
                    | Hit::Mods
                    | Hit::Back
                    | Hit::Accept
                    | Hit::ConfirmOk
                    | Hit::ConfirmCancel
            )
        };
        let region = |hit: Hit| {
            self.regions()
                .into_iter()
                .find(|(h, _)| *h == hit)
                .map(|(_, a)| a)
        };
        let pressed = match (self.pressed, self.hover) {
            (Some(p), Some(h)) if p == h && button(p) => region(p),
            _ => None,
        };
        let lit = match self.hover {
            Some(Hit::Entry(_)) if self.open.is_some() => self.hover.and_then(region),
            Some(Hit::KeyRow(_)) => self.hover.and_then(region),
            _ => None,
        };
        let tip = self.hover_tip().map(|_| (self.hover, self.pointer));
        Look {
            frame: h.finish(),
            rows,
            extra,
            pressed,
            lit,
            tip,
        }
    }
}

/// The canvas box (grown) a tooltip drawn at `pixels` covers, for a view drawn at `scale`.
fn canvas_box(pixels: Rect, scale: UiScale) -> Rect {
    let sx = scale.sx.max(0.01);
    let sy = scale.sy.max(0.01);
    let x0 = (pixels.x as f32 / sx).floor() as i32 - 4;
    let y0 = (pixels.y as f32 / sy).floor() as i32 - 4;
    let x1 = ((pixels.x + pixels.w as i32) as f32 / sx).ceil() as i32 + 4;
    let y1 = ((pixels.y + pixels.h as i32) as f32 / sy).ceil() as i32 + 4;
    Rect::new(
        x0,
        y0,
        u32::try_from(x1 - x0).unwrap_or(0),
        u32::try_from(y1 - y0).unwrap_or(0),
    )
}

/// The options screen's kept picture (UI-TREE-17).
pub struct OptionsPicture {
    kept: Kept<()>,
    seen: Option<(Look, Option<Rect>)>,
    /// The picture was drawn by another thread's fonts (the warm worker): measure with ours first.
    lent: bool,
}

impl Default for OptionsPicture {
    fn default() -> Self {
        Self {
            kept: Kept::new(Tree::new("UiOptions")),
            seen: None,
            lent: false,
        }
    }
}

impl OptionsPicture {
    /// What the last [`OptionsPicture::image`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.kept.last_painted()
    }

    /// The picture is about to move to another thread (the warm worker's first draw, received by
    /// the window thread): the next [`OptionsPicture::image`] adopts it with its own fonts.
    pub fn lend(&mut self) {
        self.lent = true;
    }

    /// Forget the picture: the next one is drawn whole.
    pub fn invalidate(&mut self) {
        self.kept.invalidate();
        self.seen = None;
    }

    /// The window-sized picture: the kept one with what changed since repainted. `layout`
    /// measures in canvas units, `glyphs` draws (the `Paint` pair).
    pub fn image(
        &mut self,
        window: &OptionsWindow,
        layout: &FontSet,
        glyphs: &FontSet,
        view: Viewport,
    ) -> R<Arc<Frame>> {
        if std::mem::take(&mut self.lent) {
            self.kept.adopt(glyphs, view);
        }
        let scale = UiScale::filling(view.width, view.height);
        let now = window.look();
        let mut tip_box = None;
        let held = self.seen.take().filter(|_| self.kept.has_picture(view));
        let same_tip = held.as_ref().is_some_and(|(seen, _)| seen.tip == now.tip);
        if now.tip.is_some() {
            tip_box = match held.as_ref() {
                Some((_, kept)) if same_tip => *kept,
                _ => Self::measure_tip(window, glyphs, view, scale),
            };
        }
        if let Some((seen, seen_box)) = held {
            for rect in Self::damage_between(&seen, seen_box, &now, tip_box, scale) {
                self.kept.damage_rect(rect);
            }
        }
        self.seen = Some((now, tip_box));
        let paint = |surface: &mut Surface, glyphs: &FontSet, _: UiScale, _: Option<Rect>| {
            let mut paint = Paint::filling(surface, layout, glyphs);
            window.draw(&mut paint);
        };
        self.kept.image_over(glyphs, view, &paint)
    }

    /// The tooltip's box in canvas units (drawn with an empty clip on a scratch surface of the
    /// picture's size: the tooltip flips to the other side of the pointer near an edge).
    fn measure_tip(
        window: &OptionsWindow,
        glyphs: &FontSet,
        view: Viewport,
        scale: UiScale,
    ) -> Option<Rect> {
        let (tip, at) = window.hover_tip()?;
        let mut scratch = Surface::new(view.width, view.height).ok()?;
        scratch.set_clip(Some(Rect::new(0, 0, 0, 0)));
        let pixels = crate::tooltip::draw(&mut scratch, glyphs, scale, &tip, at)?;
        Some(canvas_box(pixels, scale))
    }

    /// The canvas rectangles whose pixels differ between two looks; a change of the whole picture
    /// is the whole canvas, which the kept picture answers with a whole draw.
    fn damage_between(
        a: &Look,
        a_box: Option<Rect>,
        b: &Look,
        b_box: Option<Rect>,
        _scale: UiScale,
    ) -> Vec<Rect> {
        if a == b && a_box == b_box {
            return Vec::new();
        }
        let whole = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        if a.frame != b.frame || a.extra != b.extra || a.rows.len() != b.rows.len() {
            return vec![whole];
        }
        let mut out = Vec::new();
        for (x, y) in a.rows.iter().zip(&b.rows) {
            if x.0 != y.0 {
                out.push(y.1);
            }
        }
        for (x, y) in [(a.pressed, b.pressed), (a.lit, b.lit)] {
            if x != y {
                out.extend(x.map(|r| grown(r, 8)));
                out.extend(y.map(|r| grown(r, 8)));
            }
        }
        if a.tip != b.tip || a_box != b_box {
            out.extend(a_box);
            out.extend(b_box);
        }
        out
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-17 acceptance: the kept picture of the main menu's options screen, repainted in
    //! parts, equals a whole draw of the window (`OptionsWindow::draw` onto an opaque black
    //! window-sized surface) after every step of a pointer run at 4K, and a whole draw at
    //! 1024 x 768 equals the kept picture's. Needs the install and the corpus; skips without them.
    #![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]
    use super::*;
    use crate::options::Settings;
    use crate::tree::equiv::{median_ms, setup, SIZES};
    use crate::tree::verify::compare;
    use crate::{AssetLoader, UiStrings};

    const FONTS: &[u8] = &[6, 7, 8, 9];

    fn window(loader: &mut AssetLoader, strings: &UiStrings) -> OptionsWindow {
        let mut w = OptionsWindow::new(loader, strings, "ui_bgr_pregame_landscape_bg")
            .expect("options window");
        w.open(super::super::Context::MainMenu, &Settings::defaults());
        w
    }

    fn whole(w: &OptionsWindow, layout: &FontSet, glyphs: &FontSet, view: Viewport) -> Surface {
        let mut s = Surface::new(view.width, view.height).expect("surface");
        s.fill([0, 0, 0, 255]);
        let mut paint = Paint::filling(&mut s, layout, glyphs);
        w.draw(&mut paint);
        s
    }

    fn surface_of(frame: &Frame) -> Surface {
        Surface::from_frame(frame.clone())
            .map_err(|_| "no surface")
            .expect("surface")
    }

    fn centre(r: Area) -> (i32, i32) {
        (r.0 + r.2 as i32 / 2, r.1 + r.3 as i32 / 2)
    }

    #[derive(Clone, Copy)]
    enum Ev {
        Move((i32, i32)),
        Down((i32, i32)),
        Up((i32, i32)),
    }

    fn click(at: (i32, i32)) -> [Ev; 3] {
        [Ev::Move(at), Ev::Down(at), Ev::Up(at)]
    }

    /// The first row of `mode` whose kind satisfies `want`.
    fn row_of(mode: usize, want: impl Fn(Kind) -> bool) -> Option<usize> {
        specs_of_mode(mode).position(|s| want(s.kind))
    }

    fn specs_of_mode(mode: usize) -> impl Iterator<Item = &'static super::super::Spec> {
        super::super::specs_of(mode)
    }

    #[test]
    fn the_options_picture_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let view = Viewport::new(w, h);
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
        let mut win = window(&mut loader, &strings);
        let mut pic = OptionsPicture::default();
        let mut partial = 0usize;
        let mut step = 0usize;
        let mut check = |win: &mut OptionsWindow, pic: &mut OptionsPicture, what: &str| {
            let got = pic.image(win, &layout, &glyphs, view).expect("image");
            let kind = pic.last_painted();
            if matches!(kind, Some(Painted::Partial(_) | Painted::Reused)) {
                partial += 1;
            }
            let diff =
                compare(&surface_of(&got), &whole(win, &layout, &glyphs, view)).expect("size");
            eprintln!(
                "options step {step} ({what}): {kind:?} -> {} differing pixels",
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {step} ({what}): {diff:?}");
            step += 1;
        };
        let apply = |win: &mut OptionsWindow, ev: Ev| match ev {
            Ev::Move((x, y)) => {
                win.pointer_move(x, y);
            }
            Ev::Down((x, y)) => win.pointer_down(x, y),
            Ev::Up((x, y)) => {
                let _ = win.pointer_up(x, y);
            }
        };
        check(&mut win, &mut pic, "first");
        // Every tab: hover its controls, press, click a list / check / slider.
        for mode in 0..4usize {
            let tab = centre(win.control_area(&format!("mode {mode}")).expect("tab"));
            for ev in click(tab) {
                apply(&mut win, ev);
                check(&mut win, &mut pic, "tab");
            }
            let rows = specs_of_mode(win.mode()).count().min(6);
            for i in 0..rows {
                let Some(a) = win.control_area(&format!("row {i}")) else {
                    break;
                };
                apply(&mut win, Ev::Move(centre(a)));
                check(&mut win, &mut pic, "hover row");
            }
            if let Some(i) = row_of(win.mode(), |k| matches!(k, Kind::Check)) {
                let a = win.control_area(&format!("row {i}")).expect("check");
                for ev in click(centre(a)) {
                    apply(&mut win, ev);
                    check(&mut win, &mut pic, "check");
                }
                for ev in click(centre(a)) {
                    apply(&mut win, ev);
                    check(&mut win, &mut pic, "check back");
                }
            }
            if let Some(i) = row_of(win.mode(), |k| matches!(k, Kind::Slider { .. })) {
                let a = win.control_area(&format!("row {i}")).expect("slider");
                let y = centre(a).1;
                apply(&mut win, Ev::Move((a.0 + 20, y)));
                check(&mut win, &mut pic, "slider hover");
                apply(&mut win, Ev::Down((a.0 + 20, y)));
                check(&mut win, &mut pic, "slider down");
                for dx in [60, 90, 130, 60] {
                    apply(&mut win, Ev::Move((a.0 + dx, y)));
                    check(&mut win, &mut pic, "slider drag");
                }
                apply(&mut win, Ev::Up((a.0 + 60, y)));
                check(&mut win, &mut pic, "slider up");
            }
            if let Some(i) = row_of(win.mode(), |k| matches!(k, Kind::Choice(_))) {
                let a = win.control_area(&format!("row {i}")).expect("choice");
                for ev in click(centre(a)) {
                    apply(&mut win, ev);
                    check(&mut win, &mut pic, "open list");
                }
                for n in [0usize, 1, 2, 1] {
                    if let Some(e) = win.control_area(&format!("entry {n}")) {
                        apply(&mut win, Ev::Move(centre(e)));
                        check(&mut win, &mut pic, "hover entry");
                    }
                }
                if let Some(e) = win.control_area("entry 1") {
                    for ev in click(centre(e)) {
                        apply(&mut win, ev);
                        check(&mut win, &mut pic, "pick entry");
                    }
                }
            }
        }
        // The Controls page: hover a binding, start a rebind, leave.
        if let Some(a) = win.control_area("key 0") {
            apply(&mut win, Ev::Move(centre(a)));
            check(&mut win, &mut pic, "hover key");
            for ev in click(centre(a)) {
                apply(&mut win, ev);
                check(&mut win, &mut pic, "start rebind");
            }
            apply(&mut win, Ev::Move((5, 5)));
            check(&mut win, &mut pic, "leave");
        }
        // Back to General: Reset.
        for ev in click(centre(win.control_area("mode 0").expect("tab"))) {
            apply(&mut win, ev);
            check(&mut win, &mut pic, "tab 0");
        }
        if let Some(a) = win.control_area("reset") {
            for ev in click(centre(a)) {
                apply(&mut win, ev);
                check(&mut win, &mut pic, "reset");
            }
        }
        assert!(
            partial * 2 >= step,
            "most steps repaint in parts ({partial} of {step})"
        );
    }

    #[test]
    fn a_whole_draw_at_both_sizes_is_the_window() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (w, h) in SIZES {
            let view = Viewport::new(w, h);
            let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
            let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
            let win = window(&mut loader, &strings);
            let mut pic = OptionsPicture::default();
            let got = pic.image(&win, &layout, &glyphs, view).expect("image");
            let diff =
                compare(&surface_of(&got), &whole(&win, &layout, &glyphs, view)).expect("size");
            eprintln!("options at {w}x{h}: {} differing pixels", diff.differing);
            assert_eq!(diff.differing, 0, "at {w}x{h}: {diff:?}");
        }
    }

    /// `cargo test -p sf-ui --release --lib options_picture::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_press_and_slider_at_4k() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let view = Viewport::new(w, h);
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
        let mut win = window(&mut loader, &strings);
        let mut pic = OptionsPicture::default();
        let _ = pic.image(&win, &layout, &glyphs, view).expect("first");
        let runs = 9;
        let mut flip = false;
        let back = centre(win.control_area("back").expect("back"));
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { back } else { (5, 5) };
            win.pointer_move(x, y);
            let _ = whole(&win, &layout, &glyphs, view);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { back } else { (5, 5) };
            win.pointer_move(x, y);
            let _ = pic.image(&win, &layout, &glyphs, view).expect("image");
        });
        // A slider drag on the Sound tab.
        let tab = centre(win.control_area("mode 2").expect("tab"));
        for ev in click(tab) {
            match ev {
                Ev::Move((x, y)) => {
                    win.pointer_move(x, y);
                }
                Ev::Down((x, y)) => win.pointer_down(x, y),
                Ev::Up((x, y)) => {
                    let _ = win.pointer_up(x, y);
                }
            }
        }
        let a = win.control_area("row 0").expect("row");
        let y = centre(a).1;
        win.pointer_down(a.0 + 20, y);
        let mut x = 20;
        let before_drag = median_ms(runs, || {
            x = if x > 150 { 20 } else { x + 25 };
            win.pointer_move(a.0 + x, y);
            let _ = whole(&win, &layout, &glyphs, view);
        });
        let after_drag = median_ms(runs, || {
            x = if x > 150 { 20 } else { x + 25 };
            win.pointer_move(a.0 + x, y);
            let _ = pic.image(&win, &layout, &glyphs, view).expect("image");
        });
        eprintln!("options at 4K (median of {runs}):");
        eprintln!(
            "  pointer move over a button: whole {before_hover:.3} ms -> kept {after_hover:.3} ms"
        );
        eprintln!(
            "  slider drag step:           whole {before_drag:.3} ms -> kept {after_drag:.3} ms"
        );
    }
}
