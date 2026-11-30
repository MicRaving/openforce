// SPDX-License-Identifier: GPL-3.0-or-later
//! A list panel, built from the data a savegame carries (WP-13's second slice).
//!
//! # What a panel is, and what it is not
//!
//! A panel is a **bounded list** with a title and a footer: it holds rows, draws as many as its
//! own rectangle has room for at the face's measured line step, and says which page of how many
//! it is showing. It is the shape the retail game's quest book, inventory and rune board share
//! ([`docs/PLAN.md`](https://example.invalid) T13.2), built data-driven per D11: nothing here
//! knows what a row *means*, only that a row has a name, an id and a detail.
//!
//! The rows come from the caller, because the caller is the layer that may read the save
//! (`sf-save` is below this crate but the renderer's job is to draw what it is given, the same
//! division [`crate::hud::MarkerLabel`] uses for the minimap's TextIDs).
//!
//! # The numbers the layout uses
//!
//! Every position comes from the **face**: the line step is the face's lowest painted row, the
//! baseline sits `baseline_row - ink_top` below a line's ink top, and a row that is wider than
//! the panel's inner width is cut by the face's own **measured advance**, never by a character
//! count ([`crate::hud::HudMetrics`], `evidence/wave-ao-13-hud.md`). A layout that used the ink
//! extent, or a glyph's advance, as its step would be a guess: [`panel_layout_with_step`] is the
//! door a test plants those guesses through, and the positions must move.
//!
//! # Unlabelled fields
//!
//! Some of what a save carries has **no established meaning**: the GD state-machine table's
//! entry words are the case this slice renders (`evidence/wave-ao-05-states.md` §9.1). The rule
//! is the project's (`AGENTS.md` section 1, "Original first"): show the value as the source's own id, and **say so** -
//! [`PanelRow::unlabelled_fields`] counts them, the footer names the count, and
//! [`Panel::unlabelled_reason`] is repeated in the sidecar. No label is ever invented for them,
//! and [`PanelRow::line`] is the only place a row's text is built.

use crate::error::{err, ErrorKind, R};
use crate::font::FontTable;
use crate::hud::{HudLine, HudMetrics, Rect, Surface};
use serde::{Deserialize, Serialize};

/// The inset between a panel's border and its text, in pixels.
pub const PANEL_PAD: i32 = 4;

/// The most rows one panel will lay out. A bound on a caller's list, not a format rule: the
/// widest state-machine table in the retail population holds 205 entries.
pub const MAX_PANEL_ROWS: usize = 1 << 16;

/// The character a cut row ends with. The shipped faces carry `~`; the ellipsis does not exist
/// as a single-byte code in the table.
pub const PANEL_CUT_MARK: char = '~';

/// One row of a panel: the name the source carries, the source's id for it, and the detail its
/// own values make.
///
/// The name is **never invented**: it is the string the save holds (or the caller's own text
/// when the source has none), and the id is the identifier the source uses for the row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelRow {
    /// The name the source carries for the row.
    pub name: String,
    /// The source's identifier for the row, shown as the id.
    pub id: String,
    /// The rest of the row, built from measured values only.
    pub detail: String,
    /// How many fields of this row the source leaves **unlabelled**: they are drawn as raw
    /// values and counted, never given a name the evidence does not support.
    pub unlabelled_fields: usize,
}

impl PanelRow {
    /// A row whose every field is labelled.
    pub fn new(name: impl Into<String>, id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: id.into(),
            detail: detail.into(),
            unlabelled_fields: 0,
        }
    }

    /// Record how many of this row's fields are unlabelled, and therefore shown raw.
    pub fn with_unlabelled_fields(mut self, fields: usize) -> Self {
        self.unlabelled_fields = fields;
        self
    }

    /// The line the panel draws for this row: `name`, then `id <id>`, then the detail.
    ///
    /// This is the **only** place a row's text is built, so a reader can see that nothing was
    /// added to what the source carries.
    pub fn line(&self) -> String {
        let mut text =
            String::with_capacity(self.name.len() + self.id.len() + self.detail.len() + 8);
        text.push_str(&self.name);
        text.push_str("  id ");
        text.push_str(&self.id);
        if !self.detail.is_empty() {
            text.push_str("  ");
            text.push_str(&self.detail);
        }
        text
    }
}

