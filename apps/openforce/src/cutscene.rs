// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscenes in the running game (`docs/spec/CUTSCENE-01.md`): the client side of what the
//! scripts' cutscene actions publish.
//!
//! * [`CutsceneScreen`]: the letterbox (`CUiCutScene`, 0x00A24B10: a top bar and a bottom bar that
//!   slide in over 1000 ms, the HUD hidden), the subtitle line of the bottom bar and the
//!   speaker's portrait in its detail view (CUTSCENE-01-05b);
//! * [`CameraDirector`]: which camera owns the view - a cutscene's scripted flights
//!   (`sf_render::cutscene_camera`), the dialog shot, or the standard camera.
//!
//! Both only read the sim: the camera's clock is the sim tick plus the frame's interpolation.

use sf_render::cutscene_camera::CutsceneCamera;
use sf_render::hud::{Rect, Surface};
use sf_render::math::Vec3;
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_ui::hud::{self, Area};
use sf_ui::{DialogCmd, FontSet, Speaker, TagTexts};

/// The letterbox bars' heights on the 1024 x 768 canvas (0x00A24FE0: 33 and 123 units).
pub const TOP_BAR: u32 = 33;
pub const BOTTOM_BAR: u32 = 123;
/// The slide of the bars, in ticks (1000 ms, `CUiCutScene` +0x380).
pub const SLIDE_TICKS: u64 = 10;
/// The subtitle label's left edge and width inside the bottom bar (0x00A24FE0: 162, 848).
const SUBTITLE_X: i32 = 162;
const SUBTITLE_WIDTH: u32 = 848;
/// The first line's ink top below the bottom bar's own top (`scale.y(12)`).
const SUBTITLE_TOP: i32 = 12;
/// How many wrapped lines the label shows at most (the original's box holds five).
const SUBTITLE_LINES: usize = 5;
/// The cutscene speaker's portrait: the screen's detail view `<>dvDetailView` at
/// (10, 655, 141 x 113) on the 1024 x 768 canvas (`0x00A24FE0`, `FUN_00a31f30(10, 0x28f, 0x8d,
/// 0x71)`), left of the subtitle inside the bottom bar (645..768).
pub const PORTRAIT: Area = (10, 655, 141, 113);
/// The headroom a cutscene speaker's posed head keeps below the portrait's top edge, in canvas
/// pixels (a lift of the camera up, measured over the whole talk clip and the idle: [`sf_ui::Bust::with_cutscene_headroom`]).
pub const PORTRAIT_HEAD_MARGIN: f32 = 2.0;
/// The portrait's top inside the bottom bar: 655 - (768 - 123) = 10.
const PORTRAIT_TOP_IN_BAR: i32 = 10;

/// The subtitle drawn under the bars: the pen it starts at, the first line's top, the pitch and
/// the lines (the speaker's name first, then the wrapped text). [`CutsceneScreen::draw_scaled`]
/// paints it and [`CutsceneScreen::boxes`] measures the box it covers, both from this one
/// placement, so a repaint's box cannot miss a line the drawing puts down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subtitle {
    pub x: i32,
    /// The first line's ink top.
    pub top: i32,
    /// The pitch between two lines.
    pub step: i32,
    /// A line's ink stays inside its top plus this many rows (the face's cell).
    pub cell: i32,
    /// A line's ink starts up to this many rows above its top (the face's ink top).
    pub ink_top: i32,
    /// Whether the first line is the speaker's name (drawn in the name's colour).
    pub speaker_line: bool,
    pub lines: Vec<String>,
    /// The widest line's pen advance.
    pub width: i32,
}

/// One line the cutscene screen shows: its localised text, when its speech ends, and who speaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutsceneLine {
    /// The localised text.
    pub text: String,
    /// The tick the speaker's speech stops (`IS_TALKING` clears); the line itself stays until the
    /// next line replaces it or the cutscene ends (the shipped Init leaves the line duration
    /// callback at +0x354 zero, so the cleanup callback 0x00A25540 is never timed in from
    /// 0x00A256B0).
    pub until: u64,
    /// The speaker's script id (0 = the avatar).
    pub npc: u32,
    /// The speaker's figure slot when it stands on the map (`None`: the lookup `0x006AC960`
    /// answers no record, whose zeroed kind 0 clears the detail view `0x00A33A10`).
    pub slot: Option<u16>,
    /// The line's spoken-line serial (`spoken_line_started`), keying the talk movie's clock.
    pub talk_key: u64,
    /// The hash of the text that picks the talk variant (the dialog portraits' rule).
    pub text_hash: u64,
}

