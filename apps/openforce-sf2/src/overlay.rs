// SPDX-License-Identifier: GPL-3.0-or-later
//! The 2-D overlay: a status line, errors, the offered dialog choices and the script lines, drawn
//! with [`crate::font`] into a premultiplied [`HudLayer`]. Only a changed overlay is repainted,
//! and only the rectangles it covers are uploaded.

use std::sync::Arc;

use sf_render::error::R;
use sf_render::gpu::Frame;
use sf_render::hud::{FontAtlas, Rect, Surface};
use sf_render::HudLayer;

use crate::font::{self, ADVANCE, INK_HEIGHT};

/// The step between two lines.
const LINE_STEP: u32 = INK_HEIGHT + 4;
/// The margin to the window's edge and the padding inside a panel.
const MARGIN: i32 = 8;
const PAD: i32 = 4;
/// The window height the overlay is drawn for at its own size; a taller window magnifies it by a
/// whole factor, so the small face stays readable on a high-resolution screen.
const PLAIN_HEIGHT: u32 = 720;

/// The whole magnification of the overlay in a window of `viewport`.
#[must_use]
pub fn magnification(viewport: (u32, u32)) -> u32 {
    (viewport.1 / PLAIN_HEIGHT).max(1)
}

/// A frame of `viewport` showing `small` magnified `k` times. Only the rows and columns of
/// `covered` (in `small`'s texels) hold anything; the rest stays clear, so a changing line costs
/// its panels and not the whole screen.
fn magnify(small: Frame, viewport: (u32, u32), k: u32, covered: Option<Rect>) -> Frame {
    if k <= 1 {
        return small;
    }
    let (width, height) = (viewport.0 as usize, viewport.1 as usize);
    let k = k as usize;
    let from_width = small.width as usize;
    let mut rgba8 = vec![0u8; width * height * 4];
    if let Some(area) = covered {
        let left = (area.x.max(0) as usize).min(from_width);
        let right = (left + area.w as usize).min(from_width).min(width / k);
        let top = area.y.max(0) as usize;
        let bottom = (top + area.h as usize)
            .min(small.height as usize)
            .min(height / k);
        for y in top..bottom {
            let mut line = Vec::with_capacity((right - left) * k * 4);
            let from = (y * from_width + left) * 4;
            let Some(source) = small.rgba8.get(from..from + (right - left) * 4) else {
                continue;
            };
            for texel in source.as_chunks::<4>().0 {
                for _ in 0..k {
                    line.extend_from_slice(texel);
                }
            }
            for dy in 0..k {
                let at = ((y * k + dy) * width + left * k) * 4;
                if let Some(slot) = rgba8.get_mut(at..at + line.len()) {
                    slot.copy_from_slice(&line);
                }
            }
        }
    }
    Frame {
        width: viewport.0,
        height: viewport.1,
        rgba8,
    }
}

/// The panel behind the text.
const PANEL: [u8; 4] = [0, 0, 0, 170];

const WHITE: [u8; 3] = [236, 232, 220];
const SPEECH: [u8; 3] = [255, 240, 170];
const CHOICE: [u8; 3] = [170, 220, 255];
const ERROR: [u8; 3] = [255, 120, 100];

/// What the overlay shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    /// The top line.
    pub status: String,
    /// Errors, newest last.
    pub errors: Vec<String>,
    /// Script lines, oldest first.
    pub speech: Vec<String>,
    /// The offered choices, already numbered.
    pub choices: Vec<String>,
}

/// One placed line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub x: i32,
    pub y: i32,
    pub text: String,
    pub rgb: [u8; 3],
}

/// A laid-out overlay: the text and the panels behind it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub lines: Vec<Placed>,
    pub panels: Vec<Rect>,
}

