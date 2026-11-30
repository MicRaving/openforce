// SPDX-License-Identifier: GPL-3.0-or-later
//! The hint window that follows the pointer over a HUD control, a spell slot or an item
//! (`UI-01-44`).
//!
//! The original has two levels: a short hint string set with `SetHint` (a UI string id, e.g.
//! 0x1995 for the monument button) and an extended tooltip (`SetExtTooltip`, a key of chunk 2059
//! `ext_descriptions` holding a header text and a body text). The window is a bordered label
//! (`CMnuHintExt`, label `<Ctrl>lbHintExtText`, face 8) drawn over everything else.
//!
//! A disabled control explains itself: [`Tip::alerts`] holds the requirements that are not met
//! and draws them in the warning colour, like the original's red-marked requirement rows
//! (`UI-01-06`: a disabled button "may carry a hint explaining why"; the item tooltip's red
//! requirement rows, `ITEM-01-5`).
//!
//! The look is **draft**: the box art, the placement rule and the show delay of the original were
//! not read to the end; this module draws a dark box with a thin light border to the lower right
//! of the pointer and flips it to the other side where it would leave the window.

use sf_render::hud::{Rect, Surface};

use crate::skin::UiScale;
use crate::text::FontSet;

/// The face of the header line (the plain cut of the HUD's face size).
const TITLE_FONT: u8 = 8;
/// The face of the body lines.
const BODY_FONT: u8 = 6;
/// The widest the text may get, in canvas pixels (draft).
const MAX_TEXT_WIDTH: i32 = 260;
/// Inner padding, canvas pixels.
const PAD: i32 = 5;
/// Offset of the box from the pointer, canvas pixels.
const OFFSET: (i32, i32) = (14, 18);

const TITLE_COLOUR: [u8; 3] = [255, 222, 130];
const BODY_COLOUR: [u8; 3] = [240, 236, 220];
const FILL: [u8; 4] = [22, 17, 10, 238];
const BORDER: [u8; 4] = [176, 154, 96, 255];

const BETTER_COLOUR: [u8; 3] = [96, 224, 96];
const WORSE_COLOUR: [u8; 3] = [236, 84, 72];
const VALUE_COLOUR: [u8; 3] = [255, 255, 255];
/// The grey of a label that only informs (Casting Time, the original's style 0x117).
const GREY_COLOUR: [u8; 3] = [170, 170, 170];
/// The green of the general text under a facts tooltip (the screenshot of the original).
const GENERAL_COLOUR: [u8; 3] = [0, 222, 140];
/// The widest the lines of a facts tooltip get, canvas pixels (ours: the original wraps wider).
const FACT_WIDTH: i32 = 340;
/// Gap between the columns of the stat table, canvas pixels.
const COLUMN_GAP: i32 = 10;

/// How a stat row's difference to the worn item reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    /// No difference shown (the item is the worn one, or nothing is worn there).
    #[default]
    Plain,
    /// The hovered item is better on this row (green `+n`).
    Better,
    /// The hovered item is worse on this row (red `-n`).
    Worse,
}

/// One row of the stat table under a tooltip: a label, its value and the difference to the
/// item worn in the same place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StatRow {
    pub label: String,
    pub value: String,
    /// The difference text (`+3`, `-1.5`); empty when none is shown.
    pub delta: String,
    pub tone: Tone,
}

/// One line of the item and unit tooltip the original builds (UI-01-135): a label in the hint
/// colour (gold, or grey for [Fact::grey]) followed by its value in white, wrapped as one flow.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Fact {
    pub label: String,
    pub value: String,
    pub grey: bool,
}

/// What a tooltip says: a header line, an optional body, the missing requirements marked red
/// and an optional stat table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Tip {
    pub title: String,
    /// The value that follows the title on its line, in white (Level: 3; the title ends with
    /// the label).
    pub head_value: String,
    /// The lines under the title (UI-01-135); with them the body is the general text, in green.
    pub facts: Vec<Fact>,
    pub body: String,
    /// The requirements that are not met, each on its own line in the warning colour (the
    /// original's item requirement rows work this way: the missing thing is marked, ITEM-01-5).
    pub alerts: Vec<String>,
    pub rows: Vec<StatRow>,
}

