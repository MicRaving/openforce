// SPDX-License-Identifier: GPL-3.0-or-later
//! The game menu and the options in the game: Escape or the "Menu" button of the HUD opens the
//! menu page (Options, Save Game, Main Menu, Leave Game, Cancel), from which the settings page
//! opens (UI-01-26 .. UI-01-29, `sf_ui::options`).
//!
//! The window is modal: the pointer and Escape belong to it while it is open, the world is dimmed
//! under it, and the game pauses (the shell does not step it).

use sf_ui::{OptionsContext, OptionsEvent, OptionsWindow, Settings};

use super::*;

/// The dialog and what it reported since the app last asked.
#[derive(Default)]
pub(super) struct MenuUi {
    window: Option<OptionsWindow>,
    open: bool,
    /// The HUD's "Menu" button was clicked and the dialog waits for the save screenshot: the
    /// shell reads the view back first (a click gives it no key to hold, `shell/thumb.rs`).
    requested: bool,
    events: Vec<OptionsEvent>,
}

/// What the HUD picture shows of the open dialog (menuperf-r59): the key of everything but the
/// highlighted controls, those controls' areas (`None` while a tooltip shows: the dialog's
/// whole rectangle repaints then) and the tooltip's box in surface pixels.
pub(super) struct MenuPainted {
    /// Whether the confirm box was up: it lays a second veil over the whole window, so a change
    /// of it repaints the whole picture (menu_broken.png, item 37).
    pub(super) confirm: bool,
    pub(super) shape: u64,
    /// The dialog's page (the compact menu or the settings): the two have different rectangles.
    pub(super) page: u8,
    pub(super) hot: Option<Vec<sf_ui::hud::Area>>,
    pub(super) tip: Option<Rect>,
}

/// What [`GameUi::menu_layer`] keeps between frames: the picture of the open dialog at the
/// window's size and what it shows.
pub(super) struct MenuPic {
    viewport: (u32, u32),
    key: u64,
    painted: Option<MenuPainted>,
    cursor: Option<Rect>,
    frame: Arc<Frame>,
    rev: u64,
    base_rev: u64,
    changes: Vec<(u64, Rect)>,
    /// The box of every pixel painted so far (the rest is transparent).
    fresh_box: Rect,
    /// Nothing is painted yet.
    fresh: bool,
    /// The picture of an earlier revision, kept for the next repaint: the window still holds
    /// the current one, so painting into it would copy all of it (33 MB at 4K, 8-13 ms). The
    /// spare is brought up to date by copying the rectangles that changed since its revision,
    /// then painted and handed out in turn (residue-r60).
    spare: Option<(Arc<Frame>, u64)>,
}

/// The damage rectangles with the ones that overlap joined into their bounding box only when the
/// box wastes little: a hovered row's old and new regions and the two tooltip boxes are far apart
/// and the one box around them was mostly untouched picture, 85 % of the repaint's time at 4K
/// (residue-r60). Every rectangle is restored and redrawn on its own, so painting an overlap
/// twice gives the same pixels.
fn merge_rects_tight(mut rects: Vec<Rect>) -> Vec<Rect> {
    rects.retain(|r| !r.is_empty());
    let area = |r: &Rect| u64::from(r.w) * u64::from(r.h);
    'again: loop {
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (Some(&a), Some(&b)) = (rects.get(i), rects.get(j)) else {
                    continue;
                };
                let joined = union_box(a, b);
                let touching = i64::from(a.x) <= i64::from(b.x) + i64::from(b.w)
                    && i64::from(b.x) <= i64::from(a.x) + i64::from(a.w)
                    && i64::from(a.y) <= i64::from(b.y) + i64::from(b.h)
                    && i64::from(b.y) <= i64::from(a.y) + i64::from(a.h);
                // Join when the box is at most a quarter larger than the two together.
                if touching && area(&joined) * 4 <= (area(&a) + area(&b)) * 5 {
                    if let Some(slot) = rects.get_mut(i) {
                        *slot = joined;
                    }
                    rects.swap_remove(j);
                    continue 'again;
                }
            }
        }
        return rects;
    }
}