/// A panel: a title, the rows the caller built from its source, and the reason any of the rows'
/// fields are shown raw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub title: String,
    pub rows: Vec<PanelRow>,
    /// Why the unlabelled fields are shown raw. Repeated in the frame's sidecar, so a reader of
    /// the capture cannot mistake a raw id for a name.
    pub unlabelled_reason: String,
}

impl Panel {
    /// A panel of `rows`, with no unlabelled-field note.
    pub fn new(title: impl Into<String>, rows: Vec<PanelRow>) -> Self {
        Self {
            title: title.into(),
            rows,
            unlabelled_reason: String::new(),
        }
    }

    /// State why some of the rows' fields are shown raw, and how many there are.
    pub fn with_unlabelled_reason(mut self, reason: impl Into<String>) -> Self {
        self.unlabelled_reason = reason.into();
        self
    }

    /// How many fields over the whole panel the source leaves unlabelled.
    pub fn unlabelled_fields(&self) -> usize {
        self.rows
            .iter()
            .map(|row| row.unlabelled_fields)
            .fold(0usize, |total, fields| total.saturating_add(fields))
    }
}

/// A laid-out panel: the face's numbers, the page it shows, and the lines to draw.
///
/// The layout is the sidecar's own record as well as the drawer's input, so the frame and the
/// numbers that produced it cannot drift apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelLayout {
    /// The face's measured numbers, copied out so a reader can re-derive every position.
    pub metrics: HudMetrics,
    /// The step between two rows: the face's measured line step.
    pub step: u16,
    /// The rectangle the panel occupies, border included.
    pub rect: Rect,
    /// The title line, at the panel's top.
    pub title: HudLine,
    /// The rows of **this page**, in order.
    pub rows: Vec<HudLine>,
    /// The footer: the page, the row count and any unlabelled-field note.
    pub footer: HudLine,
    /// How many rows the panel holds over every page.
    pub row_count: usize,
    /// How many rows one page has room for.
    pub rows_per_page: usize,
    /// The page drawn, 0-based, and how many there are.
    pub page: usize,
    pub page_count: usize,
    /// The rows drawn: `first_row .. last_row` (end exclusive).
    pub first_row: usize,
    pub last_row: usize,
    /// How many of this page's rows were cut to the panel's inner width.
    pub clipped_rows: usize,
    /// The width rows are cut to.
    pub inner_width: u32,
    /// How many fields **on this page** the source leaves unlabelled: exactly what the frame
    /// shows raw.
    pub unlabelled_fields: usize,
    /// Why they are shown raw.
    pub unlabelled_reason: String,
}

impl PanelLayout {
    /// The last page's index: where a caller gets the list's tail.
    pub fn last_page(&self) -> usize {
        self.page_count.saturating_sub(1)
    }

    /// Whether this page holds the panel's last row.
    pub fn holds_last_row(&self) -> bool {
        self.last_row >= self.row_count
    }

    /// How many rows this page drew.
    pub fn rows_drawn(&self) -> usize {
        self.rows.len()
    }
}

/// Lay out `panel`'s `page` in `rect` at the face's **measured** metrics.
pub fn panel_layout(table: &FontTable, panel: &Panel, rect: Rect, page: usize) -> R<PanelLayout> {
    panel_layout_with_step(table, panel, rect, page, table.line_step())
}

