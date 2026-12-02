// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's own bitmap font tables, and the text measurement that reads them (WP-13).
//!
//! The retail UI has no font file. A face is a **table painted into a texture**: sixteen
//! columns by fourteen rows of square cells, one cell per code in `0x20..=0xFF`, and each
//! cell's **advance is a solid one-pixel bar drawn on the cell's boundary row**. On load the
//! engine turns that image into a flat per-glyph record table (the routine the knowledge base
//! names `smth_font::calculate_offsets`, `..\knowledge\CURRENT\11_ENGINE_AND_ADDRESSES.md`
//! §5.5; `docs/FORMATS.md` §14 lists font metrics as a residual). This module recovers the
//! same numbers from the shipped pixels; `evidence/wave-y-13-fonts.md` holds the bytes, the
//! measurement and the falsifiers.
//!
//! # What the data carries (measured over every shipped sheet)
//!
//! * **advance** — the length of the bar on the band's boundary row, in texels. A cell with no
//!   bar carries no glyph, which is a fact about the table and not a decoding failure.
//! * **ink box** — where the glyph actually paints inside its cell, using the engine's own
//!   non-zero test. The bar row is metadata and is excluded from the box.
//! * **line height** — the ink extent of the whole table, i.e. the tallest a line of this face
//!   can be.
//! * **line step** — how far the next line's pen sits below this one: the face's lowest painted
//!   row, which over all 74 shipped tables is the row the advance bar is on. The engine's text
//!   layout adds exactly that row index to the line's `y` per line (`0x91EE35`).
//! * **baseline row** — the row inside a cell the bar is painted on, i.e. the pen origin's row,
//!   the vertical counterpart of [`Glyph::bar_start`].
//! * **no kerning** — the table has exactly one record per code and nothing else; there is no
//!   pair data anywhere on the face.
//!
//! # What it deliberately does not claim
//!
//! * The **per-line extra leading** is not in the data: the engine adds a caller-supplied value
//!   on top of the line step (`0x91EE49`, the text object's own field), and every shipped face
//!   is measured with that field at zero.
//! * Two placements of the bar occur in shipped files (see [`BarRow`]); the table decides for
//!   itself and records which one it used, so the same rule reads all 74 sheets.
//!
//! A code with no glyph — and any character outside `0x20..=0xFF` — measures as the face's
//! **fallback advance** and is counted in [`TextMetrics::fallbacks`]. Nothing here panics on
//! untrusted bytes: every count is bounded by the image the caller handed over.

use crate::error::{err, ErrorKind, R};
use sf_image::DecodedImage;

/// Cells across a font table.
pub const COLUMNS: usize = 16;
/// Cell rows the table uses, i.e. the codes `0x20..=0xFF`.
pub const ROWS: usize = 14;
/// Codes in a table: one per cell of the 16 by 14 grid.
pub const GLYPHS: usize = COLUMNS * ROWS;
/// The first code the table covers (`' '`).
pub const FIRST_CODE: u8 = 0x20;
/// The last code the table covers.
pub const LAST_CODE: u8 = 0xFF;

/// The smallest sheet read: sixteen cells of four texels.
const MIN_SHEET: u32 = 64;
/// The largest sheet read. The shipped faces are 256, 512 and 1024 square.
const MAX_SHEET: u32 = 4096;

/// Which row of a band carries the advance bar.
///
/// The base faces paint it on the band's **last** row. The twelve `1024` Polish and Russian
/// faces paint it one row higher — the same picture generated one texel apart. Both are shipped
/// data, so the table measures which placement its own pixels use instead of assuming one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarRow {
    /// The bar sits on the band's last row (`row * cell + cell - 1`).
    BandLast,
    /// The bar sits one row above that (`row * cell + cell - 2`).
    AboveBandLast,
}

impl BarRow {
    /// How many rows above the band's end the bar sits, as a scan bound.
    fn rows_above_end(self) -> usize {
        match self {
            BarRow::BandLast => 1,
            BarRow::AboveBandLast => 2,
        }
    }

    /// The row, relative to the band's first row, that the bar occupies.
    pub fn offset_in_band(self, cell: u16) -> u16 {
        let rows = u16::try_from(self.rows_above_end()).unwrap_or(1);
        cell.saturating_sub(rows)
    }

    /// A short name for reports.
    pub fn label(self) -> &'static str {
        match self {
            BarRow::BandLast => "band-last-row",
            BarRow::AboveBandLast => "above-band-last-row",
        }
    }
}

/// Where a glyph paints inside its cell, in texels, inclusive on both edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InkBox {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

impl InkBox {
    /// Painted width in texels.
    pub fn width(self) -> u16 {
        self.right.saturating_sub(self.left).saturating_add(1)
    }

    /// Painted height in texels.
    pub fn height(self) -> u16 {
        self.bottom.saturating_sub(self.top).saturating_add(1)
    }
}