/// Copy the pixels of `rect` (cut to the picture) from one picture to another of the same size.
fn copy_rect(from: &Frame, to: &mut Frame, rect: Rect) {
    if from.width != to.width || from.height != to.height {
        return;
    }
    let (w, h) = (i64::from(from.width), i64::from(from.height));
    let x0 = i64::from(rect.x).clamp(0, w);
    let y0 = i64::from(rect.y).clamp(0, h);
    let x1 = (i64::from(rect.x) + i64::from(rect.w)).clamp(0, w);
    let y1 = (i64::from(rect.y) + i64::from(rect.h)).clamp(0, h);
    for row in y0..y1 {
        let (Ok(a), Ok(b)) = (
            usize::try_from((row * w + x0) * 4),
            usize::try_from((row * w + x1) * 4),
        ) else {
            continue;
        };
        if let (Some(src), Some(dst)) = (from.rgba8.get(a..b), to.rgba8.get_mut(a..b)) {
            dst.copy_from_slice(src);
        }
    }
}

/// The one box covering both.
fn union_box(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (i64::from(a.x) + i64::from(a.w)).max(i64::from(b.x) + i64::from(b.w));
    let y1 = (i64::from(a.y) + i64::from(a.h)).max(i64::from(b.y) + i64::from(b.h));
    Rect::new(
        x0,
        y0,
        u32::try_from(x1 - i64::from(x0)).unwrap_or(0),
        u32::try_from(y1 - i64::from(y0)).unwrap_or(0),
    )
}

impl GameUi {
    /// Give the UI the options dialog (built with the install's art).
    pub fn set_options_window(&mut self, window: Option<OptionsWindow>) {
        self.menu.window = window;
    }

    /// Read the options window's words again (the text language changed, LANG-01).
    pub fn set_menu_strings(&mut self, strings: &sf_ui::UiStrings) {
        if let Some(window) = self.menu.window.as_mut() {
            window.set_strings(strings);
        }
    }

    /// Whether the menu or the options are up.
    pub fn menu_open(&self) -> bool {
        self.menu.open && self.menu.window.is_some()
    }

    /// Ask for the menu without opening it yet (the HUD's "Menu" button): the shell takes the
    /// save screenshot of this view and then calls [`GameUi::open_menu`]. False without art.
    pub fn request_menu(&mut self) -> bool {
        if self.menu.window.is_none() {
            return false;
        }
        self.menu.requested = true;
        true
    }

    /// Whether a requested menu still waits for its screenshot.
    pub fn menu_requested(&self) -> bool {
        self.menu.requested
    }

    /// Open the menu page on these settings. False when the install had no art for it.
    pub fn open_menu(&mut self, settings: &Settings) -> bool {
        let Some(window) = self.menu.window.as_mut() else {
            return false;
        };
        self.menu.requested = false;
        window.open(OptionsContext::InGame, settings);
        if let Some((x, y)) = self.pointer {
            window.pointer_move(x, y);
        }
        self.menu.open = true;
        self.play_sound(sf_sound::UiCue::MenuOpen);
        true
    }

    /// Close the dialog.
    pub fn close_menu(&mut self) {
        if self.menu.open {
            self.menu.open = false;
            self.play_sound(sf_sound::UiCue::MenuClose);
        }
    }

    /// Escape while the dialog is up: it closes a list, a confirm box or a page in turn, and the
    /// menu page itself.
    pub fn menu_escape(&mut self) {
        let event = match self.menu.window.as_mut() {
            Some(w) if self.menu.open => w.escape(),
            _ => return,
        };
        if let Some(event) = event {
            self.menu_event(event);
        }
    }

    /// A key while the dialog is up: the Controls page captures it for a rebind (INPUT-02-KEYS).
    /// True when the dialog consumed the key (the app must not pass it on).
    pub fn menu_key_event(&mut self, key: sf_render::LiveKey, pressed: bool) -> bool {
        let Some(w) = self.menu.window.as_mut() else {
            return false;
        };
        if !self.menu.open {
            return false;
        }
        // The picture follows through the menu's zone key (a rebind changes the dialog's
        // values), not through a whole repaint.
        w.key_event(key, pressed)
    }

    fn menu_event(&mut self, event: OptionsEvent) {
        if matches!(event, OptionsEvent::Closed | OptionsEvent::Accepted(_)) && self.menu.open {
            self.menu.open = false;
            self.play_sound(sf_sound::UiCue::MenuClose);
        }
        self.menu.events.push(event);
    }

    /// What the dialog asked for since the last call, oldest first.
    pub fn take_menu_events(&mut self) -> Vec<OptionsEvent> {
        std::mem::take(&mut self.menu.events)
    }

