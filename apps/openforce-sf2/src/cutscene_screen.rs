// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene letterbox and subtitles (`SF2-CUT-LETTERBOX`) drawn with OpenForce's own face.
//!
//! The engine builds two XML windows with the game screen: `gui_cutscene_top.xml` and
//! `gui_cutscene_bottom.xml` (the `_01` variants are chosen by a settings byte). The bottom one
//! carries the two labels the line player fills by name: the speaker (right-aligned) and the text
//! (`src: 0x00641E40 [decomp]`). Their geometry on the 1024x768 canvas is the data's: the top band
//! is 75 units high, the bottom 95, the speaker label 150 wide and the text label 850 wide at
//! x = 150, both 100 high (`[data base\ui\dialogs\gui_cutscene_top_01.xml,
//! gui_cutscene_bottom_01.xml]`).
//!
//! The begin/end animation's unit and curve are unread (the report's probe P5), so the bars are
//! **cut** in and out here: they are drawn whenever a scene runs and gone when it ends. Their
//! heights and the label columns are the measured values, and the wrapping width is the text
//! label's 850 units.
//!
//! The picture is a full-window [`HudLayer`]: during a scene the app draws this instead of the
//! status/notice overlay, which is the engine's own behaviour (the begin swaps the screen's input
//! state and hides the labels; the HUD's visibility is open, P5) and what the player sees.

use std::sync::Arc;

use sf_render::error::R;
use sf_render::gpu::Frame;
use sf_render::hud::{FontAtlas, Rect, Surface};
use sf_render::HudLayer;

use crate::font::{self, ADVANCE};
use crate::overlay::magnification;

/// The canvas the shipped `_01` layers are laid out on (`[data]`).
pub const CANVAS: (u32, u32) = (1024, 768);
/// `gui_cutscene_top_01.xml`: the top band's height, in canvas units.
pub const TOP_HEIGHT: u32 = 75;
/// `gui_cutscene_bottom_01.xml`: the bottom band's height.
pub const BOTTOM_HEIGHT: u32 = 95;
/// The speaker label's width, right-aligned (`gui_cutscene_bottom_npc_lbl`): `0..150`.
pub const SPEAKER_WIDTH: u32 = 150;
/// The text label's left edge (`gui_cutscene_bottom_text_lbl`): `150`.
pub const TEXT_X: u32 = 150;
/// The text label's width: the subtitle wraps at these 850 canvas units.
pub const TEXT_WIDTH: u32 = 850;

/// The gap between two subtitle lines, in canvas units.
const LINE_STEP: u32 = crate::font::INK_HEIGHT + 4;
/// The padding between a band's top edge and its first label.
const PAD: i32 = 6;

/// A black band: the letterbox is opaque.
const BAND: [u8; 4] = [0, 0, 0, 255];
/// The subtitle ink. The shipped label's own colour is in the XML's skin, which is not read;
/// OpenForce's overlay cream stands in for it.
const INK: [u8; 3] = [236, 232, 220];
/// The speaker's ink is dimmer than the line's.
const SPEAKER_INK: [u8; 3] = [255, 240, 170];

/// One line on the screen: the speaker's name (right-aligned in its column) and the wrapped text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caption {
    /// The speaker's name; empty for a line without one.
    pub speaker: String,
    /// The line's display text, without its performance cues.
    pub text: String,
}

/// A viewport's cutscene geometry, in that viewport's own pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bars {
    /// The top band.
    pub top: Rect,
    /// The bottom band (the speaker and text labels sit inside its top edge).
    pub bottom: Rect,
    /// The speaker label's column, right-aligned.
    pub speaker: Rect,
    /// The text label's column.
    pub text: Rect,
}

/// The bands and label columns of a window `viewport` pixels big.
///
/// The canvas is scaled by the window's height (the UI's vertical scale, as the overlay does);
/// the band heights and label columns are the XML's values times that scale.
#[must_use]
pub fn bars(viewport: (u32, u32)) -> Bars {
    let (width, height) = viewport;
    let k = magnification(viewport);
    let (logical_w, logical_h) = (width / k, height / k);
    let scale = |units: u32| -> u32 {
        ((f64::from(units) * f64::from(logical_h) / f64::from(CANVAS.1)).round() as i64)
            .clamp(0, i64::from(u32::MAX)) as u32
    };
    let top_h = scale(TOP_HEIGHT).min(logical_h);
    let bottom_h = scale(BOTTOM_HEIGHT).min(logical_h);
    let bottom_y = i32::try_from(logical_h - bottom_h).unwrap_or(0);
    let speaker_w = scale(SPEAKER_WIDTH).min(logical_w);
    let text_x = scale(TEXT_X).min(logical_w);
    let text_w = scale(TEXT_WIDTH).min(logical_w.saturating_sub(text_x));
    let label_h = bottom_h;
    let at = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    Bars {
        top: Rect::new(0, 0, logical_w, top_h),
        bottom: Rect::new(0, bottom_y, logical_w, bottom_h),
        speaker: Rect::new(0, bottom_y, speaker_w, label_h),
        text: Rect::new(at(text_x), bottom_y, text_w, label_h),
    }
}