/// One recovered glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// The code this cell stands for.
    pub code: u8,
    /// The cell's column, `0..16`.
    pub column: u8,
    /// The cell's row, `0..14`.
    pub row: u8,
    /// The pen advance in texels: the length of the cell's bar.
    pub advance: u16,
    /// Where the bar starts inside the cell — the pen origin the table was drawn on.
    pub bar_start: u16,
    /// Where the glyph paints, or `None` when the cell is a blank with an advance.
    pub ink: Option<InkBox>,
}

/// The result of measuring one string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextMetrics {
    /// Pen advance of the whole string, in texels, saturated rather than wrapped.
    pub width: u32,
    /// The face's ink extent (see [`FontTable::line_height`]).
    pub line_height: u16,
    /// The step to the next line (see [`FontTable::line_step`]).
    pub line_step: u16,
    /// How many codes were measured, including the ones that fell back.
    pub glyphs: u32,
    /// How many of them had no glyph and used the fallback advance.
    pub fallbacks: u32,
    /// Set when the accumulated width exceeded `u32::MAX` and was clamped.
    pub saturated: bool,
}

impl TextMetrics {
    /// The height of a block of `lines` lines at this face: one line's ink plus a step per gap.
    ///
    /// `lines == 0` is zero; the step is [`FontTable::line_step`] (the engine's own per-line
    /// addition), not the ink extent.
    pub fn block_height(&self, lines: u32) -> u32 {
        match lines {
            0 => 0,
            _ => u32::from(self.line_height)
                .saturating_add(u32::from(self.line_step).saturating_mul(lines - 1)),
        }
    }
}

/// A decoded font face.
#[derive(Clone, Debug)]
pub struct FontTable {
    sheet: u32,
    cell: u16,
    bar_row: BarRow,
    glyphs: Vec<Option<Glyph>>,
    fallback: u16,
    ink_top: u16,
    ink_bottom: u16,
    inked: bool,
    present: u16,
    line_step: u16,
    baseline: u16,
    /// The plain sheet's ink extent, read once at construction and never changed by
    /// [`Self::merge_outline`]: the screens pitch text by it (`line_height`).
    plain_extent: u16,
}

impl FontTable {
    /// Read a face from a decoded RGBA8 sheet in display order (row 0 is the top row).
    ///
    /// This is the only constructor that looks at pixels; [`Self::from_image`] and
    /// [`Self::from_tga`] are the two convenient ways to get here from a container.
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> R<Self> {
        if width != height {
            return Err(err(
                ErrorKind::Parse,
                format!("font table is {width}x{height}; the table is a square sheet"),
            ));
        }
        if !(MIN_SHEET..=MAX_SHEET).contains(&width) {
            return Err(err(
                ErrorKind::Limit,
                format!(
                    "font table is {width} texels wide; accepted range {MIN_SHEET}..={MAX_SHEET}"
                ),
            ));
        }
        let columns = u32::try_from(COLUMNS).unwrap_or(16);
        if !width.is_multiple_of(columns) {
            return Err(err(
                ErrorKind::Parse,
                format!("font table is {width} texels wide, not a multiple of {COLUMNS} cells"),
            ));
        }
        let needed = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| {
                err(
                    ErrorKind::Limit,
                    "font table has no representable byte size",
                )
            })?;
        if rgba.len() != needed {
            return Err(err(
                ErrorKind::Parse,
                format!(
                    "font table holds {} bytes but {needed} are required for {width}x{height} RGBA8",
                    rgba.len()
                ),
            ));
        }

        let cell = u16::try_from(width / columns).unwrap_or(0);
        if cell == 0 {
            return Err(err(ErrorKind::Limit, "font table cell size is zero"));
        }
        // The table's marker is a *mask*: the bar is the fully opaque run on a cell's boundary
        // row and the glyph is everything else. A sheet with no transparency at all cannot be
        // read this way, and guessing a luminance key instead would invent a rule the data does
        // not state. `font_arial_narrow_l8.tga` is exactly that sheet: 24-bit, no alpha, its
        // cell grid painted into the picture. It is refused by name rather than mis-read.
        if !Self::has_alpha_mask(rgba) {
            return Err(err(
                ErrorKind::Unsupported,
                "font table carries no alpha mask (every texel is opaque); the advance bar is a \
                 mask marker, so this sheet is not read as a table",
            ));
        }
        let bar_row = Self::pick_bar_row(rgba, width, cell);
        // The row the bar is painted on is the pen's row (`bar_start`'s vertical counterpart).
        let baseline = bar_row.offset_in_band(cell);

        let mut glyphs = Vec::with_capacity(GLYPHS);
        let mut ink_top = u16::MAX;
        let mut ink_bottom = 0u16;
        let mut inked = false;
        let mut present = 0u16;
        // The engine's `maxBottom` (`0x1F94`): the lowest painted row over the face, the bar row
        // included, because the builder scans the whole cell and the bar is inside it. The bar is
        // excluded from `Glyph::ink`, so the union here is the same box the engine measures.
        let mut max_bottom = 0u16;
        for index in 0..GLYPHS {
            let column = u8::try_from(index % COLUMNS).unwrap_or(0);
            let row = u8::try_from(index / COLUMNS).unwrap_or(0);
            let code = FIRST_CODE.saturating_add(u8::try_from(index).unwrap_or(0));
            let (advance, bar_start) = Self::bar(rgba, width, cell, column, row, bar_row);
            if advance == 0 {
                glyphs.push(None);
                continue;
            }
            let ink = Self::ink(rgba, width, cell, column, row, bar_row);
            if let Some(box_) = ink {
                ink_top = ink_top.min(box_.top);
                ink_bottom = ink_bottom.max(box_.bottom);
                inked = true;
            }
            max_bottom = max_bottom
                .max(baseline)
                .max(ink.map_or(0, |box_| box_.bottom));
            present = present.saturating_add(1);
            glyphs.push(Some(Glyph {
                code,
                column,
                row,
                advance,
                bar_start,
                ink,
            }));
        }