/// The cutscene screen while a cutscene runs.
#[derive(Clone, Debug, Default)]
pub struct CutsceneScreen {
    since: u64,
    /// The tick the end began (the bars slide out).
    closing: Option<u64>,
    /// The line shown now; `None` before the first line and from the end's slide-out on.
    line: Option<CutsceneLine>,
    /// The name of the line's speaker (empty: unknown).
    speaker: String,
}

/// Apply one cutscene event to the screen; returns the speech the shell must play.
pub fn apply_event(
    screen: &mut Option<CutsceneScreen>,
    event: &CutsceneEvent,
    texts: &TagTexts,
    speaker_name: &str,
) -> Vec<DialogCmd> {
    match event {
        CutsceneEvent::Begin { tick } => {
            *screen = Some(CutsceneScreen {
                since: *tick,
                ..CutsceneScreen::default()
            });
            Vec::new()
        }
        CutsceneEvent::End { tick } => {
            if let Some(s) = screen.as_mut() {
                s.closing = Some(*tick);
                s.line = None;
                s.speaker.clear();
            }
            vec![DialogCmd::StopSpeech]
        }
        CutsceneEvent::Line(line) => {
            if let Some(s) = screen.as_mut() {
                let text = texts.resolve(&line.tag, &line.text);
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                use std::hash::{Hash, Hasher};
                text.hash(&mut hasher);
                s.line = Some(CutsceneLine {
                    text,
                    until: line.until,
                    npc: line.npc,
                    slot: line.slot,
                    talk_key: crate::ingame::bustanim::spoken_line_started(),
                    text_hash: hasher.finish(),
                });
                s.speaker = speaker_name.to_string();
            }
            let speaker = if line.npc == 0 {
                Speaker::Hero
            } else {
                Speaker::Npc
            };
            vec![DialogCmd::Speak {
                speaker,
                tag: line.tag.clone(),
            }]
        }
        CutsceneEvent::Camera(_) => Vec::new(),
    }
}

/// Drop the screen once the bars have slid out.
pub fn tick(screen: &mut Option<CutsceneScreen>, now: u64) {
    if screen
        .as_ref()
        .and_then(|s| s.closing)
        .is_some_and(|c| now >= c + SLIDE_TICKS)
    {
        *screen = None;
    }
}

impl CutsceneScreen {
    /// How far the bars are in, 0..=1.
    fn shown(&self, now: u64) -> f32 {
        let opened = (now.saturating_sub(self.since) as f32 / SLIDE_TICKS as f32).min(1.0);
        match self.closing {
            Some(c) => opened.min(1.0 - (now.saturating_sub(c) as f32 / SLIDE_TICKS as f32)),
            None => opened,
        }
        .clamp(0.0, 1.0)
    }

    /// What the drawing depends on (the HUD cache key): the bars' slide and the line shown.
    /// A line stays until the next line replaces it or the cutscene ends (the original's line
    /// timer is never started in the shipped screen, see [`CutsceneLine::until`]).
    pub fn key(&self, now: u64) -> (u32, Option<(&str, &str)>) {
        let line = self
            .line
            .as_ref()
            .map(|l| (l.text.as_str(), self.speaker.as_str()));
        ((self.shown(now) * 100.0) as u32, line)
    }

    /// The line shown now, if any.
    pub fn line(&self) -> Option<&CutsceneLine> {
        self.line.as_ref()
    }

    /// Whether a subtitle line shows now.
    pub fn has_line(&self) -> bool {
        self.line.is_some()
    }

    /// The speaker's name of the line shown now (empty: unknown).
    pub fn speaker(&self) -> &str {
        self.speaker.as_str()
    }

    /// The portrait's figure slot: the line's speaker when it has a map figure, else `None`
    /// (before the first line, on a line without a record, and from the end's slide-out on).
    pub fn portrait_slot(&self) -> Option<u16> {
        self.line.as_ref().and_then(|l| l.slot)
    }

    /// The portrait's rectangle on a surface `height` pixels high at `now`: the detail view
    /// inside the bottom bar, which slides with the bar (its relative place inside the bar is
    /// [`PORTRAIT_TOP_IN_BAR`]; at full bar this is (10, 655, 141, 113) on the 1024 x 768 canvas).
    fn portrait_rect(
        &self,
        scale: sf_ui::UiScale,
        height: u32,
        bottom: u32,
    ) -> (i32, i32, u32, u32) {
        let (pw, ph) = hud::portrait_pixels(PORTRAIT, scale);
        let x = scale.x(PORTRAIT.0);
        let y = height.saturating_sub(bottom) as i32 + scale.y(PORTRAIT_TOP_IN_BAR);
        (x, y, pw, ph)
    }