/// The columns the subtitle wraps at: the text label's width in the window's pixels.
#[must_use]
pub fn columns(viewport: (u32, u32)) -> usize {
    (bars(viewport).text.w / ADVANCE).max(8) as usize
}

/// The screen's state between frames: the last caption drawn and the layer it made.
#[derive(Debug)]
pub struct Screen {
    face: FontAtlas,
    shown: Option<(Option<Caption>, (u32, u32))>,
    layer: Option<HudLayer>,
    rev: u64,
}

impl Screen {
    /// A screen with the built-in face.
    ///
    /// # Errors
    ///
    /// The face cannot be built.
    pub fn new() -> R<Self> {
        Ok(Self {
            face: font::atlas()?,
            shown: None,
            layer: None,
            rev: 0,
        })
    }

    /// The layer to draw: the bars, and the caption inside the bottom one when there is a line.
    /// `None` for an empty window.
    ///
    /// The layer is a whole-window picture (the bands are opaque and the rest is clear), so a
    /// revision lists the whole frame as changed: the window's texture may hold the player's HUD
    /// from before the scene, and a partial update would leave its pixels behind.
    pub fn layer(&mut self, caption: Option<&Caption>, viewport: (u32, u32)) -> Option<HudLayer> {
        let caption = caption.cloned();
        let same = self
            .shown
            .as_ref()
            .is_some_and(|(c, v)| c == &caption && *v == viewport);
        if same {
            return self.layer.clone();
        }
        if viewport.0 == 0 || viewport.1 == 0 {
            return None;
        }
        let k = magnification(viewport);
        let logical = (viewport.0 / k, viewport.1 / k);
        let mut surface = Surface::new(logical.0, logical.1).ok()?;
        let plan = bars(viewport);
        surface.fill_rect(plan.top, BAND);
        surface.fill_rect(plan.bottom, BAND);
        if let Some(caption) = &caption {
            draw(&self.face, &mut surface, &plan, caption);
        }
        self.rev = self.rev.saturating_add(1);
        let rev = self.rev;
        let image = magnify_whole(surface.into_frame(), viewport, k);
        let whole = Rect::new(0, 0, viewport.0, viewport.1);
        let layer = HudLayer {
            rev,
            // The window may hold the player's HUD at any revision: upload the whole picture.
            base_rev: 0,
            frame: Arc::new(image),
            changes: vec![(rev, whole)],
        };
        self.shown = Some((caption, viewport));
        self.layer = Some(layer.clone());
        Some(layer)
    }
}

/// Paint one caption into the bottom band: the speaker right-aligned in its column, the text
/// wrapped at the label's width below/next to it.
fn draw(face: &FontAtlas, surface: &mut Surface, plan: &Bars, caption: &Caption) {
    let speaker = font::printable(&caption.speaker);
    let speaker_px = face.text_width(&speaker);
    let right = i32::try_from(plan.speaker.w).unwrap_or(0) - 4;
    let speaker_x = (right - i32::try_from(speaker_px).unwrap_or(0)).max(0);
    face.draw_text_tinted(
        surface,
        speaker_x,
        plan.bottom.y + PAD,
        &speaker,
        SPEAKER_INK,
    );
    let text_px = plan.text.w;
    let columns = (text_px / ADVANCE).max(8) as usize;
    let lines = crate::overlay::wrap(&font::printable(&caption.text), columns);
    let mut y = plan.bottom.y + PAD;
    let limit = plan
        .bottom
        .y
        .saturating_add(i32::try_from(plan.bottom.h).unwrap_or(0));
    for line in lines {
        if y + i32::try_from(crate::font::INK_HEIGHT).unwrap_or(0) > limit {
            break;
        }
        face.draw_text_tinted(surface, plan.text.x, y, &line, INK);
        y += i32::try_from(LINE_STEP).unwrap_or(0);
    }
}