        if present == 0 {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "font table has no glyph: no cell carries an advance bar on the {} row",
                    bar_row.label()
                ),
            ));
        }

        let fallback = glyphs
            .get(usize::from(b'?' - FIRST_CODE))
            .and_then(|g| g.as_ref())
            .map(|g| g.advance)
            .unwrap_or_else(|| Self::median_advance(&glyphs));

        Ok(Self {
            sheet: width,
            cell,
            bar_row,
            glyphs,
            fallback,
            ink_top: if ink_top == u16::MAX { 0 } else { ink_top },
            ink_bottom,
            inked,
            present,
            line_step: max_bottom,
            baseline,
            plain_extent: if !inked || ink_bottom < ink_top {
                0
            } else {
                ink_bottom.saturating_sub(ink_top).saturating_add(1)
            },
        })
    }

    /// Read a face from an image `sf-image` decoded (display order, row 0 on top).
    pub fn from_image(image: &DecodedImage) -> R<Self> {
        Self::from_rgba(image.width, image.height, &image.pixels)
    }

    /// Decode a `.tga` sheet and read the face from it.
    ///
    /// The `.tga` container is `sf-image`'s job; this only unpacks the decoded pixels into a
    /// table. The shipped sheets use two descriptor bits (`0x08` bottom-up and `0x28` top-down),
    /// and `sf-image` normalises both to display order.
    pub fn from_tga(bytes: &[u8]) -> R<Self> {
        let image = sf_image::decode_tga(bytes)?;
        Self::from_image(&image)
    }

    /// Fold the face's **outline** sheet into this table: each glyph's drawn box becomes the
    /// union of the two sheets' ink boxes, and the pen advance stays this (plain) sheet's.
    ///
    /// The engine loads the `_outline` sheet beside the plain one for every even face
    /// (`0x00887810`) and its metric pass (`0x00B00840`) reads the two into one 224-cell table:
    /// per cell the smallest left and top and the largest right and bottom of the two ink boxes
    /// (`0x00B00AF1`). The advance is **not** folded in — that field is the plain sheet's cell as
    /// its own scan measured it, which is why an outline glyph that is one texel wider on each
    /// side widens the drawn glyph and leaves the text's width unchanged. The advance getter
    /// `0x00AFEB90` and the layout `0x00AFF060` both add the plain cell's bar run
    /// (`UI-01-236`, `UI-01-237`).
    ///
    /// A code the plain sheet does not carry stays absent (the engine's record keeps a zero
    /// advance for it, so it draws nothing); a cell of this table without ink keeps its box.
    pub fn merge_outline(&mut self, outline: &FontTable) {
        let mut ink_top = u16::MAX;
        let mut ink_bottom = 0u16;
        let mut inked = false;
        for (index, cell) in self.glyphs.iter_mut().enumerate() {
            let Some(glyph) = cell.as_mut() else { continue };
            let other = outline.glyphs.get(index).and_then(Option::as_ref);
            if let Some(other) = other {
                if let (true, Some(box_), Some(other_box)) =
                    (other.code == glyph.code, glyph.ink, other.ink)
                {
                    glyph.ink = Some(InkBox {
                        left: box_.left.min(other_box.left),
                        top: box_.top.min(other_box.top),
                        right: box_.right.max(other_box.right),
                        bottom: box_.bottom.max(other_box.bottom),
                    });
                }
            }
            if let Some(box_) = glyph.ink {
                ink_top = ink_top.min(box_.top);
                ink_bottom = ink_bottom.max(box_.bottom);
                inked = true;
            }
        }
        if inked {
            self.ink_top = ink_top;
            self.ink_bottom = ink_bottom;
            self.inked = true;
        }
    }

    /// Whether any texel is not fully opaque, i.e. whether the sheet carries a mask at all.
    fn has_alpha_mask(rgba: &[u8]) -> bool {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .any(|texel| texel.get(3).copied() != Some(255))
    }

    /// Which bar placement this sheet's own pixels use.
    ///
    /// Counts cells with a bar on the band's last row against the row above it and takes the
    /// larger; a tie keeps the last row, which is what every base face uses.
    fn pick_bar_row(rgba: &[u8], sheet: u32, cell: u16) -> BarRow {
        let mut last = 0usize;
        let mut above = 0usize;
        for index in 0..GLYPHS {
            let column = u8::try_from(index % COLUMNS).unwrap_or(0);
            let row = u8::try_from(index / COLUMNS).unwrap_or(0);
            if Self::bar(rgba, sheet, cell, column, row, BarRow::BandLast).0 > 0 {
                last += 1;
            }
            if Self::bar(rgba, sheet, cell, column, row, BarRow::AboveBandLast).0 > 0 {
                above += 1;
            }
        }
        if above > last {
            BarRow::AboveBandLast
        } else {
            BarRow::BandLast
        }
    }

    /// The cell's bar: `(advance, first bar texel)`, or `(0, 0)` when the cell has none.
    ///
    /// The bar is a run of fully opaque texels — the table's own marker, not glyph ink. The
    /// engine's scan takes the first and last such texel on that row, so the advance is their
    /// span. Over the 15,133 cells of the 74 shipped mask tables that span is a single
    /// contiguous run in 15,124; in nine cells the row holds two runs (code 207 on the six 8 px
    /// faces, code 142 on the three Polish 14 px faces) and the span covers the gap, exactly as
    /// a first/last-texel scan does. The cells are named in `evidence/wave-y-13-fonts.md`.
    fn bar(rgba: &[u8], sheet: u32, cell: u16, column: u8, row: u8, bar_row: BarRow) -> (u16, u16) {
        let span = u32::from(cell);
        let x0 = u32::from(column) * span;
        let y = u32::from(row) * span + u32::from(bar_row.offset_in_band(cell));
        let mut first: Option<u32> = None;
        let mut last: Option<u32> = None;
        for x in x0..x0.saturating_add(span) {
            if Self::alpha(rgba, sheet, x, y) == 255 {
                first.get_or_insert(x);
                last = Some(x);
            }
        }
        match (first, last) {
            (Some(a), Some(b)) => {
                let start = a.saturating_sub(x0);
                let len = b.saturating_sub(a).saturating_add(1);
                (
                    u16::try_from(len).unwrap_or(u16::MAX),
                    u16::try_from(start).unwrap_or(u16::MAX),
                )
            }
            _ => (0, 0),
        }
    }

    /// The cell's painted box, excluding the bar row (metadata, not ink).
    fn ink(
        rgba: &[u8],
        sheet: u32,
        cell: u16,
        column: u8,
        row: u8,
        bar_row: BarRow,
    ) -> Option<InkBox> {
        let span = u32::from(cell);
        let x0 = u32::from(column) * span;
        let y0 = u32::from(row) * span;
        let bar_y = y0 + u32::from(bar_row.offset_in_band(cell));
        let mut box_ = InkBox {
            left: u16::MAX,
            top: u16::MAX,
            right: 0,
            bottom: 0,
        };
        let mut painted = false;
        for y in y0..y0.saturating_add(span) {
            if y == bar_y {
                continue;
            }
            for x in x0..x0.saturating_add(span) {
                if Self::alpha(rgba, sheet, x, y) == 0 {
                    continue;
                }
                painted = true;
                let left = u16::try_from(x.saturating_sub(x0)).unwrap_or(u16::MAX);
                let top = u16::try_from(y.saturating_sub(y0)).unwrap_or(u16::MAX);
                box_.left = box_.left.min(left);
                box_.top = box_.top.min(top);
                box_.right = box_.right.max(left);
                box_.bottom = box_.bottom.max(top);
            }
        }
        painted.then_some(box_)
    }

    /// One texel's alpha, or `0` outside the sheet.
    fn alpha(rgba: &[u8], sheet: u32, x: u32, y: u32) -> u8 {
        let offset = (y as usize)
            .checked_mul(sheet as usize)
            .and_then(|row| row.checked_add(x as usize))
            .and_then(|index| index.checked_mul(4))
            .and_then(|index| index.checked_add(3));
        offset
            .and_then(|index| rgba.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// The middle advance of the glyphs a face does carry.
    fn median_advance(glyphs: &[Option<Glyph>]) -> u16 {
        let mut advances: Vec<u16> = glyphs.iter().flatten().map(|g| g.advance).collect();
        advances.sort_unstable();
        let middle = advances.len() / 2;
        advances.get(middle).copied().unwrap_or(0)
    }

    /// The sheet's side length in texels.
    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    /// The cell side in texels: the sheet divided into [`COLUMNS`].
    pub fn cell(&self) -> u16 {
        self.cell
    }

    /// Which row the advance bars were read from.
    pub fn bar_row(&self) -> BarRow {
        self.bar_row
    }

    /// How many of the 224 codes this face carries.
    pub fn present(&self) -> u16 {
        self.present
    }

    /// The advance used for a code the face does not carry: `'?'` when present, else the
    /// median advance of the glyphs it does carry. A stated rule, not a guess at the engine's.
    pub fn fallback(&self) -> u16 {
        self.fallback
    }

    /// The ink extent of the whole face: the tallest a line of this face can be.
    ///
    /// This is the ink top of the highest glyph to the ink bottom of the lowest, so it is an
    /// **upper bound** on one line and includes the antialias fringe (the engine's own ink test
    /// is non-zero). The step between two lines is [`Self::line_step`], which is a different
    /// number and the one a layout must use.
    ///
    /// It is the **plain** sheet's extent: `merge_outline` folds the `_outline` sibling's box into
    /// each glyph (and into `ink_top`/`ink_bottom`, which place the glyph), but the screens pitch
    /// their text blocks by this value, and the engine's own pitch is `+0x1F94` (the merged
    /// maximum, UI-01-236), which is not modelled - so growing this by the outline's two texels
    /// would move every even-face block without a rule behind the new step.
    pub fn line_height(&self) -> u16 {
        self.plain_extent
    }

    /// How far the next line's pen sits below this one, in texels.
    ///
    /// The engine's text layout adds the face's **lowest painted row** to the line's `y` once per
    /// line (`0x91EE35`: `mov ecx, [this+0x35C]` — the face — `call 0x00AFEB80`, which returns
    /// `face+0x1F94`, then `addss` into the running offset; `0x00AFE058` initialises that field
    /// and `0x00B00AF1` keeps the maximum over the cells). The bar row is inside every cell the
    /// builder scans, so the value is the row the bar is painted on — measured, not assumed:
    /// over the 74 shipped mask tables the lowest painted row **is** the bar row in 74 of 74, and
    /// [`Self::baseline_row`] is therefore numerically equal to this on every shipped face. A
    /// table whose ink reached below its bar would make the two differ, and
    /// `the_line_step_and_the_baseline_are_read_from_the_pixels` fails.
    ///
    /// It is the atlas' own unit: a face is drawn scaled, so a 32-row band's step of 31 texels
    /// is *not* 31 screen pixels. The per-line extra a control may add is not in the face.
    pub fn line_step(&self) -> u16 {
        self.line_step
    }

    /// The row inside a cell that the advance bar is painted on: the pen origin's row.
    ///
    /// This is the vertical counterpart of [`Glyph::bar_start`]: the bar marks where the pen
    /// sits, so its column is the pen's x and its row is the pen's y. It is `cell - 1` on the 62
    /// faces whose bar is on the band's last row and `cell - 2` on the 12 `1024` Polish and
    /// Russian faces — the same measured split as [`Self::bar_row`].
    ///
    /// The engine places a glyph's quad from the face's highest ink row
    /// ([`Self::ink_top`] = its `minTop`, `0x1F98`), so the baseline sits
    /// `baseline_row() - ink_top()` texels below the top of a line's ink.
    pub fn baseline_row(&self) -> u16 {
        self.baseline
    }

    /// The highest ink top over the face, in cell texels.
    pub fn ink_top(&self) -> u16 {
        self.ink_top
    }

    /// The lowest ink bottom over the face, in cell texels.
    pub fn ink_bottom(&self) -> u16 {
        self.ink_bottom
    }

    /// The glyph for a code, or `None` when the cell carries no bar.
    pub fn glyph(&self, code: u8) -> Option<&Glyph> {
        let index = usize::from(code.checked_sub(FIRST_CODE)?);
        self.glyphs.get(index).and_then(|g| g.as_ref())
    }

    /// Every glyph the face carries, in code order.
    pub fn glyphs(&self) -> impl Iterator<Item = &Glyph> {
        self.glyphs.iter().flatten()
    }

    /// The advance for a code, falling back when the face does not carry it.
    pub fn advance(&self, code: u8) -> u16 {
        self.glyph(code).map(|g| g.advance).unwrap_or(self.fallback)
    }

    /// Measure text in the engine's own single-byte codes.
    pub fn measure(&self, text: &[u8]) -> TextMetrics {
        let mut out = TextMetrics {
            line_height: self.line_height(),
            line_step: self.line_step(),
            ..TextMetrics::default()
        };
        for &code in text {
            self.add(&mut out, self.glyph(code).map(|g| g.advance));
        }
        out
    }

    /// Measure text given as UTF-8.
    ///
    /// The table is a single-byte one, so a scalar below `0x100` is looked up as that code and
    /// anything above it falls back — the same stated rule as an absent glyph. The game's own
    /// strings are single-byte, so [`Self::measure`] is the faithful entry point.
    pub fn measure_str(&self, text: &str) -> TextMetrics {
        let mut out = TextMetrics {
            line_height: self.line_height(),
            line_step: self.line_step(),
            ..TextMetrics::default()
        };
        for scalar in text.chars() {
            let hit = sf_data::language::font_code(scalar)
                .and_then(|code| self.glyph(code))
                .map(|g| g.advance);
            self.add(&mut out, hit);
        }
        out
    }

    /// Add one glyph, or one fallback, to a running measurement.
    fn add(&self, out: &mut TextMetrics, advance: Option<u16>) {
        let advance = match advance {
            Some(advance) => u32::from(advance),
            None => {
                out.fallbacks = out.fallbacks.saturating_add(1);
                u32::from(self.fallback)
            }
        };
        out.glyphs = out.glyphs.saturating_add(1);
        match out.width.checked_add(advance) {
            Some(width) => out.width = width,
            None => {
                out.width = u32::MAX;
                out.saturated = true;
            }
        }
    }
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

    /// Paint a sheet whose every cell carries a bar of `advance` texels and one lit texel of
    /// ink above it, so the reader has a known answer on both sides of the grid.
    fn painted_sheet(sheet: u32, advance: u16) -> Vec<u8> {
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let x0 = column * cell;
            let y0 = row * cell;
            // Ink: a single opaque texel near the top of the cell.
            let ink = (((y0 + 2) * sheet + x0 + 2) * 4) as usize;
            rgba[ink + 3] = 200;
            // The bar: the face's advance, painted on the band's last row.
            let y = y0 + cell - 1;
            for step in 0..u32::from(advance) {
                let offset = ((y * sheet + x0 + step) * 4) as usize;
                rgba[offset + 3] = 255;
            }
        }
        rgba
    }

    #[test]
    fn a_synthetic_table_reads_the_advance_it_was_painted_with() {
        let table = FontTable::from_rgba(512, 512, &painted_sheet(512, 7)).unwrap();
        assert_eq!(table.cell(), 32);
        assert_eq!(table.present(), GLYPHS as u16);
        assert_eq!(table.glyph(b'A').unwrap().advance, 7);
        assert_eq!(table.measure(b"AAA").width, 21);
        assert_eq!(table.measure(b"").width, 0);
    }

    #[test]
    fn the_grid_maps_code_minus_first_code_to_a_cell() {
        // Code 0x41 ('A') is cell 33, i.e. row 2, column 1 of the 16-wide grid.
        let table = FontTable::from_rgba(256, 256, &painted_sheet(256, 5)).unwrap();
        let a = table.glyph(b'A').unwrap();
        assert_eq!((a.row, a.column), (2, 1));
        let last = table.glyph(LAST_CODE).unwrap();
        assert_eq!((last.row, last.column), (13, 15));
    }

    #[test]
    fn a_planted_extra_pixel_of_advance_changes_the_measurement() {
        let honest = FontTable::from_rgba(256, 256, &painted_sheet(256, 6)).unwrap();
        let planted = FontTable::from_rgba(256, 256, &painted_sheet(256, 7)).unwrap();
        assert_eq!(honest.measure(b"SpellForce").width, 60);
        assert_eq!(planted.measure(b"SpellForce").width, 70);
        assert_ne!(
            honest.measure(b"SpellForce"),
            planted.measure(b"SpellForce")
        );
    }

    #[test]
    fn a_blank_cell_is_a_fallback_and_not_a_panic() {
        let mut rgba = painted_sheet(256, 6);
        // Wipe the bar of 'A' (cell 33) and of the space (cell 0).
        let cell = 256 / COLUMNS as u32;
        for index in [0usize, 33] {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let y = row * cell + cell - 1;
            for step in 0..cell {
                let offset = ((y * 256 + column * cell + step) * 4) as usize;
                rgba[offset + 3] = 0;
            }
        }
        let table = FontTable::from_rgba(256, 256, &rgba).unwrap();
        assert!(table.glyph(b'A').is_none());
        let measured = table.measure(b"A A");
        assert_eq!(measured.fallbacks, 3);
        assert_eq!(measured.glyphs, 3);
        // The fallback is '?' when the face carries it.
        assert_eq!(table.fallback(), table.glyph(b'?').unwrap().advance);
        assert_eq!(measured.width, u32::from(table.fallback()) * 3);
        // A scalar above the table's single-byte range is the same stated rule.
        let wide = table.measure_str("\u{263a}");
        assert_eq!(wide.fallbacks, 1);
        assert_eq!(wide.width, u32::from(table.fallback()));
    }

    #[test]
    fn a_sheet_without_a_single_bar_is_refused() {
        let rgba = vec![0u8; 256 * 256 * 4];
        let failure = FontTable::from_rgba(256, 256, &rgba).unwrap_err();
        assert_eq!(failure.kind(), ErrorKind::Schema);
    }

    /// A `sheet`-wide RGBA sheet whose every cell carries a bar of `advance` texels on the band's
    /// last row and a filled ink box `(left, top, right, bottom)` in cell texels (inclusive).
    fn ink_sheet(sheet: u32, advance: u16, ink: (u16, u16, u16, u16)) -> Vec<u8> {
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        let (left, top, right, bottom) = ink;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let x0 = column * cell;
            let y0 = row * cell;
            for y in u32::from(top)..=u32::from(bottom) {
                for x in u32::from(left)..=u32::from(right) {
                    let at = (((y0 + y) * sheet + x0 + x) * 4) as usize;
                    rgba[at + 3] = 200;
                }
            }
            let y = y0 + cell - 1;
            for step in 0..u32::from(advance) {
                let offset = ((y * sheet + x0 + step) * 4) as usize;
                rgba[offset + 3] = 255;
            }
        }
        rgba
    }

    /// One shipped face, or `None` when the corpus (and this sheet) is absent.
    fn corpus_table(name: &str) -> Option<FontTable> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let bytes = std::fs::read(std::path::Path::new(&root).join("texture").join(name)).ok()?;
        FontTable::from_tga(&bytes).ok()
    }

    #[test]
    fn the_outline_sheet_widens_the_drawn_glyph_and_keeps_the_plain_advance() {
        // Two sheets that disagree on both numbers: the outline's bar is longer (9 against 6)
        // and its ink box is one texel further out on each side.
        let plain = FontTable::from_rgba(256, 256, &ink_sheet(256, 6, (4, 3, 9, 10))).unwrap();
        let outline = FontTable::from_rgba(256, 256, &ink_sheet(256, 9, (3, 2, 10, 11))).unwrap();
        assert_eq!(plain.glyph(b'A').unwrap().advance, 6);
        assert_eq!(outline.glyph(b'A').unwrap().advance, 9);
        let mut merged = plain.clone();
        merged.merge_outline(&outline);
        // The advance is the plain sheet's: not the outline's 9, and not the larger of the two.
        assert_eq!(merged.advance(b'A'), 6);
        assert_eq!(merged.measure(b"AAA").width, plain.measure(b"AAA").width);
        // The drawn box is the union of the two, one texel further out on each side.
        let box_ = merged.glyph(b'A').unwrap().ink.unwrap();
        assert_eq!(
            (box_.left, box_.top, box_.right, box_.bottom),
            (3, 2, 10, 11)
        );
        // The pitch stays the plain sheet's extent (8): the screens lay text blocks out by it and
        // the engine's own step (`+0x1F94`, the merged maximum) is not modelled (UI-01-236).
        assert_eq!(merged.line_height(), 8);
        // The face's ink edges do move with the union: they place the glyph (UI-01-238).
        assert_eq!((merged.ink_top(), merged.ink_bottom()), (2, 11));
        // Everything else is the plain sheet's.
        assert_eq!(
            merged.glyph(b'A').unwrap().bar_start,
            plain.glyph(b'A').unwrap().bar_start
        );
        assert_eq!(merged.present(), plain.present());
        assert_eq!(merged.cell(), plain.cell());
    }

    #[test]
    fn a_narrower_outline_neither_narrows_the_box_nor_the_advance() {
        let plain = FontTable::from_rgba(256, 256, &ink_sheet(256, 9, (3, 2, 10, 11))).unwrap();
        let outline = FontTable::from_rgba(256, 256, &ink_sheet(256, 6, (4, 3, 9, 10))).unwrap();
        let mut merged = plain.clone();
        merged.merge_outline(&outline);
        assert_eq!(merged.advance(b'A'), 9);
        let box_ = merged.glyph(b'A').unwrap().ink.unwrap();
        assert_eq!(
            (box_.left, box_.top, box_.right, box_.bottom),
            (3, 2, 10, 11)
        );
    }

    #[test]
    fn a_shipped_pair_takes_the_union_box_and_the_plain_advance() {
        let Some(plain) = corpus_table("font_fonttable_1024_24px_l10.tga") else {
            return;
        };
        let Some(outline) = corpus_table("font_fonttable_1024_24px_outline_l10.tga") else {
            return;
        };
        // The outline is the plain glyph's box one texel further out on each side.
        let a = plain.glyph(b'A').and_then(|g| g.ink).expect("plain 'A'");
        let b = outline
            .glyph(b'A')
            .and_then(|g| g.ink)
            .expect("outline 'A'");
        assert_eq!(
            (b.left, b.top, b.right, b.bottom),
            (
                a.left.saturating_sub(1),
                a.top.saturating_sub(1),
                a.right + 1,
                a.bottom + 1
            )
        );
        let mut merged = plain.clone();
        merged.merge_outline(&outline);
        let m = merged.glyph(b'A').and_then(|g| g.ink).expect("merged 'A'");
        assert_eq!(
            (m.left, m.top, m.right, m.bottom),
            (b.left, b.top, b.right, b.bottom)
        );
        // No code's advance moves: the outline's own bar is never the pen.
        for code in FIRST_CODE..=LAST_CODE {
            assert_eq!(merged.advance(code), plain.advance(code), "code {code}");
        }
        assert_eq!(
            merged.measure(b"Screen resolution").width,
            plain.measure(b"Screen resolution").width
        );
    }

    #[test]
    fn the_14px_outline_bars_are_wider_and_do_not_widen_text() {
        let Some(plain) = corpus_table("font_fonttable_0512_14px_l9.tga") else {
            return;
        };
        let Some(outline) = corpus_table("font_fonttable_0512_14px_outline_l9.tga") else {
            return;
        };
        // The one shipped pair whose bars disagree: '3' is 8 texels on the plain sheet and 11 on
        // the outline, and most of the cells differ either way.
        assert_eq!(plain.advance(b'3'), 8);
        assert_eq!(outline.advance(b'3'), 11);
        let differing = (FIRST_CODE..=LAST_CODE)
            .filter(|code| plain.advance(*code) != outline.advance(*code))
            .count();
        assert!(differing > 100, "{differing}");
        let mut merged = plain.clone();
        merged.merge_outline(&outline);
        // The pen is the plain sheet's sum (130), not the outline's (141).
        assert_eq!(merged.measure(b"Screen resolution").width, 130);
        assert!(
            merged.measure(b"Screen resolution").width
                < outline.measure(b"Screen resolution").width
        );
        assert_eq!(merged.advance(b'3'), 8);
    }

    #[test]
    fn a_face_whose_cells_carry_only_bars_has_no_line_height() {
        // The degenerate table: advances with nothing painted. It is readable (the bars are the
        // table) but it states no line height rather than inventing one. Its line step is the
        // bar row, which is painted.
        let sheet = 256u32;
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let y = row * cell + cell - 1;
            for step in 0..3u32 {
                let offset = ((y * sheet + column * cell + step) * 4) as usize;
                rgba[offset + 3] = 255;
            }
        }
        let table = FontTable::from_rgba(sheet, sheet, &rgba).unwrap();
        assert_eq!(table.present(), GLYPHS as u16);
        assert!(table.glyphs().all(|glyph| glyph.ink.is_none()));
        assert_eq!(table.line_height(), 0);
        assert_eq!(table.baseline_row(), 15);
        assert_eq!(table.line_step(), 15);
    }

    #[test]
    fn the_line_step_is_the_lowest_painted_row_and_the_baseline_is_the_bar_row() {
        // 32-texel cells, bars on the band's last row, one lit texel two rows below the band top.
        let table = FontTable::from_rgba(512, 512, &painted_sheet(512, 7)).unwrap();
        assert_eq!(table.cell(), 32);
        assert_eq!(table.baseline_row(), 31);
        assert_eq!(table.line_step(), 31);
        // The step is not the ink extent: the ink here is one texel tall.
        assert_eq!(table.line_height(), 1);
        let metrics = table.measure(b"SpellForce");
        assert_eq!(metrics.line_step, 31);
        assert_eq!(metrics.line_height, 1);
        // A two-line block is one ink extent plus one step, not two extents.
        assert_eq!(metrics.block_height(1), 1);
        assert_eq!(metrics.block_height(2), 32);
        assert_eq!(metrics.block_height(0), 0);
    }

    #[test]
    fn a_planted_bar_row_one_row_higher_moves_the_line_step_by_one() {
        // The negative control on the rule itself: the same sheet with every bar one row up
        // must step one texel less, and its advance must not move (the bars keep their length).
        let honest = FontTable::from_rgba(256, 256, &painted_sheet(256, 6)).unwrap();
        let sheet = 256u32;
        let cell = sheet / COLUMNS as u32;
        let mut moved = painted_sheet(256, 6);
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let x0 = column * cell;
            let y = row * cell + cell - 1;
            for step in 0..cell {
                let offset = ((y * sheet + x0 + step) * 4) as usize;
                moved[offset + 3] = 0;
            }
            let y = row * cell + cell - 2;
            for step in 0..6u32 {
                let offset = ((y * sheet + x0 + step) * 4) as usize;
                moved[offset + 3] = 255;
            }
        }
        let planted = FontTable::from_rgba(sheet, sheet, &moved).unwrap();
        assert_eq!(honest.baseline_row(), 15);
        assert_eq!(planted.baseline_row(), 14);
        assert_eq!(honest.line_step(), 15);
        assert_eq!(planted.line_step(), 14);
        assert_ne!(honest.line_step(), planted.line_step());
        // The advance is unaffected by where the bar sits.
        assert_eq!(
            honest.measure(b"SpellForce").width,
            planted.measure(b"SpellForce").width
        );
        assert_ne!(
            honest.measure(b"SpellForce"),
            planted.measure(b"SpellForce")
        );
    }

    #[test]
    fn malformed_sheets_are_refused_with_a_kind_and_never_panic() {
        let cases: [(u32, u32, usize, ErrorKind); 6] = [
            (0, 0, 0, ErrorKind::Limit),
            (1, 1, 4, ErrorKind::Limit),
            (512, 256, 512 * 256 * 4, ErrorKind::Parse),
            (200, 200, 200 * 200 * 4, ErrorKind::Parse),
            (256, 256, 10, ErrorKind::Parse),
            (8192, 8192, 0, ErrorKind::Limit),
        ];
        for (width, height, bytes, kind) in cases {
            let rgba = vec![0u8; bytes];
            let failure = FontTable::from_rgba(width, height, &rgba)
                .err()
                .unwrap_or_else(|| panic!("{width}x{height}/{bytes} was accepted"));
            assert_eq!(failure.kind(), kind, "{width}x{height}/{bytes}");
        }
    }

    #[test]
    fn the_bar_row_is_taken_from_the_pixels() {
        // Shift every bar one row up: the table must read the row the pixels use.
        let sheet = 256u32;
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let y = row * cell + cell - 2;
            for step in 0..4u32 {
                let offset = ((y * sheet + column * cell + step) * 4) as usize;
                rgba[offset + 3] = 255;
            }
        }
        let table = FontTable::from_rgba(sheet, sheet, &rgba).unwrap();
        assert_eq!(table.bar_row(), BarRow::AboveBandLast);
        assert_eq!(table.present(), GLYPHS as u16);
        assert_eq!(table.measure(b"AAAA").width, 16);
        assert_eq!(table.bar_row().offset_in_band(32), 30);
    }
}