    /// The bars' rows at `now` on a picture `height` pixels high: the top bar's and the bottom
    /// bar's (both slide with [`CutsceneScreen::shown`]).
    fn bars(&self, scale: sf_ui::UiScale, height: u32, now: u64) -> (u32, u32) {
        let shown = self.shown(now);
        let top = (scale.y(i32::try_from(TOP_BAR).unwrap_or(0)) as f32 * shown).round() as u32;
        let bottom =
            (scale.y(i32::try_from(BOTTOM_BAR).unwrap_or(0)) as f32 * shown).round() as u32;
        (top.min(height), bottom.min(height))
    }

    /// The subtitle's placement at `now`, when a line shows.
    pub fn subtitle(
        &self,
        fonts: &FontSet,
        scale: sf_ui::UiScale,
        height: u32,
        now: u64,
    ) -> Option<Subtitle> {
        let (_, bottom) = self.bars(scale, height, now);
        let (_, Some((text, speaker))) = self.key(now) else {
            return None;
        };
        let face = fonts.get(sf_ui::dialog::DIALOG_FONT)?;
        // Lines two thirds of the glyph cell apart (the sheet cell has room above and below).
        let step = (i32::from(face.table().cell()) * 2 / 3).max(12);
        let wrap_width = u32::try_from(scale.x(i32::try_from(SUBTITLE_WIDTH).unwrap_or(0)))
            .unwrap_or(0)
            .max(40);
        // The speaker's name leads the subtitle (the dialog window's name label, font 6 here).
        let mut lines: Vec<String> = Vec::new();
        let speaker_line = !speaker.is_empty();
        if speaker_line {
            lines.push(speaker.to_string());
        }
        lines.extend(
            sf_ui::dialog::wrap_text(text, wrap_width, &|s| face.text_width(s))
                .into_iter()
                .take(SUBTITLE_LINES),
        );
        let width = lines
            .iter()
            .map(|l| i32::try_from(face.text_width(l)).unwrap_or(i32::MAX))
            .max()
            .unwrap_or(0);
        Some(Subtitle {
            x: scale.x(SUBTITLE_X),
            top: height.saturating_sub(bottom) as i32 + scale.y(SUBTITLE_TOP),
            step,
            cell: i32::from(face.table().cell()),
            ink_top: i32::from(face.table().ink_top()),
            speaker_line,
            lines,
            width,
        })
    }

    /// Every rectangle the screen paints at `now` in a picture of `size`: the top bar, the
    /// bottom bar, the subtitle's box and the portrait's box (surface pixels). A repaint clipped
    /// to these, and to the boxes of the state before, leaves exactly the pixels a whole draw
    /// does. The four slots are fixed - the subtitle's and the portrait's are empty rectangles
    /// while no line shows - so the HUD's cutscene layer compares slot with slot and cannot
    /// mistake a hidden bar for a line (C: dropping empty boxes shifted the indices).
    pub fn boxes(
        &self,
        fonts: &FontSet,
        scale: sf_ui::UiScale,
        size: (u32, u32),
        now: u64,
    ) -> Vec<Rect> {
        let (w, h) = size;
        let picture = Rect::new(0, 0, w, h);
        let (top, bottom) = self.bars(scale, h, now);
        let subtitle = match self.subtitle(fonts, scale, h, now) {
            Some(sub) => {
                let lines = i32::try_from(sub.lines.len()).unwrap_or(0).max(1);
                // A glyph's ink starts at `top - ink_top` and can reach a cell past the pen's
                // advance; the box takes both.
                let x0 = sub.x.saturating_sub(sub.cell);
                let y0 = sub.top.saturating_sub(sub.ink_top);
                let x1 = sub.x.saturating_add(sub.width).saturating_add(sub.cell);
                let y1 = sub
                    .top
                    .saturating_add((lines - 1).saturating_mul(sub.step))
                    .saturating_sub(sub.ink_top)
                    .saturating_add(sub.cell);
                Rect::new(
                    x0,
                    y0,
                    u32::try_from((x1 - x0).max(0)).unwrap_or(0),
                    u32::try_from((y1 - y0).max(0)).unwrap_or(0),
                )
                .intersection(picture)
            }
            None => Rect::new(0, 0, 0, 0),
        };
        let portrait = if self.line.is_some() {
            let (x, y, pw, ph) = self.portrait_rect(scale, h, bottom);
            Rect::new(x, y, pw, ph).intersection(picture)
        } else {
            Rect::new(0, 0, 0, 0)
        };
        vec![
            Rect::new(0, 0, w, top).intersection(picture),
            Rect::new(0, h.saturating_sub(bottom) as i32, w, bottom).intersection(picture),
            subtitle,
            portrait,
        ]
    }