/// Break `text` into pieces of at most `columns` characters, at spaces where it can.
#[must_use]
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let whole = text.trim_end();
    // A line that fits keeps its own spacing.
    if !whole.is_empty() && whole.chars().count() <= columns {
        return vec![whole.to_string()];
    }
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let have = line.chars().count();
        let need = word.chars().count();
        if have > 0 && have + 1 + need > columns {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        for c in word.chars() {
            if line.chars().count() >= columns {
                out.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn block(layout: &mut Layout, y: i32, lines: &[(String, [u8; 3])]) -> i32 {
    if lines.is_empty() {
        return y;
    }
    let widest = lines
        .iter()
        .map(|(t, _)| t.chars().count() as u32 * ADVANCE)
        .max()
        .unwrap_or(0);
    let height = lines.len() as u32 * LINE_STEP;
    layout.panels.push(Rect::new(
        MARGIN,
        y,
        widest + 2 * PAD as u32,
        height + PAD as u32,
    ));
    let mut at = y + PAD;
    for (text, rgb) in lines {
        layout.lines.push(Placed {
            x: MARGIN + PAD,
            y: at,
            text: text.clone(),
            rgb: *rgb,
        });
        at += LINE_STEP as i32;
    }
    y + height as i32 + PAD
}

fn height_of(lines: usize) -> i32 {
    if lines == 0 {
        0
    } else {
        lines as i32 * LINE_STEP as i32 + PAD
    }
}

/// Place the content in a window of `viewport`: status and errors at the top, choices above the
/// speech lines at the bottom.
#[must_use]
pub fn layout(content: &Content, viewport: (u32, u32)) -> Layout {
    let usable = viewport.0.saturating_sub(2 * (MARGIN + PAD) as u32);
    let columns = (usable / ADVANCE).max(8) as usize;
    let wrapped = |lines: &[String], rgb: [u8; 3]| -> Vec<(String, [u8; 3])> {
        lines
            .iter()
            .flat_map(|l| wrap(&font::printable(l), columns))
            .map(|l| (l, rgb))
            .collect()
    };
    let mut out = Layout::default();
    let status = wrapped(std::slice::from_ref(&content.status), WHITE);
    let y = block(&mut out, MARGIN, &status);
    block(&mut out, y + PAD, &wrapped(&content.errors, ERROR));
    let speech = wrapped(&content.speech, SPEECH);
    let choices = wrapped(&content.choices, CHOICE);
    let bottom = viewport.1 as i32 - MARGIN;
    let speech_top = bottom - height_of(speech.len());
    block(&mut out, speech_top, &speech);
    let choices_top = speech_top - height_of(choices.len()) - PAD;
    block(&mut out, choices_top, &choices);
    out
}

/// The overlay's state between frames.
pub struct Overlay {
    face: FontAtlas,
    shown: Option<(Content, (u32, u32))>,
    covered: Option<Rect>,
    layer: Option<HudLayer>,
    rev: u64,
}

impl std::fmt::Debug for Overlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overlay")
            .field("rev", &self.rev)
            .finish_non_exhaustive()
    }
}

impl Overlay {
    /// An overlay with the built-in face.
    ///
    /// # Errors
    ///
    /// The face cannot be built.
    pub fn new() -> R<Self> {
        Ok(Self {
            face: font::atlas()?,
            shown: None,
            covered: None,
            layer: None,
            rev: 0,
        })
    }

    /// The layer showing `content` in a window of `viewport`; `None` for an empty window.
    pub fn layer(&mut self, content: &Content, viewport: (u32, u32)) -> Option<HudLayer> {
        let same = self
            .shown
            .as_ref()
            .is_some_and(|(c, v)| c == content && *v == viewport);
        if same {
            return self.layer.clone();
        }
        let resized = self.shown.as_ref().is_none_or(|(_, v)| *v != viewport);
        let k = magnification(viewport);
        let logical = (viewport.0 / k, viewport.1 / k);
        let mut surface = Surface::new(logical.0, logical.1).ok()?;
        let plan = layout(content, logical);
        for panel in &plan.panels {
            surface.fill_rect(*panel, PANEL);
        }
        for line in &plan.lines {
            self.face
                .draw_text_tinted(&mut surface, line.x, line.y, &line.text, line.rgb);
        }
        let covered = plan.panels.iter().copied().reduce(|a, b| a.union(b));
        let changed = [covered, self.covered]
            .into_iter()
            .flatten()
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::new(0, 0, 0, 0));
        self.rev += 1;
        let rev = self.rev;
        let layer = HudLayer {
            rev,
            // A resized window holds nothing that fits: everything is uploaded.
            base_rev: if resized { rev } else { rev - 1 },
            frame: Arc::new(magnify(surface.into_frame(), viewport, k, covered)),
            changes: if resized {
                Vec::new()
            } else {
                let at = |v: i32| v.saturating_mul(k as i32);
                vec![(
                    rev,
                    Rect::new(at(changed.x), at(changed.y), changed.w * k, changed.h * k),
                )]
            },
        };
        self.covered = covered;
        self.shown = Some((content.clone(), viewport));
        self.layer = Some(layer.clone());
        Some(layer)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn content() -> Content {
        Content {
            status: "p301  tick 12".to_string(),
            errors: Vec::new(),
            speech: vec!["Einar: Wohl wahr.".to_string()],
            choices: vec!["1  yes".to_string(), "2  no".to_string()],
        }
    }

    #[test]
    fn long_text_wraps_at_spaces_and_splits_long_words() {
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("abcdefg h", 3), ["abc", "def", "g h"]);
        assert!(wrap("  ", 10).is_empty());
    }

    #[test]
    fn status_is_on_top_and_choices_stand_above_the_speech() {
        let plan = layout(&content(), (800, 600));
        assert_eq!(plan.lines[0].text, "p301  tick 12");
        assert!(plan.lines[0].y < 40);
        let y = |needle: &str| {
            plan.lines
                .iter()
                .find(|l| l.text.starts_with(needle))
                .unwrap()
                .y
        };
        assert!(y("1  yes") < y("2  no"));
        assert!(y("2  no") < y("Einar"));
        assert!(y("Einar") + INK_HEIGHT as i32 <= 600 - MARGIN);
        for panel in &plan.panels {
            assert!(panel.x >= 0 && panel.y >= 0, "{panel:?}");
        }
    }

    #[test]
    fn a_tall_window_magnifies_the_overlay_by_a_whole_factor() {
        assert_eq!(magnification((1280, 720)), 1);
        assert_eq!(magnification((1920, 1080)), 1);
        assert_eq!(magnification((2560, 1440)), 2);
        assert_eq!(magnification((3840, 2160)), 3);
        let mut overlay = Overlay::new().unwrap();
        let big = overlay.layer(&content(), (1280, 1440)).unwrap();
        assert_eq!((big.frame.width, big.frame.height), (1280, 1440));
        // The panel's corner covers a 2 x 2 block of the magnified picture.
        for (x, y) in [(16usize, 16usize), (17, 17)] {
            let at = (y * 1280 + x) * 4;
            assert_eq!(&big.frame.rgba8[at..at + 4], &PANEL, "{x},{y}");
        }
        let mut other = content();
        other.status = "p301  tick 13".to_string();
        let next = overlay.layer(&other, (1280, 1440)).unwrap();
        let (_, changed) = next.changes[0];
        assert_eq!((changed.x % 2, changed.w % 2), (0, 0));
    }

    #[test]
    fn only_a_changed_overlay_gets_a_new_revision() {
        let mut overlay = Overlay::new().unwrap();
        let first = overlay.layer(&content(), (320, 240)).unwrap();
        assert_eq!(first.rev, first.base_rev);
        let same = overlay.layer(&content(), (320, 240)).unwrap();
        assert_eq!(same.rev, first.rev);
        let mut other = content();
        other.status = "p301  tick 13".to_string();
        let next = overlay.layer(&other, (320, 240)).unwrap();
        assert_eq!(next.rev, first.rev + 1);
        assert_eq!(next.base_rev, first.rev);
        assert_eq!(next.changes.len(), 1);
        assert!(next.frame.rgba8.iter().any(|b| *b != 0));
        // The picture is premultiplied: a panel texel is black with partial cover.
        let at = (MARGIN as usize + 1) + (MARGIN as usize + 1) * 320;
        assert_eq!(&next.frame.rgba8[at * 4..at * 4 + 4], &PANEL);
        let resized = overlay.layer(&other, (400, 240)).unwrap();
        assert_eq!(resized.rev, resized.base_rev);
        assert_eq!(overlay.layer(&other, (0, 0)).map(|l| l.rev), None);
    }
}