impl Tip {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Tip {
        Tip {
            title: title.into(),
            head_value: String::new(),
            facts: Vec::new(),
            body: body.into(),
            alerts: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Add the stat table.
    pub fn with_rows(mut self, rows: Vec<StatRow>) -> Tip {
        self.rows = rows;
        self
    }

    /// Add the value after the title and the fact lines (the original's item/unit tooltip).
    pub fn with_facts(mut self, head_value: impl Into<String>, facts: Vec<Fact>) -> Tip {
        self.head_value = head_value.into();
        self.facts = facts;
        self
    }

    /// Add the missing requirements (drawn red, one line each).
    pub fn with_alerts(mut self, alerts: Vec<String>) -> Tip {
        self.alerts = alerts;
        self
    }

    /// Whether there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty()
            && self.facts.is_empty()
            && self.body.is_empty()
            && self.alerts.is_empty()
            && self.rows.is_empty()
    }
}

/// Break `text` into lines no wider than `max` pixels (greedy, on spaces; a word wider than the
/// line stands alone). Explicit newlines are kept.
pub fn wrap(text: &str, max: u32, width: &dyn Fn(&str) -> u32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if line.is_empty() || width(&candidate) <= max {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    lines
}

/// Draw `tip` for a pointer at canvas position `at` onto a surface the canvas is stretched over by
/// `scale`. Sizes and the box are in surface pixels (the faces are the window's, UI-01-36).
/// Returns the box (everything the tooltip paints lies inside it), or `None` when nothing is drawn.
pub fn draw(
    surface: &mut Surface,
    fonts: &FontSet,
    scale: UiScale,
    tip: &Tip,
    at: (i32, i32),
) -> Option<Rect> {
    if tip.is_empty() {
        return None;
    }
    let (Some(title_face), Some(body_face)) = (fonts.get(TITLE_FONT), fonts.get(BODY_FONT)) else {
        return None;
    };
    let max = u32::try_from(scale.x(if tip.facts.is_empty() {
        MAX_TEXT_WIDTH
    } else {
        FACT_WIDTH
    }))
    .unwrap_or(0)
    .max(40);
    // The fact lines: runs of (word, colour), wrapped greedily; the empty words keep the original's
    // double spaces.
    let fact_lines: Vec<Vec<(String, [u8; 3])>> = tip
        .facts
        .iter()
        .flat_map(|f| {
            let label = if f.grey { GREY_COLOUR } else { TITLE_COLOUR };
            let words = f
                .label
                .split(' ')
                .map(|w| (w, label))
                .chain(f.value.split(' ').map(|w| (w, VALUE_COLOUR)));
            let mut lines: Vec<Vec<(String, [u8; 3])>> = vec![Vec::new()];
            let mut line = String::new();
            for (word, colour) in words {
                let candidate = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if !line.is_empty() && body_face.text_width(&candidate) > max {
                    lines.push(Vec::new());
                    line = word.to_string();
                } else {
                    line = candidate;
                }
                if let Some(last) = lines.last_mut() {
                    last.push((word.to_string(), colour));
                }
            }
            lines
        })
        .collect();
    let fact_w = |l: &[(String, [u8; 3])]| {
        let text: Vec<&str> = l.iter().map(|(w, _)| w.as_str()).collect();
        body_face.text_width(&text.join(" "))
    };
    let title_lines = wrap(&tip.title, max, &|s| title_face.text_width(s));
    let body_lines = wrap(&tip.body, max, &|s| body_face.text_width(s));
    let alert_lines: Vec<String> = tip
        .alerts
        .iter()
        .flat_map(|a| wrap(a, max, &|s| body_face.text_width(s)))
        .collect();
    let title_lh = i32::from(title_face.table().line_height());
    let body_lh = i32::from(body_face.table().line_height());
    let title_n = if tip.title.is_empty() {
        0
    } else {
        title_lines.len()
    };
    let body_n = if tip.body.is_empty() {
        0
    } else {
        body_lines.len()
    };
    let alert_n = alert_lines.len();
    let fact_n = fact_lines.len();
    let head_w = if tip.head_value.is_empty() {
        0
    } else {
        let last = title_lines.last().map_or("", String::as_str);
        title_face.text_width(&format!("{last} {}", tip.head_value))
    };
    let gap_x = scale.x(COLUMN_GAP);
    let col = |f: &dyn Fn(&StatRow) -> &str| {
        tip.rows
            .iter()
            .map(|r| i32::try_from(body_face.text_width(f(r))).unwrap_or(0))
            .max()
            .unwrap_or(0)
    };
    let (label_w, value_w, delta_w) = (col(&|r| &r.label), col(&|r| &r.value), col(&|r| &r.delta));
    let table_w = if tip.rows.is_empty() {
        0
    } else {
        label_w + gap_x + value_w + if delta_w > 0 { gap_x + delta_w } else { 0 }
    };
    let rows_n = i32::try_from(tip.rows.len()).unwrap_or(0);
    let text_w = title_lines
        .iter()
        .take(title_n)
        .map(|l| title_face.text_width(l))
        .chain(
            body_lines
                .iter()
                .take(body_n)
                .map(|l| body_face.text_width(l)),
        )
        .chain(alert_lines.iter().map(|l| body_face.text_width(l)))
        .chain(fact_lines.iter().map(|l| fact_w(l)))
        .chain(std::iter::once(head_w))
        .max()
        .unwrap_or(0)
        .max(u32::try_from(table_w).unwrap_or(0));
    let (pad_x, pad_y) = (scale.x(PAD), scale.y(PAD));
    let w = i32::try_from(text_w).unwrap_or(0) + 2 * pad_x;
    let gap = scale.y(2);
    let sections = i32::from(title_n > 0)
        + i32::from(fact_n > 0)
        + i32::from(body_n > 0)
        + i32::from(alert_n > 0)
        + i32::from(rows_n > 0);
    let gaps = (sections - 1).max(0);
    let h = title_lh * i32::try_from(title_n).unwrap_or(0)
        + body_lh
            * (i32::try_from(body_n).unwrap_or(0)
                + i32::try_from(alert_n).unwrap_or(0)
                + i32::try_from(fact_n).unwrap_or(0)
                + rows_n)
        + gap * gaps
        + 2 * pad_y;
    let (sw, sh) = (
        i32::try_from(surface.width()).unwrap_or(0),
        i32::try_from(surface.height()).unwrap_or(0),
    );
    let (px, py) = (scale.x(at.0), scale.y(at.1));
    let mut x = px + scale.x(OFFSET.0);
    let mut y = py + scale.y(OFFSET.1);
    if x + w > sw {
        x = (px - scale.x(OFFSET.0) - w).max(0);
    }
    if y + h > sh {
        y = (py - scale.y(OFFSET.1) - h).max(0);
    }
    let rect = |x: i32, y: i32, w: i32, h: i32| {
        Rect::new(
            x,
            y,
            u32::try_from(w.max(0)).unwrap_or(0),
            u32::try_from(h.max(0)).unwrap_or(0),
        )
    };
    let line = scale.x(1).max(1);
    surface.fill_rect(rect(x, y, w, h), BORDER);
    surface.fill_rect(rect(x + line, y + line, w - 2 * line, h - 2 * line), FILL);
    let mut ty = y + pad_y;
    for l in title_lines.iter().take(title_n) {
        title_face.draw_text_tinted(surface, x + pad_x, ty, l, TITLE_COLOUR);
        ty += title_lh;
    }
    if !tip.head_value.is_empty() && title_n > 0 {
        let last = title_lines.last().map_or("", String::as_str);
        let at_x =
            x + pad_x + i32::try_from(title_face.text_width(&format!("{last} "))).unwrap_or(0);
        title_face.draw_text_tinted(surface, at_x, ty - title_lh, &tip.head_value, VALUE_COLOUR);
    }
    if title_n > 0 && (fact_n > 0 || body_n > 0 || alert_n > 0 || rows_n > 0) {
        ty += gap;
    }
    let space = i32::try_from(body_face.text_width(" "))
        .unwrap_or(0)
        .max(scale.x(3));
    for l in &fact_lines {
        let mut cx = x + pad_x;
        for (word, colour) in l {
            body_face.draw_text_tinted(surface, cx, ty, word, *colour);
            cx += i32::try_from(body_face.text_width(word)).unwrap_or(0) + space;
        }
        ty += body_lh;
    }
    if fact_n > 0 && (body_n > 0 || alert_n > 0 || rows_n > 0) {
        ty += gap;
    }
    let body_colour = if tip.facts.is_empty() {
        BODY_COLOUR
    } else {
        GENERAL_COLOUR
    };
    for l in body_lines.iter().take(body_n) {
        body_face.draw_text_tinted(surface, x + pad_x, ty, l, body_colour);
        ty += body_lh;
    }
    if body_n > 0 && (alert_n > 0 || rows_n > 0) {
        ty += gap;
    }
    for l in &alert_lines {
        body_face.draw_text_tinted(surface, x + pad_x, ty, l, WORSE_COLOUR);
        ty += body_lh;
    }
    if alert_n > 0 && rows_n > 0 {
        ty += gap;
    }
    let value_right = x + pad_x + label_w + gap_x + value_w;
    for r in &tip.rows {
        body_face.draw_text_tinted(surface, x + pad_x, ty, &r.label, BODY_COLOUR);
        let vw = i32::try_from(body_face.text_width(&r.value)).unwrap_or(0);
        body_face.draw_text_tinted(surface, value_right - vw, ty, &r.value, VALUE_COLOUR);
        if !r.delta.is_empty() {
            let colour = match r.tone {
                Tone::Better => BETTER_COLOUR,
                Tone::Worse => WORSE_COLOUR,
                Tone::Plain => BODY_COLOUR,
            };
            body_face.draw_text_tinted(surface, value_right + gap_x, ty, &r.delta, colour);
        }
        ty += body_lh;
    }
    Some(rect(x, y, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_breaks_on_spaces_and_keeps_newlines() {
        let w = |s: &str| u32::try_from(s.chars().count()).unwrap_or(0);
        let lines = wrap("aaa bbb ccc\nddd", 7, &w);
        assert_eq!(lines, vec!["aaa bbb", "ccc", "ddd"]);
        assert_eq!(wrap("toolongword x", 3, &w), vec!["toolongword", "x"]);
    }

    #[test]
    fn an_empty_tip_is_empty() {
        assert!(Tip::default().is_empty());
        assert!(!Tip::new("a", "").is_empty());
    }

    /// A 512x512 RGBA sheet in which every glyph has the advance of `advance` texels and one
    /// 200/255-covered ink texel, so a drawn line shows as one row of one texel per glyph.
    fn bar_face(advance: u32) -> sf_render::hud::FontAtlas {
        let sheet = 512u32;
        let cell = sheet / 16;
        let mut px = vec![0u8; (sheet * sheet * 4) as usize];
        for index in 0..224u32 {
            let (x0, y0) = ((index % 16) * cell, (index / 16) * cell);
            px[(((y0 + 2) * sheet + x0 + 2) * 4 + 3) as usize] = 200;
            for step in 0..advance {
                px[(((y0 + cell - 1) * sheet + x0 + step) * 4 + 3) as usize] = 255;
            }
        }
        sf_render::hud::FontAtlas::from_rgba("bars", sheet, sheet, &px).expect("sheet")
    }

    /// One drawn row: the colours found on it, left to right, and its x extent.
    type DrawnLine = (Vec<[u8; 3]>, (u32, u32));

    /// The drawn lines of a tip: for each text row of the surface (a row with a bar of one of the
    /// tooltip's colours) the colours found on it, left to right, and the row's x extent.
    fn drawn_lines(tip: &Tip) -> (Vec<DrawnLine>, Rect) {
        let mut fonts = FontSet::new();
        fonts.insert(TITLE_FONT, bar_face(6));
        fonts.insert(BODY_FONT, bar_face(6));
        let mut surface = Surface::new(800, 600).expect("surface");
        let rect = draw(&mut surface, &fonts, UiScale::IDENTITY, tip, (20, 20)).expect("drawn");
        let known = [
            TITLE_COLOUR,
            VALUE_COLOUR,
            GREY_COLOUR,
            GENERAL_COLOUR,
            BODY_COLOUR,
            WORSE_COLOUR,
        ];
        // Each glyph paints one texel at 200/255 coverage over the box's fill; a colour is
        // recognised by that blend (the fill as the surface keeps it).
        let blended = |c: [u8; 3]| -> [i32; 3] {
            let under = [32.0_f32, 26.0, 16.0];
            std::array::from_fn(|i| {
                (under[i] + (f32::from(c[i]) - under[i]) * 200.0 / 255.0) as i32
            })
        };
        let which = |p: [u8; 4]| {
            known.iter().copied().find(|c| {
                let e = blended(*c);
                (0..3).all(|i| (i32::from(p[i]) - e[i]).abs() <= 2)
            })
        };
        let mut lines = Vec::new();
        for y in 0..surface.height() {
            let mut colours: Vec<[u8; 3]> = Vec::new();
            let (mut lo, mut hi) = (u32::MAX, 0);
            for x in 0..surface.width() {
                let Some(p) = surface.pixel(x, y) else {
                    continue;
                };
                if let Some(rgb) = which(p).filter(|_| p[3] == 255) {
                    if colours.last() != Some(&rgb) {
                        colours.push(rgb);
                    }
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
            if !colours.is_empty() {
                lines.push((colours, (lo, hi)));
            }
        }
        (lines, rect)
    }

    /// The rune tooltip of the original (UI-01-135, owner's screenshot): the name line with its
    /// white level, the grey time label, gold labels over white values, the green general text -
    /// in that order, the long lines wrapping inside the box.
    #[test]
    fn a_facts_tooltip_draws_its_lines_in_the_originals_colours_and_order() {
        let fact = |l: &str, v: &str, grey: bool| Fact {
            label: l.to_string(),
            value: v.to_string(),
            grey,
        };
        let tip = Tip::new(
            "Priesterin Thalia Stufe:",
            "Diese Rune koennen Sie in die Runentafel einsetzen, um sie spaeter an Monumenten zu \
             verwenden.",
        )
        .with_facts(
            "3",
            vec![
                fact("Benoetigte Zeit des Zaubers:", "10.0", true),
                fact(
                    "Faehigkeiten:",
                    " Weisse Magie 2,  Leben 2,  Natur 2",
                    false,
                ),
                fact(
                    "Attribute:",
                    "Staerke +30, Ausdauer +30, Wendigkeit +32, Geschicklichkeit +32, \
                     Intelligenz +49, Weisheit +48, Charisma +30",
                    false,
                ),
                fact(
                    "Geschwindigkeit:",
                    "Laufen +100% Kampf +100% Zauber +100%",
                    false,
                ),
            ],
        );
        let (lines, rect) = drawn_lines(&tip);
        let (g, w, y, n) = (TITLE_COLOUR, VALUE_COLOUR, GREY_COLOUR, GENERAL_COLOUR);
        let colours: Vec<Vec<[u8; 3]>> = lines.iter().map(|l| l.0.clone()).collect();
        // Title with the white level, the grey time row, the abilities row, the attribute row
        // that wraps (gold label + white values, then white values), the speed row, and the
        // green general text on at least two wrapped lines.
        assert_eq!(colours[0], vec![g, w], "name and level");
        assert_eq!(colours[1], vec![y, w], "time: grey label, white value");
        assert_eq!(colours[2], vec![g, w], "abilities");
        assert_eq!(colours[3], vec![g, w], "attributes");
        let after_attrs = colours[4..]
            .iter()
            .position(|c| c.contains(&g))
            .expect("the speed row")
            + 4;
        assert!(
            after_attrs > 4,
            "the attribute values wrapped onto a white-only line"
        );
        assert!(colours[4..after_attrs].iter().all(|c| *c == vec![w]));
        assert_eq!(colours[after_attrs], vec![g, w], "speeds");
        let general = &colours[after_attrs + 1..];
        assert!(general.len() >= 2, "the general text wraps");
        assert!(
            general.iter().all(|c| *c == vec![n]),
            "green only: {general:?}"
        );
        // Nothing is drawn outside the box and no line is wider than the flow width.
        for (_, (lo, hi)) in &lines {
            assert!(i64::from(*lo) >= i64::from(rect.x) + i64::from(PAD));
            assert!(i64::from(*hi) <= i64::from(rect.x) + i64::from(rect.w) - i64::from(PAD));
            assert!(i64::from(hi - lo) <= i64::from(FACT_WIDTH));
        }
        // The title row is above the facts, the facts above the general text.
        assert!(lines.len() >= 3 + 2 + 1 + 2);
    }

    #[test]
    fn the_missing_requirements_are_part_of_the_tip() {
        let tip =
            Tip::new("Woodcutter's hut", "40 wood").with_alerts(vec!["Needs a sawmill".into()]);
        assert!(!tip.is_empty());
        assert_eq!(tip.alerts, vec!["Needs a sawmill".to_string()]);
        assert!(Tip::default().with_alerts(Vec::new()).is_empty());
    }
}