    /// The bars, the portrait and the subtitle on the canvas.
    pub fn draw(
        &self,
        canvas: &mut Surface,
        fonts: &FontSet,
        now: u64,
        portrait: Option<&Surface>,
    ) {
        let scale = sf_ui::UiScale::IDENTITY;
        self.draw_with_scale(canvas, fonts, scale, now, portrait);
    }

    /// The bars, the portrait and the subtitle drawn straight at a window's resolution (J10):
    /// the canvas is stretched per axis and the text is the **window's** face at its native
    /// size, snapped to whole pixels, so a low window shows crisp text instead of a bilinearly
    /// downscaled canvas.
    pub fn draw_scaled(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: sf_ui::UiScale,
        now: u64,
        portrait: Option<&Surface>,
    ) {
        self.draw_with_scale(surface, fonts, scale, now, portrait);
    }

    fn draw_with_scale(
        &self,
        canvas: &mut Surface,
        fonts: &FontSet,
        scale: sf_ui::UiScale,
        now: u64,
        portrait: Option<&Surface>,
    ) {
        let (width, height) = (canvas.width(), canvas.height());
        let (top, bottom) = self.bars(scale, height, now);
        let black = [0, 0, 0, 255];
        canvas.fill_rect(Rect::new(0, 0, width, top), black);
        let bottom_y = height.saturating_sub(bottom);
        canvas.fill_rect(Rect::new(0, bottom_y as i32, width, bottom), black);
        // The portrait is drawn by the HUD's own portrait renderer (the dialog squares' path) at
        // the detail view's cut-out; it slides with the bottom bar and lies left of the subtitle.
        if let (Some(pic), true) = (portrait, self.line.is_some()) {
            let (x, y, _, _) = self.portrait_rect(scale, height, bottom);
            hud::blit(canvas, pic, x, y);
        }
        let (Some(face), Some(sub)) = (
            fonts.get(sf_ui::dialog::DIALOG_FONT),
            self.subtitle(fonts, scale, height, now),
        ) else {
            return;
        };
        for (i, line) in sub.lines.iter().enumerate() {
            let y = sub
                .top
                .saturating_add(i32::try_from(i).unwrap_or(0).saturating_mul(sub.step));
            let tint = if sub.speaker_line && i == 0 {
                [0xD5, 0xC9, 0x8F]
            } else {
                [0xCB, 0xCB, 0xCB]
            };
            face.draw_text_tinted(canvas, sub.x, y, line, tint);
        }
    }
}

/// The time constant (seconds) of the follow smoothing of a figure the camera looks at. The
/// engine's camera takes the fraction `dt / (dt + 0.3)` of the way to its target each frame
/// (0x007E4280 with 0x004DE610); the trace shows no glide on the step-wise aim itself, so the
/// constant is applied here to the figure's anchor, which jumps a cell (1.4 units) at a time
/// (ours: the owner's round-41 finding, a following shot was rocky).
pub const FOLLOW_SECONDS: f64 = 0.3;

/// An anchor farther than this (world units) from where the smoothed one is has jumped (a
/// teleport, a despawn and respawn): the smoothed point snaps instead of gliding across the map.
pub const FOLLOW_SNAP: f64 = 12.0;

/// Move `from` towards `to` over `dt` seconds with the time constant [`FOLLOW_SECONDS`]
/// (exponential, frame-rate independent); snaps for a jump over [`FOLLOW_SNAP`].
pub fn follow_step(from: [f64; 3], to: [f64; 3], dt: f64) -> [f64; 3] {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > FOLLOW_SNAP {
        return to;
    }
    let k = 1.0 - (-dt.max(0.0) / FOLLOW_SECONDS).exp();
    [from[0] + d[0] * k, from[1] + d[1] * k, from[2] + d[2] * k]
}

/// Who owns the view this frame.
#[derive(Default)]
pub struct CameraDirector {
    camera: CutsceneCamera,
    /// The tick the running camera program reached the client.
    program_tick: u64,
    pub notes: Vec<String>,
    /// The smoothed anchors by script id and the sim time (seconds) they were last moved to.
    followed: std::collections::BTreeMap<i32, [f64; 3]>,
    followed_at: Option<f64>,
}