/// [`crate::overlay`]'s whole-frame magnification: `k` is at least 1, so `k == 1` copies.
fn magnify_whole(small: Frame, viewport: (u32, u32), k: u32) -> Frame {
    if k <= 1 {
        return small;
    }
    let (width, height) = (viewport.0 as usize, viewport.1 as usize);
    let k = k as usize;
    let from_width = small.width as usize;
    let mut rgba8 = vec![0u8; width * height * 4];
    for y in 0..small.height as usize {
        let from = y * from_width * 4;
        let Some(row) = small.rgba8.get(from..from + from_width * 4) else {
            continue;
        };
        let mut line = Vec::with_capacity(from_width * k * 4);
        for texel in row.as_chunks::<4>().0 {
            for _ in 0..k {
                line.extend_from_slice(texel);
            }
        }
        for dy in 0..k {
            let at = ((y * k + dy) * width) * 4;
            if let Some(slot) = rgba8.get_mut(at..at + line.len()) {
                slot.copy_from_slice(&line);
            }
        }
    }
    Frame {
        width: viewport.0,
        height: viewport.1,
        rgba8,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn the_bands_and_labels_are_the_xml_geometry() {
        // The `_01` files on their own canvas: top 75 high at the top, bottom 95 at the bottom,
        // the speaker column 150 wide and the text column 850 wide from x = 150.
        let plan = bars((1024, 768));
        assert_eq!(plan.top, Rect::new(0, 0, 1024, 75));
        assert_eq!(plan.bottom, Rect::new(0, 673, 1024, 95));
        assert_eq!(plan.speaker, Rect::new(0, 673, 150, 95));
        assert_eq!(plan.text, Rect::new(150, 673, 850, 95));
        // A 1280x720 window scales by its height (720/768): the bands and columns with it.
        let plan = bars((1280, 720));
        assert_eq!(plan.top.h, 70);
        assert_eq!(plan.bottom.h, 89);
        assert_eq!(plan.bottom.y, 720 - 89);
        assert_eq!(plan.speaker.w, 141);
        assert_eq!(plan.text.x, 141);
        assert_eq!(plan.text.w, 797);
        // Wrapping at 850 canvas units is 70 columns of the face's advance.
        assert_eq!(columns((1024, 768)), 70);
    }

    #[test]
    fn a_scene_draws_opaque_bars_and_nothing_between_them() {
        let mut screen = Screen::new().unwrap();
        let layer = screen.layer(None, (1024, 768)).unwrap();
        let frame = &layer.frame;
        let texel = |x: usize, y: usize| {
            let at = (y * frame.width as usize + x) * 4;
            frame.rgba8[at..at + 4].try_into().unwrap_or([0u8; 4])
        };
        // The top and bottom bands are black and opaque...
        assert_eq!(texel(500, 10), BAND);
        assert_eq!(texel(500, 760), BAND);
        // ...and the world between them shows through.
        assert_eq!(texel(500, 384), [0, 0, 0, 0]);
        // The bands are the whole window's width.
        assert_eq!(texel(0, 0), BAND);
        assert_eq!(texel(1023, 767), BAND);
        // A whole-window change list: the window's texture held the HUD before.
        assert_eq!(layer.changes, vec![(layer.rev, Rect::new(0, 0, 1024, 768))]);
    }

    #[test]
    fn a_caption_paints_its_text_inside_the_bottom_band() {
        let caption = Caption {
            speaker: "Bor".to_string(),
            text: "So beginnt es also, das Ende der Welt.".to_string(),
        };
        let mut screen = Screen::new().unwrap();
        let layer = screen.layer(Some(&caption), (1024, 768)).unwrap();
        let frame = &layer.frame;
        let band = bars((1024, 768)).bottom;
        let mut ink_in_band = 0;
        let mut ink_outside = 0;
        for y in 0..frame.height as usize {
            for x in 0..frame.width as usize {
                let at = (y * frame.width as usize + x) * 4;
                let texel = &frame.rgba8[at..at + 4];
                // The subtitle's ink is not the band's black.
                if texel[..3] != [0, 0, 0] {
                    let inside = (band.x..band.x + i32::try_from(band.w).unwrap())
                        .contains(&(x as i32))
                        && (band.y..band.y + i32::try_from(band.h).unwrap()).contains(&(y as i32));
                    if inside {
                        ink_in_band += 1;
                    } else {
                        ink_outside += 1;
                    }
                }
            }
        }
        assert!(ink_in_band > 0, "the caption is painted");
        assert_eq!(ink_outside, 0, "nothing is painted outside the bottom band");
    }

    #[test]
    fn a_new_line_or_window_rebuilds_and_the_same_one_is_cached() {
        let mut screen = Screen::new().unwrap();
        let one = Caption {
            speaker: "Bor".to_string(),
            text: "Wohl wahr.".to_string(),
        };
        let first = screen.layer(Some(&one), (1280, 720)).unwrap();
        let same = screen.layer(Some(&one), (1280, 720)).unwrap();
        assert_eq!(first.rev, same.rev);
        let two = Caption {
            speaker: "pl_HumanAvatar".to_string(),
            text: "Dann los.".to_string(),
        };
        let next = screen.layer(Some(&two), (1280, 720)).unwrap();
        assert_eq!(next.rev, first.rev + 1);
        let resized = screen.layer(Some(&two), (1024, 768)).unwrap();
        assert_eq!(resized.rev, next.rev + 1);
        assert_eq!((resized.frame.width, resized.frame.height), (1024, 768));
        assert_eq!(screen.layer(Some(&two), (0, 0)).map(|l| l.rev), None);
    }

    #[test]
    fn a_tall_window_magnifies_the_whole_screen() {
        let mut screen = Screen::new().unwrap();
        let layer = screen.layer(None, (1280, 1440)).unwrap();
        assert_eq!((layer.frame.width, layer.frame.height), (1280, 1440));
        // The top band's rows are doubled (2 x 70 logical rows at the top of a 720-tall canvas).
        let texel = |x: usize, y: usize| {
            let at = (y * 1280 + x) * 4;
            layer.frame.rgba8[at..at + 4].try_into().unwrap_or([0u8; 4])
        };
        assert_eq!(texel(8, 8), BAND);
        assert_eq!(texel(8, 139), BAND);
        assert_eq!(texel(8, 141), [0, 0, 0, 0]);
    }
}