    /// The primary button over the dialog: it takes every press and release while it is up.
    pub(super) fn menu_button(&mut self, pressed: bool) -> bool {
        if !self.menu_open() {
            return false;
        }
        let (x, y) = self.pointer.unwrap_or((-1, -1));
        let event = match self.menu.window.as_mut() {
            Some(w) if pressed => {
                w.pointer_down(x, y);
                None
            }
            Some(w) => w.pointer_up(x, y),
            None => None,
        };
        if let Some(event) = event {
            self.menu_event(event);
        }
        true
    }

    /// The pointer moved (canvas pixels).
    pub(super) fn menu_pointer(&mut self, at: Option<(i32, i32)>) {
        if !self.menu_open() {
            return;
        }
        let (x, y) = at.unwrap_or((-1, -1));
        if let Some(w) = self.menu.window.as_mut() {
            w.pointer_move(x, y);
        }
    }

    /// The wheel over the open menu: the Mods tab's list scrolls (ours). The menu is modal, so the
    /// wheel never reaches the world under it; `true` while it is up.
    pub(super) fn menu_wheel(&mut self, notches: f32) -> bool {
        if !self.menu_open() {
            return false;
        }
        let (x, y) = self.pointer.unwrap_or((-1, -1));
        if let Some(w) = self.menu.window.as_mut() {
            w.wheel(x, y, notches.round() as i32);
        }
        true
    }

    /// [`GameUi::prewarm_menu`] when the dialog exists, is closed and has not been sampled for this size.
    pub(super) fn prewarm_menu_once(&mut self, viewport: (u32, u32)) {
        if self.menu.window.is_some() && !self.menu.open && self.menu_prewarmed != Some(viewport) {
            self.prewarm_menu(viewport);
        }
    }

    /// Count the dialog as sampled for `viewport`: the HUD paints without sampling it, because
    /// the load's options thread samples it itself while the HUD is built
    /// (PERF-01-85).
    pub fn defer_menu_prewarm(&mut self, viewport: (u32, u32)) {
        self.menu_prewarmed = Some(viewport);
    }

    /// Sample the dialog's big skins for this window size ahead of the first open (menuperf-r59):
    /// the open then only blends them. Done once per size, on the first HUD frame at it.
    pub(super) fn prewarm_menu(&mut self, viewport: (u32, u32)) {
        self.menu_prewarmed = Some(viewport);
        self.ensure_hud_fonts(viewport.1);
        let Some(mut w) = self.menu.window.take() else {
            return;
        };
        if let Ok(mut scratch) = Surface::new(viewport.0, viewport.1) {
            let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
            w.prewarm(&mut scratch, &self.fonts, fonts);
        }
        self.menu.window = Some(w);
    }

    /// What the dialog shows of itself now: [`MenuPainted`] (`None` while it is closed).
    /// `viewport` is the picture's size (the tooltip's box depends on it).
    pub(super) fn menu_painted_now(&self, viewport: (u32, u32)) -> Option<MenuPainted> {
        let w = self.menu_window()?;
        let scale = sf_ui::UiScale::filling(viewport.0, viewport.1);
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        // The tooltip's box is measured by drawing it with an empty clip on a scratch surface of
        // the picture's size (the tooltip flips to the other side of the pointer near an edge;
        // the zeroed pages of the scratch are never touched).
        let tip = w.hover_tip().and_then(|(tip, at)| {
            let mut scratch = Surface::new(viewport.0, viewport.1).ok()?;
            scratch.set_clip(Some(Rect::new(0, 0, 0, 0)));
            sf_ui::tooltip::draw(&mut scratch, fonts, scale, &tip, at)
        });
        Some(MenuPainted {
            confirm: w.confirming(),
            shape: w.shape_key(),
            page: w.page(),
            hot: w.hot_areas(),
            tip,
        })
    }

    /// Remember what the HUD picture now shows of the dialog, so the next change can repaint
    /// just what it touches (menuperf-r59).
    pub(super) fn note_menu_painted(&mut self, viewport: (u32, u32)) {
        if self.menu_gpu {
            // The dialog is not in the HUD picture: `menu_layer` keeps its own record.
            return;
        }
        self.menu_painted = self.menu_painted_now(viewport);
    }

    /// The dialog is up and its picture is the window's own layer, not part of the HUD's.
    pub(super) fn menu_gpu_active(&self) -> bool {
        self.menu_gpu && self.menu_open()
    }