impl CameraDirector {
    /// Start a camera program the scripts sent at `tick`.
    pub fn program(&mut self, tick: u64, script: &str, read: &dyn Fn(&str) -> Option<String>) {
        self.camera.run_program(script, read);
        self.program_tick = tick;
        self.notes.append(&mut self.camera.notes);
    }

    /// The cutscene ended: give the view back.
    pub fn stop(&mut self) {
        self.camera.stop();
        self.followed.clear();
        self.followed_at = None;
    }

    /// The anchors the camera looks at, smoothed (see [`FOLLOW_SECONDS`]): each id moves towards
    /// its raw position by the sim time since the last call; a new id starts on its position.
    pub fn smooth_anchors(
        &mut self,
        tick: u64,
        alpha: f32,
        raw: &std::collections::BTreeMap<i32, [f64; 3]>,
    ) -> std::collections::BTreeMap<i32, [f64; 3]> {
        let now = (tick as f64 + f64::from(alpha)) * 0.1;
        let dt = self
            .followed_at
            .map_or(f64::INFINITY, |at| (now - at).max(0.0));
        self.followed_at = Some(now);
        self.followed.retain(|id, _| raw.contains_key(id));
        for (id, to) in raw {
            let next = match self.followed.get(id) {
                Some(from) if dt.is_finite() && dt < 2.0 => follow_step(*from, *to, dt),
                _ => *to,
            };
            self.followed.insert(*id, next);
        }
        self.followed.clone()
    }

    pub fn scripted(&self) -> bool {
        self.camera.active()
    }

    /// The scripted program's `SetViewAngles(fx, fy)` lens, radians, when it set one
    /// (0x007E9CC0, CAM-01-08).
    pub fn view_angles(&self) -> Option<(f32, f32)> {
        self.camera.view_angles()
    }

    /// The scripted camera at sim time `tick + alpha`; `anchors` gives a figure's ground
    /// position by script id (0 = the avatar).
    pub fn scripted_view(
        &mut self,
        tick: u64,
        alpha: f32,
        anchors: &dyn Fn(i32) -> Option<[f64; 3]>,
    ) -> Option<(Vec3, Vec3)> {
        // [trace T-001] the flight is one tenth of a second in at the end of its first tick.
        let seconds = (tick.saturating_sub(self.program_tick) as f64 + f64::from(alpha)) * 0.1;
        self.camera.advance_to(seconds, anchors);
        self.camera.view()
    }