/// Lay out a panel with an explicit step.
///
/// [`panel_layout`] passes the face's measured line step. A caller that supplies another step
/// here gets a panel whose rows move and whose page size changes - which is what makes the
/// measured step a choice rather than a coincidence, and what the planted-step test exercises.
pub fn panel_layout_with_step(
    table: &FontTable,
    panel: &Panel,
    rect: Rect,
    page: usize,
    step: u16,
) -> R<PanelLayout> {
    if panel.rows.len() > MAX_PANEL_ROWS {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "the panel holds {} rows; the bound is {MAX_PANEL_ROWS}",
                panel.rows.len()
            ),
        ));
    }
    if step == 0 {
        return Err(err(
            ErrorKind::Schema,
            "a panel needs a line step; the face reports 0",
        ));
    }
    if rect.w == 0 || rect.h == 0 {
        return Err(err(
            ErrorKind::Schema,
            "a panel needs a rectangle with both sides non-zero",
        ));
    }
    let metrics = HudMetrics::from_table(table);
    let stride = i32::from(step);
    let pad = PANEL_PAD;
    let inner_width = match i32::try_from(rect.w) {
        Ok(width) => width.saturating_sub(pad.saturating_mul(2)),
        Err(_) => i32::MAX,
    };
    if inner_width <= 0 {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "the panel is {} px wide; two {PANEL_PAD} px insets leave no room for text",
                rect.w
            ),
        ));
    }
    // The title, at least one row, and the footer must fit inside the rectangle.
    let needed = pad
        .saturating_mul(2)
        .saturating_add(stride.saturating_mul(3));
    if i32::try_from(rect.h).map(|h| h < needed).unwrap_or(true) {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "the panel is {} px high: two {PANEL_PAD} px insets, a title, one row and the \
                 footer need {needed} px at a {step} px step",
                rect.h
            ),
        ));
    }
    let usable = i32::try_from(rect.h)
        .unwrap_or(i32::MAX)
        .saturating_sub(pad.saturating_mul(2))
        .saturating_sub(stride.saturating_mul(2));
    let rows_per_page = usize::try_from(usable / stride).unwrap_or(0).max(1);
    let row_count = panel.rows.len();
    let page_count = row_count.div_ceil(rows_per_page).max(1);
    if page >= page_count {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "page {page} is outside the panel: {row_count} rows at {rows_per_page} per page \
                 are {page_count} page(s), so the pages are 0..={}",
                page_count.saturating_sub(1)
            ),
        ));
    }
    let first_row = page.saturating_mul(rows_per_page).min(row_count);
    let last_row = first_row.saturating_add(rows_per_page).min(row_count);
    let offset = i32::from(metrics.baseline_offset());
    let line_at = |text: String, index: usize| -> HudLine {
        let top = rect
            .y
            .saturating_add(pad)
            .saturating_add(stride.saturating_mul(i32::try_from(index).unwrap_or(i32::MAX)));
        HudLine {
            advance: table.measure_str(&text).width,
            top,
            baseline: top.saturating_add(offset),
            text,
        }
    };
    let title = line_at(
        cut_to_width(
            table,
            &panel.title,
            u32::try_from(inner_width).unwrap_or(u32::MAX),
        )
        .0,
        0,
    );
    let inner = u32::try_from(inner_width).unwrap_or(u32::MAX);
    let mut rows = Vec::with_capacity(last_row.saturating_sub(first_row));
    let mut clipped_rows = 0usize;
    let mut unlabelled_fields = 0usize;
    for (slot, index) in (first_row..last_row).enumerate() {
        let Some(row) = panel.rows.get(index) else {
            continue;
        };
        unlabelled_fields = unlabelled_fields.saturating_add(row.unlabelled_fields);
        let (text, clipped) = cut_to_width(table, &row.line(), inner);
        if clipped {
            clipped_rows = clipped_rows.saturating_add(1);
        }
        rows.push(line_at(text, slot.saturating_add(1)));
    }
    let footer_row = i32::try_from(rect.h)
        .unwrap_or(i32::MAX)
        .saturating_sub(pad)
        .saturating_sub(stride);
    let footer_top = rect.y.saturating_add(footer_row);
    let footer_text = footer_text(
        page,
        page_count,
        row_count,
        &rows,
        first_row,
        last_row,
        unlabelled_fields,
    );
    let footer = HudLine {
        advance: table.measure_str(&footer_text).width,
        top: footer_top,
        baseline: footer_top.saturating_add(offset),
        text: cut_to_width(table, &footer_text, inner).0,
    };
    Ok(PanelLayout {
        metrics,
        step,
        rect,
        title,
        rows,
        footer,
        row_count,
        rows_per_page,
        page,
        page_count,
        first_row,
        last_row,
        clipped_rows,
        inner_width: inner,
        unlabelled_fields,
        unlabelled_reason: panel.unlabelled_reason.clone(),
    })
}