    /// What the dialog changes in the HUD picture.
    pub(super) fn menu_key(&self) -> Option<u64> {
        if !self.menu_open() || self.menu_gpu {
            return None;
        }
        self.menu.window.as_ref().map(OptionsWindow::key)
    }

    /// The picture of the open dialog and its veil, for the window to lay over the HUD
    /// (menuperf2-r59). The picture is kept at the window's size; a change repaints the
    /// rectangles it touches (the same rule as the HUD zones: a hovered control, or the dialog's
    /// page and the tooltip's box) and the cursor's old and new box, and the window uploads
    /// those. Opening paints the dialog once, with no HUD under it; the veil and the dimming of
    /// the HUD are the window's shader.
    pub fn menu_layer(&mut self, viewport: (u32, u32)) -> Option<sf_render::MenuLayer> {
        if !self.menu_gpu_active() {
            self.menu_pic = None;
            return None;
        }
        let started = std::time::Instant::now();
        let viewport = (viewport.0.max(1), viewport.1.max(1));
        self.ensure_hud_fonts(viewport.1);
        let scale = sf_ui::UiScale::filling(viewport.0, viewport.1);
        let zone = sf_ui::hud::HudZones::new(scale);
        let window = self.menu.window.as_ref()?;
        let key = window.key();
        let dim = window.veil_alpha().unwrap_or(0);
        let page = window.page();
        let now = self.menu_painted_now(viewport);
        let t_now = started.elapsed().as_secs_f64() * 1000.0;
        let cursor_now = self.cursor_rect_any(scale);
        let mut pic = match self.menu_pic.take() {
            Some(pic) if pic.viewport == viewport => pic,
            _ => MenuPic {
                viewport,
                key,
                painted: None,
                cursor: None,
                frame: Arc::new(Surface::new(viewport.0, viewport.1).ok()?.into_frame()),
                rev: 0,
                base_rev: 0,
                changes: Vec::new(),
                fresh_box: Rect::new(0, 0, 0, 0),
                fresh: true,
                spare: None,
            },
        };
        let mut damage: Vec<Rect> = Vec::new();
        // The tooltip is drawn at the pointer (`OptionsWindow::hover_tip`), which the window's key
        // does not carry: a pointer moving over the same control moves the tooltip with the key
        // unchanged. Its box decides too, else the picture kept the old box while `painted`
        // recorded the new one, and leaving the control erased the recorded box only - the part
        // of the drawn tooltip outside the dialog stayed on screen (O5-12).
        let tip_moved =
            pic.painted.as_ref().and_then(|p| p.tip) != now.as_ref().and_then(|n| n.tip);
        if pic.fresh {
            damage.push(Rect::new(0, 0, viewport.0, viewport.1));
        } else if pic.key != key {
            match (&pic.painted, &now) {
                (Some(was), Some(now))
                    if was.shape == now.shape && was.hot.is_some() && now.hot.is_some() =>
                {
                    for area in was.hot.iter().flatten().chain(now.hot.iter().flatten()) {
                        damage.push(surface_rect(*area, HOT_MARGIN, scale));
                    }
                    damage.extend(was.tip);
                    damage.extend(now.tip);
                }
                (was, now) => {
                    damage.push(zone.menu(page));
                    if let Some(was) = was {
                        damage.push(zone.menu(was.page));
                        damage.extend(was.tip);
                    }
                    if let Some(now) = now {
                        damage.extend(now.tip);
                    }
                    // The confirm box's veil covers the whole window, up or taken away.
                    if was.as_ref().is_some_and(|w| w.confirm)
                        || now.as_ref().is_some_and(|n| n.confirm)
                    {
                        damage.push(Rect::new(0, 0, viewport.0, viewport.1));
                    }
                }
            }
        } else if tip_moved {
            // Only the tooltip moved: its old and its new box.
            damage.extend(pic.painted.as_ref().and_then(|p| p.tip));
            damage.extend(now.as_ref().and_then(|n| n.tip));
        }
        if pic.cursor != cursor_now {
            damage.extend(pic.cursor);
            damage.extend(cursor_now);
        }
        // A repaint that wants more than half the picture is one repaint of it all (the confirm
        // box's second veil covers the window).
        let repainted = !damage.is_empty();
        let mut repainted_area = 0u64;
        let (mut t_take, mut t_paint) = (0.0f64, 0.0f64);
        let mut backdrop_box: Option<Rect> = None;
        if repainted {
            let damage = merge_rects_tight(damage);
            repainted_area = damage.iter().map(|r| u64::from(r.w) * u64::from(r.h)).sum();
            let t_before = started.elapsed().as_secs_f64() * 1000.0;
            let prev_rev = pic.rev;
            // The spare picture, brought up to the current one by the rectangles painted since
            // it was current; else the current picture itself (copied when the window holds it).
            let spare_frame = match pic.spare.take() {
                Some((spare, spare_rev)) if !pic.fresh && spare_rev >= pic.base_rev => {
                    match Arc::try_unwrap(spare) {
                        Ok(mut frame)
                            if (frame.width, frame.height) == (viewport.0, viewport.1) =>
                        {
                            for (_, rect) in pic.changes.iter().filter(|(r, _)| *r > spare_rev) {
                                copy_rect(&pic.frame, &mut frame, *rect);
                            }
                            Some(frame)
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let (mut surface, old) = match spare_frame {
                Some(frame) => (
                    Surface::from_frame(frame).ok()?,
                    Some(Arc::clone(&pic.frame)),
                ),
                None if pic.fresh => (take_surface(&mut pic.frame)?, None),
                None => {
                    let old = Arc::clone(&pic.frame);
                    (Surface::from_frame(Frame::clone(&old)).ok()?, Some(old))
                }
            };
            t_take = started.elapsed().as_secs_f64() * 1000.0;
            // Only the first paint measures what it draws (the box a fresh texture uploads). A
            // later repaint writes inside its damage rectangles and nothing else, so those
            // bound it; leaving the tracking off lets every draw skip what the clip drops
            // (a hover over a settings row at 4K drew the whole page's controls to write 90 k
            // texels, 28-33 ms; residue-r60).
            let tracked = pic.fresh;
            surface.track(tracked);
            let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
            for rect in &damage {
                surface.set_clip(Some(*rect));
                // The page's backdrop comes back by row copies (it also clears the rectangle);
                // only the controls, the tooltip and the cursor are painted (menuperf3-r59).
                let baked = self
                    .menu
                    .window
                    .as_ref()
                    .and_then(|w| w.restore_backdrop(&mut surface));
                if let Some(painted) = baked {
                    backdrop_box = Some(backdrop_box.map_or(painted, |b| union_box(b, painted)));
                } else if !pic.fresh {
                    surface.clear_rect(*rect);
                }
                self.draw_menu_over(&mut surface, fonts, baked.is_some());
                self.draw_cursor_any(&mut surface, scale);
            }
            surface.set_clip(None);
            t_paint = started.elapsed().as_secs_f64() * 1000.0;
            let _ = t_before;
            // What the restored backdrop wrote is not tracked: its box counts as painted.
            let touched = if tracked {
                match (surface.touched(), backdrop_box) {
                    (Some(a), Some(b)) => Some(union_box(a, b)),
                    (a, b) => a.or(b),
                }
            } else {
                // (cut to the picture: a margin may reach past the window's edge)
                let (vw, vh) = (i64::from(viewport.0), i64::from(viewport.1));
                damage
                    .iter()
                    .filter_map(|r| {
                        let x0 = i64::from(r.x).max(0);
                        let y0 = i64::from(r.y).max(0);
                        let x1 = (i64::from(r.x) + i64::from(r.w)).min(vw);
                        let y1 = (i64::from(r.y) + i64::from(r.h)).min(vh);
                        (x1 > x0 && y1 > y0).then(|| {
                            Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
                        })
                    })
                    .reduce(union_box)
            };
            if let Some(touched) = touched {
                pic.fresh_box = if pic.fresh_box.is_empty() {
                    touched
                } else {
                    union_box(pic.fresh_box, touched)
                };
            }
            surface.track(false);
            pic.frame = Arc::new(surface.into_frame());
            pic.spare = old.map(|old| (old, prev_rev));
            self.menu_rev += 1;
            pic.rev = self.menu_rev;
            if pic.fresh {
                pic.base_rev = pic.rev;
                pic.changes.clear();
            }
            pic.changes.extend(damage.iter().map(|r| (pic.rev, *r)));
            const KEPT: usize = 64;
            if pic.changes.len() > KEPT {
                let cut = pic.changes.len() - KEPT;
                if let Some((rev, _)) = pic.changes.get(cut - 1) {
                    pic.base_rev = pic.base_rev.max(*rev);
                }
                pic.changes.drain(..cut);
            }
        }
        if self.hud_profile && repainted {
            eprintln!(
                "profile: menu layer {:.2} ms (painted_now {t_now:.1}, take {t_take:.1}, paint end {t_paint:.1}), {repainted_area} texels repainted",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        if self.hud_verify && repainted {
            self.verify_menu_layer(&pic.frame, viewport, scale);
        }
        pic.fresh = false;
        pic.key = key;
        pic.painted = now;
        pic.cursor = cursor_now;
        let layer = sf_render::MenuLayer {
            dim,
            layer: HudLayer {
                rev: pic.rev,
                base_rev: pic.base_rev,
                frame: Arc::clone(&pic.frame),
                changes: pic.changes.clone(),
            },
            fresh_box: pic.fresh_box,
        };
        self.menu_pic = Some(pic);
        Some(layer)
    }

    /// The self-check of the dialog's partial repaints (`OPENFORCE_HUD_VERIFY`, item 37): the kept
    /// picture against the dialog painted whole on an empty one; the pixels that differ are
    /// added to [`super::hud_frame::hud_mismatch_pixels`].
    fn verify_menu_layer(&self, kept: &Frame, viewport: (u32, u32), scale: sf_ui::UiScale) {
        let differing = self.menu_layer_differs(kept, viewport, scale);
        if let Some(first) = differing.first() {
            let w = kept.width.max(1) as usize;
            eprintln!(
                "spellforce: menu layer self-check: {} pixels differ from a full repaint, first at ({}, {})",
                differing.len(),
                first % w,
                first / w
            );
            super::hud_frame::note_mismatch(differing.len() as u64);
        }
    }

    /// How many pixels of the kept dialog layer differ from the dialog painted whole now (the
    /// guard test of the tooltip's repaint, O5-12; 0 while the dialog is closed).
    #[cfg(test)]
    pub(super) fn menu_layer_mismatch(&self, viewport: (u32, u32)) -> usize {
        let Some(pic) = self.menu_pic.as_ref() else {
            return 0;
        };
        let scale = sf_ui::UiScale::filling(viewport.0, viewport.1);
        self.menu_layer_differs(&pic.frame, viewport, scale).len()
    }

    /// The indices of the pixels where `kept` differs from the dialog painted whole.
    fn menu_layer_differs(
        &self,
        kept: &Frame,
        viewport: (u32, u32),
        scale: sf_ui::UiScale,
    ) -> Vec<usize> {
        let Ok(mut fresh) = Surface::new(viewport.0, viewport.1) else {
            return Vec::new();
        };
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        let baked = self
            .menu
            .window
            .as_ref()
            .and_then(|w| w.restore_backdrop(&mut fresh));
        self.draw_menu_over(&mut fresh, fonts, baked.is_some());
        self.draw_cursor_any(&mut fresh, scale);
        let fresh = fresh.into_frame();
        kept.rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(fresh.rgba8.as_chunks::<4>().0.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i)
            .collect()
    }

    /// The dialog without its veil, tooltip included, over a transparent picture.
    fn draw_menu_over(&self, surface: &mut Surface, fonts: &FontSet, backdrop_restored: bool) {
        if let Some(w) = self.menu.window.as_ref() {
            let mut paint =
                sf_ui::Paint::filling(surface, &self.fonts, fonts).with_skin_cache(w.skin_cache());
            if backdrop_restored {
                w.draw_front(&mut paint);
            } else {
                w.draw_over(&mut paint);
            }
        }
    }

    /// Draw the dialog over a surface of any size (the HUD's own picture).
    pub(super) fn draw_menu(&self, surface: &mut Surface, fonts: &FontSet) {
        if !self.menu_open() || self.menu_gpu {
            return;
        }
        if let Some(w) = self.menu.window.as_ref() {
            // The dialog's big skins are sampled once per window size (menuperf-r59).
            let mut paint =
                sf_ui::Paint::filling(surface, &self.fonts, fonts).with_skin_cache(w.skin_cache());
            w.draw(&mut paint);
        }
    }

    /// The dialog, for the scenario harness.
    pub fn menu_window(&self) -> Option<&OptionsWindow> {
        self.menu.window.as_ref().filter(|_| self.menu.open)
    }
}