    /// The dialog shot over the listener's shoulder at the talker: the eye from the two grounds,
    /// the aim at the talker's head-bone height (DIALOG-01-32).
    pub fn dialog_view_sized(
        listener: [f64; 3],
        talker: [f64; 3],
        talker_head: f64,
    ) -> Option<(Vec3, Vec3)> {
        sf_render::cutscene_camera::dialog_view_sized(listener, talker, talker_head)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    // The test reads the one figure it inserts (key 5) back out of the anchor map.
    #[allow(clippy::indexing_slicing)]
    #[test]
    fn a_followed_figure_is_approached_not_snapped() {
        // A figure stepping one cell (1.4) per 0.4 s: the aim lags and never jumps a cell.
        let mut d = CameraDirector::default();
        let mut raw = std::collections::BTreeMap::new();
        raw.insert(5, [0.0, 0.0, 0.0]);
        let first = d.smooth_anchors(100, 0.0, &raw);
        assert_eq!(first[&5], [0.0, 0.0, 0.0]);
        let mut last = 0.0;
        let mut biggest = 0.0f64;
        for step in 1..=40u64 {
            // 10 frames per sim tick for 4 ticks per cell: the raw point is the cell.
            let cell = (step / 10) as f64 * 1.4;
            raw.insert(5, [cell, 0.0, 0.0]);
            let p = d.smooth_anchors(100 + step / 10, (step % 10) as f32 / 10.0, &raw)[&5][0];
            biggest = biggest.max(p - last);
            last = p;
        }
        assert!(
            biggest < 0.7,
            "no frame moves the aim a half cell: {biggest}"
        );
        // The raw cell is 5.6 after 0.4 s; the aim follows but lags behind it.
        assert!(last > 1.0 && last < 5.6, "it follows and lags: {last}");
    }

    #[test]
    fn a_teleport_snaps_the_follow() {
        assert_eq!(
            follow_step([0.0; 3], [50.0, 0.0, 0.0], 0.1),
            [50.0, 0.0, 0.0]
        );
        let slid = follow_step([0.0; 3], [1.0, 0.0, 0.0], 0.3)[0];
        assert!((slid - 0.632).abs() < 0.01, "{slid}");
    }

    #[test]
    fn the_bars_slide_in_and_out() {
        let mut screen = None;
        let texts = TagTexts::default();
        apply_event(&mut screen, &CutsceneEvent::Begin { tick: 100 }, &texts, "");
        let s = screen.as_ref().unwrap();
        assert_eq!(s.key(100).0, 0);
        assert_eq!(s.key(110).0, 100);
        apply_event(&mut screen, &CutsceneEvent::End { tick: 200 }, &texts, "");
        tick(&mut screen, 205);
        assert_eq!(screen.as_ref().unwrap().key(205).0, 50);
        tick(&mut screen, 210);
        assert!(screen.is_none());
    }

    #[test]
    fn the_cutscene_portrait_is_the_engines_detail_view_and_never_covers_the_subtitle() {
        assert_eq!(PORTRAIT, (10, 655, 141, 113));
        let mut screen = None;
        let texts = TagTexts::default();
        apply_event(
            &mut screen,
            &CutsceneEvent::Begin { tick: 100 },
            &texts,
            "Rohen",
        );
        let fonts = FontSet::new();
        let s = screen.as_ref().unwrap();
        // Before the first line the portrait's box is empty.
        let boxes = s.boxes(&fonts, sf_ui::UiScale::IDENTITY, (1024, 768), 110);
        assert_eq!(boxes.len(), 4);
        assert_eq!(boxes[3], Rect::new(0, 0, 0, 0));
        apply_event(
            &mut screen,
            &CutsceneEvent::Line(sf_scriptapi::cutscene::CutLine {
                tick: 110,
                npc: 3107,
                slot: Some(7),
                tag: "t".into(),
                text: "A line.".into(),
                colour: 0,
                until: 200,
            }),
            &texts,
            "Rohen",
        );
        let s = screen.as_ref().unwrap();
        let boxes1024 = s.boxes(&fonts, sf_ui::UiScale::IDENTITY, (1024, 768), 120);
        assert_eq!(boxes1024[3], Rect::new(10, 655, 141, 113));
        // At every window size the portrait's right edge stays left of the subtitle's left
        // edge (162 canvas), whichever language wraps the text.
        for (w, h) in [(1280u32, 720u32), (1920, 1080), (3840, 2160)] {
            let scale = sf_ui::UiScale::filling(w, h);
            let (px, py, pw, ph) = s.portrait_rect(
                scale,
                h,
                scale.y(i32::try_from(BOTTOM_BAR).unwrap_or(0)) as u32,
            );
            assert!(
                px + i32::try_from(pw).unwrap_or(0) <= scale.x(SUBTITLE_X),
                "{w}x{h}: portrait ends {} before subtitle x {}",
                px + i32::try_from(pw).unwrap_or(0),
                scale.x(SUBTITLE_X)
            );
            assert!(py >= 0 && ph > 0 && py + i32::try_from(ph).unwrap_or(0) <= h as i32 + 1);
        }
        // The line stays after its speech ends until the next line or the end (timer never
        // started in the shipped screen: callback +0x354 stays zero).
        assert!(s.has_line());
        assert!(s.key(300).1.is_some(), "the line stays past its speech end");
        assert!(s.has_line());
        assert_eq!(s.portrait_slot(), Some(7));
        // A line without a figure clears the portrait's slot while the subtitle stays.
        apply_event(
            &mut screen,
            &CutsceneEvent::Line(sf_scriptapi::cutscene::CutLine {
                tick: 300,
                npc: 9999,
                slot: None,
                tag: "t2".into(),
                text: "Narrator.".into(),
                colour: 0,
                until: 400,
            }),
            &texts,
            "",
        );
        let s = screen.as_ref().unwrap();
        assert!(s.has_line());
        assert_eq!(s.portrait_slot(), None);
        // The end clears both the line and the portrait at once (0x00A24E60).
        apply_event(&mut screen, &CutsceneEvent::End { tick: 500 }, &texts, "");
        let s = screen.as_ref().unwrap();
        assert!(!s.has_line());
        let boxes = s.boxes(&fonts, sf_ui::UiScale::IDENTITY, (1024, 768), 500);
        assert_eq!(boxes[3], Rect::new(0, 0, 0, 0));
    }
}