/// The footer: where this page sits in the list, and - when any of the rows on it shows one -
/// how many fields are raw.
fn footer_text(
    page: usize,
    page_count: usize,
    row_count: usize,
    rows: &[HudLine],
    first_row: usize,
    last_row: usize,
    unlabelled: usize,
) -> String {
    let mut text = if row_count == 0 || rows.is_empty() {
        format!("page {}/{page_count}  no rows", page.saturating_add(1))
    } else {
        format!(
            "page {}/{page_count}  rows {}-{} of {row_count}",
            page.saturating_add(1),
            first_row.saturating_add(1),
            last_row,
        )
    };
    if unlabelled > 0 {
        text.push_str(&format!(
            "  {unlabelled} unlabelled field{} shown raw",
            if unlabelled == 1 { "" } else { "s" }
        ));
    }
    text
}

/// Cut `text` to `width` pen texels, measured by the face, marking a cut with [`PANEL_CUT_MARK`].
///
/// Returns the text and whether it was cut. The comparison is on the face's **measured
/// advance**, so a wide face fits fewer characters than a narrow one for the same pixel width.
pub fn cut_to_width(table: &FontTable, text: &str, width: u32) -> (String, bool) {
    if table.measure_str(text).width <= width {
        return (text.to_string(), false);
    }
    let mut budget = String::new();
    for scalar in text.chars() {
        let mut candidate = budget.clone();
        candidate.push(scalar);
        candidate.push(PANEL_CUT_MARK);
        if table.measure_str(&candidate).width > width {
            break;
        }
        budget.push(scalar);
    }
    budget.push(PANEL_CUT_MARK);
    (budget, true)
}

