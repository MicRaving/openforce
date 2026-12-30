// SPDX-License-Identifier: GPL-3.0-or-later
//! The box a script's info text stands in (`SetInfoText`, the tutorial's tips): the original's
//! `<Cont>HintAltTutorial` (0x00A51600, UI-01-361). A black panel at 0.8 opacity, right of the
//! middle and above the command row; it grows upward once its foot would pass canvas row 703.

use sf_render::hud::{FontAtlas, Rect, Surface};

use crate::skin::{Skin, UiScale};
use crate::text::FontSet;

/// The box's left edge, its wanted top edge and the widest it gets, canvas pixels (0x00A51600).
const PLACE: (i32, i32, i32) = (534, 595, 297);
/// The canvas row its foot never passes (0x00A51600).
const FOOT: i32 = 703;
/// The margin around the text, canvas pixels (0x00937190).
const MARGIN: i32 = 6;
/// The text's face (0x00936BC0).
const FACE: u8 = 8;
/// Black at 0.8 (0x00A51600).
const FILL: [u8; 4] = [0, 0, 0, 204];
/// The close button's side, canvas pixels (0x00938F40).
const CLOSE: i32 = 15;
/// The close button's picture (0x00938F40).
pub(crate) const CLOSE_SKIN: &str = "ui_btn_dropdown_arrow_scrolldown_default";
/// The canvas area the box can cover, for repaints: room for some twenty lines.
pub const REACH: (i32, i32, u32, u32) = (530, 400, 325, 308);

/// What the box says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct InfoBox {
    pub text: String,
    pub colour: [u8; 3],
    /// The text ends by itself (`ClearAfterSpeech`): the box has its close button and a click
    /// on it takes the text away (0x00939390).
    pub closes: bool,
}

/// The box laid out for one window.
struct Layout<'a> {
    face: &'a FontAtlas,
    lines: Vec<String>,
    rect: Rect,
}

impl InfoBox {
    fn layout<'a>(&self, fonts: &'a FontSet, scale: UiScale) -> Option<Layout<'a>> {
        if self.text.is_empty() {
            return None;
        }
        let face = fonts.get(FACE)?;
        let margin = (scale.x(MARGIN), scale.y(MARGIN));
        let room = u32::try_from(scale.x(PLACE.2) - 2 * margin.0).ok()?;
        let lines = crate::tooltip::wrap(&self.text, room.max(40), &|s| face.text_width(s));
        let text_w = lines.iter().map(|l| face.text_width(l)).max().unwrap_or(0);
        let button = if self.closes { scale.x(CLOSE) } else { 0 };
        let w = i32::try_from(text_w).ok()? + 2 * margin.0 + button;
        let line_h = i32::from(face.table().line_height());
        let h = line_h * i32::try_from(lines.len()).ok()? + 2 * margin.1;
        let y = scale.y(PLACE.1).min((scale.y(FOOT) - h).max(0));
        Some(Layout {
            face,
            lines,
            rect: Rect::new(
                scale.x(PLACE.0),
                y,
                u32::try_from(w).ok()?,
                u32::try_from(h).ok()?,
            ),
        })
    }

    /// The box in surface pixels, `None` while there is nothing to say.
    pub fn rect(&self, fonts: &FontSet, scale: UiScale) -> Option<Rect> {
        self.layout(fonts, scale).map(|l| l.rect)
    }

    /// Draw the box; answers the glyph texels written.
    pub(crate) fn draw(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        close: Option<&Skin>,
    ) -> u64 {
        let Some(at) = self.layout(fonts, scale) else {
            return 0;
        };
        surface.fill_rect(at.rect, FILL);
        if let (true, Some(skin)) = (self.closes, close) {
            let right = at.rect.x + i32::try_from(at.rect.w).unwrap_or(0);
            skin.draw_scaled(surface, right - scale.x(CLOSE), at.rect.y, 255, scale);
        }
        let step = i32::from(at.face.table().line_height());
        let (x, top) = (at.rect.x + scale.x(MARGIN), at.rect.y + scale.y(MARGIN));
        (0..)
            .zip(&at.lines)
            .map(|(i, line)| {
                at.face
                    .draw_text_tinted(surface, x, top + step * i, line, self.colour)
            })
            .sum()
    }
}