/// Draw a laid-out panel: its background, its border, the title, this page's rows and the
/// footer. Returns the number of glyph texels painted.
pub fn draw_panel(
    surface: &mut Surface,
    atlas: &crate::hud::FontAtlas,
    layout: &PanelLayout,
) -> u64 {
    let background = [10, 14, 20, 235];
    let border = [120, 140, 170, 255];
    surface.fill_rect(layout.rect, background);
    surface.fill_rect(
        Rect::new(layout.rect.x, layout.rect.y, layout.rect.w, 1),
        border,
    );
    surface.fill_rect(
        Rect::new(
            layout.rect.x,
            layout
                .rect
                .y
                .saturating_add(i32::try_from(layout.rect.h).unwrap_or(i32::MAX))
                .saturating_sub(1),
            layout.rect.w,
            1,
        ),
        border,
    );
    surface.fill_rect(
        Rect::new(layout.rect.x, layout.rect.y, 1, layout.rect.h),
        border,
    );
    surface.fill_rect(
        Rect::new(
            layout
                .rect
                .x
                .saturating_add(i32::try_from(layout.rect.w).unwrap_or(i32::MAX))
                .saturating_sub(1),
            layout.rect.y,
            1,
            layout.rect.h,
        ),
        border,
    );
    let pen_x = layout.rect.x.saturating_add(PANEL_PAD);
    let mut painted = atlas.draw_text(surface, pen_x, layout.title.top, &layout.title.text);
    for line in &layout.rows {
        painted = painted.saturating_add(atlas.draw_text(surface, pen_x, line.top, &line.text));
    }
    painted.saturating_add(atlas.draw_text(surface, pen_x, layout.footer.top, &layout.footer.text))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::font::{COLUMNS, GLYPHS};
    use crate::hud::FontAtlas;

    /// A sheet whose every cell advances by `advance` and paints a 3 x 2 block at cell columns
    /// 2..4 and rows 2..3, with the advance bar on the band's last row (the HUD tests' face).
    fn painted_sheet(sheet: u32, advance: u16) -> Vec<u8> {
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let x0 = column * cell;
            let y0 = row * cell;
            for dy in 2..4u32 {
                for dx in 2..5u32 {
                    let at = (((y0 + dy) * sheet + x0 + dx) * 4) as usize;
                    rgba[at + 3] = 255;
                }
            }
            let y = y0 + cell - 1;
            for step in 0..u32::from(advance) {
                let at = ((y * sheet + x0 + step) * 4) as usize;
                rgba[at + 3] = 255;
            }
        }
        rgba
    }

    fn atlas(sheet: u32, advance: u16) -> FontAtlas {
        FontAtlas::from_rgba("synthetic", sheet, sheet, &painted_sheet(sheet, advance)).unwrap()
    }

    fn rows(count: usize) -> Vec<PanelRow> {
        (0..count)
            .map(|index| PanelRow::new(format!("machine_{index}"), index.to_string(), "1 st  0 tr"))
            .collect()
    }

    #[test]
    fn the_rows_sit_at_the_measured_step_and_the_baseline_is_the_bar_row() {
        let atlas = atlas(256, 6);
        let table = atlas.table();
        assert_eq!(table.line_step(), 15);
        assert_eq!(table.line_height(), 2);
        let panel = Panel::new("machines", rows(3));
        let rect = Rect::new(10, 20, 200, 15 * 5 + 8);
        let layout = panel_layout(table, &panel, rect, 0).unwrap();
        assert_eq!(layout.step, table.line_step());
        assert_eq!(layout.metrics.baseline_offset(), 13);
        // Title at the inset, rows one measured step apart under it.
        assert_eq!(layout.title.top, rect.y + PANEL_PAD);
        for (slot, line) in layout.rows.iter().enumerate() {
            let want = rect.y + PANEL_PAD + 15 * (slot as i32 + 1);
            assert_eq!(line.top, want);
            assert_eq!(line.baseline, want + 13);
        }
        // The footer is one step above the panel's bottom inset.
        assert_eq!(layout.footer.top, rect.y + rect.h as i32 - PANEL_PAD - 15);
        assert_eq!(layout.row_count, 3);
        assert_eq!(layout.page_count, 1);
        assert!(layout.holds_last_row());
        assert_eq!(layout.unlabelled_fields, 0);
        assert!(layout.footer.text.contains("page 1/1"));
    }

    #[test]
    fn a_planted_step_of_the_advance_or_the_ink_extent_moves_every_row() {
        let atlas = atlas(256, 6);
        let table = atlas.table();
        let panel = Panel::new("machines", rows(4));
        let rect = Rect::new(0, 0, 200, 400);
        let measured = panel_layout(table, &panel, rect, 0).unwrap();
        let by_advance =
            panel_layout_with_step(table, &panel, rect, 0, table.advance(b'A')).unwrap();
        let by_extent =
            panel_layout_with_step(table, &panel, rect, 0, table.line_height()).unwrap();
        assert_ne!(measured, by_advance);
        assert_ne!(measured, by_extent);
        assert_eq!(
            measured.rows.get(1).unwrap().top,
            PANEL_PAD + 2 * i32::from(table.line_step())
        );
        assert_eq!(
            by_advance.rows.get(1).unwrap().top,
            PANEL_PAD + 2 * i32::from(table.advance(b'A'))
        );
        assert_eq!(
            by_extent.rows.get(1).unwrap().top,
            PANEL_PAD + 2 * i32::from(table.line_height())
        );
        // The page size is the step's, too: a smaller step fits more rows.
        assert!(by_extent.rows_per_page > measured.rows_per_page);
    }

    #[test]
    fn a_list_longer_than_the_page_paginates_and_the_last_page_is_reachable() {
        let atlas = atlas(256, 6);
        let table = atlas.table();
        let panel = Panel::new("machines", rows(11));
        // Room for exactly two rows: title, two rows, footer, and the insets.
        let rect = Rect::new(0, 0, 200, (2 * 15 + 2 * PANEL_PAD + 30) as u32);
        let first = panel_layout(table, &panel, rect, 0).unwrap();
        assert_eq!(first.rows_per_page, 2);
        assert_eq!(first.page_count, 6);
        assert_eq!((first.first_row, first.last_row), (0, 2));
        assert!(!first.holds_last_row());
        // The last page holds the last row, and its text is the row's own line.
        let last = panel_layout(table, &panel, rect, first.last_page()).unwrap();
        assert_eq!(last.page, 5);
        assert_eq!((last.first_row, last.last_row), (10, 11));
        assert!(last.holds_last_row());
        assert!(last
            .rows
            .last()
            .unwrap()
            .text
            .starts_with(panel.rows.last().unwrap().name.as_str()));
        // Every page is a distinct slice, and together they cover every row exactly once.
        let mut seen = Vec::new();
        for page in 0..first.page_count {
            let layout = panel_layout(table, &panel, rect, page).unwrap();
            assert_eq!(layout.rows_drawn(), layout.last_row - layout.first_row);
            seen.extend(layout.rows.iter().map(|line| line.text.clone()));
        }
        assert_eq!(seen.len(), panel.rows.len());
        assert_eq!(
            seen,
            panel.rows.iter().map(PanelRow::line).collect::<Vec<_>>()
        );
        // A page past the last is refused by name, and the message names the range.
        let failure = panel_layout(table, &panel, rect, first.page_count).expect_err("refused");
        let text = failure.to_string();
        assert!(text.contains("page 6"), "{text}");
        assert!(text.contains("0..=5"), "{text}");
    }

    #[test]
    fn a_panel_row_is_exactly_what_the_source_carries() {
        // The renderer cannot add a name: the drawn line is the row's own text, character for
        // character, and the detail is the caller's.
        let row = PanelRow::new("_NPC_0", "12", "3 st  4 tr  w 63 0 0").with_unlabelled_fields(3);
        assert_eq!(row.line(), "_NPC_0  id 12  3 st  4 tr  w 63 0 0");
        let atlas = atlas(256, 6);
        let panel = Panel::new("t", vec![row]);
        let layout = panel_layout(atlas.table(), &panel, Rect::new(0, 0, 600, 100), 0).unwrap();
        assert_eq!(
            layout.rows.first().unwrap().text,
            "_NPC_0  id 12  3 st  4 tr  w 63 0 0"
        );
        // The unlabelled count is carried, and the footer says so in words.
        assert_eq!(layout.unlabelled_fields, 3);
        assert!(
            layout.footer.text.contains("3 unlabelled fields"),
            "{}",
            layout.footer.text
        );
    }

    #[test]
    fn a_row_wider_than_the_panel_is_cut_by_the_measured_advance() {
        let narrow = atlas(256, 6);
        let wide = atlas(256, 12);
        assert_eq!(narrow.table().advance(b'A'), 6);
        assert_eq!(wide.table().advance(b'A'), 12);
        let text = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let (cut_narrow, was_cut) = cut_to_width(narrow.table(), text, 60);
        assert!(was_cut);
        let (cut_wide, also_cut) = cut_to_width(wide.table(), text, 60);
        assert!(also_cut);
        // The wide face fits fewer characters in the same pixels: the ruler is the advance.
        assert!(cut_narrow.chars().count() > cut_wide.chars().count());
        assert!(cut_narrow.ends_with(PANEL_CUT_MARK));
        assert!(narrow.table().measure_str(&cut_narrow).width <= 60);
        assert!(wide.table().measure_str(&cut_wide).width <= 60);
        // The control: a character-count ruler would cut both at the same length.
        assert_ne!(cut_narrow.chars().count(), cut_wide.chars().count());
        // Text that fits is not touched.
        let (same, cut) = cut_to_width(narrow.table(), "machine_0", 400);
        assert!(!cut);
        assert_eq!(same, "machine_0");
        // The panel reports how many of its rows it had to cut.
        let panel = Panel::new("t", vec![PanelRow::new(text, "1", "")]);
        let layout = panel_layout(narrow.table(), &panel, Rect::new(0, 0, 64, 100), 0).unwrap();
        assert_eq!(layout.clipped_rows, 1);
        assert!(layout.inner_width < 64);
    }

    #[test]
    fn an_impossible_panel_is_refused_by_name() {
        let atlas = atlas(256, 6);
        let table = atlas.table();
        let panel = Panel::new("t", rows(1));
        // Too short for a title, a row and the footer.
        assert!(panel_layout(table, &panel, Rect::new(0, 0, 200, 20), 0).is_err());
        // Too narrow for the insets.
        assert!(panel_layout(table, &panel, Rect::new(0, 0, 8, 200), 0).is_err());
        // No area at all.
        assert!(panel_layout(table, &panel, Rect::new(0, 0, 0, 200), 0).is_err());
        // No step.
        assert!(panel_layout_with_step(table, &panel, Rect::new(0, 0, 200, 200), 0, 0).is_err());
        // A one-row panel still has one page, and page 0 is it.
        let layout = panel_layout(table, &panel, Rect::new(0, 0, 200, 100), 0).unwrap();
        assert_eq!(layout.page_count, 1);
        assert_eq!(layout.last_page(), 0);
        // An empty panel draws its title and footer and says the page is empty.
        let empty = Panel::new("nothing", Vec::new());
        let layout = panel_layout(table, &empty, Rect::new(0, 0, 200, 100), 0).unwrap();
        assert_eq!(layout.row_count, 0);
        assert_eq!(layout.rows_drawn(), 0);
        assert!(
            layout.footer.text.contains("no rows"),
            "{}",
            layout.footer.text
        );
    }

    #[test]
    fn the_drawn_panel_carries_ink_and_a_blank_one_does_not() {
        let atlas = atlas(256, 6);
        let panel = Panel::new("machines", rows(2));
        let rect = Rect::new(4, 4, 120, 90);
        let layout = panel_layout(atlas.table(), &panel, rect, 0).unwrap();
        let mut surface = Surface::new(140, 110).unwrap();
        surface.fill([16, 20, 24, 255]);
        let painted = draw_panel(&mut surface, &atlas, &layout);
        assert!(painted > 0, "the panel draws its text");
        // The panel's own background is on the surface inside the border (its alpha blends with
        // the frame, so the RGB is what the panel asked for).
        let pixel = surface.pixel(5, 5).unwrap();
        assert_eq!([pixel[0], pixel[1], pixel[2]], [10, 14, 20]);
        // Outside the rectangle the surface is untouched.
        assert_eq!(surface.pixel(0, 0).unwrap(), [16, 20, 24, 255]);
        // The control: the same surface without the panel draw differs.
        let mut blank = Surface::new(140, 110).unwrap();
        blank.fill([16, 20, 24, 255]);
        assert_ne!(surface, blank);
    }
}
