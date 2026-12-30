// SPDX-License-Identifier: GPL-3.0-or-later
//! The game UI, first slice (WP-13): the HUD's **text layout** and the **minimap**.
//!
//! # What this module draws, and with which numbers
//!
//! The retail UI has no font file. A face is a table painted into a sheet: the **advance** is a
//! one-pixel bar on the cell's boundary row, the **line step** is the face's lowest painted row
//! (which is the bar row on 74 of 74 shipped faces) and the **baseline** is the bar's row inside
//! the cell ([`crate::font`], `evidence/wave-an-11-lastcamera.md`). A layout that used the ink
//! extent, or a glyph's advance, as a line height would be a guess: [`hud_layout`] uses the
//! measured [`FontTable::line_step`] and places the baseline at
//! `line_top + baseline_row - ink_top`, which is the engine's own placement (a glyph's quad is
//! placed from the face's highest ink row, `0x1F98`; the pen's row is the bar row, `cell-1` or
//! `cell-2`).
//!
//! The minimap is the map's own **`0x35`** raster plus its **markers**: `group*` with
//! `group := u32 n, n x {u16 x, u16 y, u16 label_id}` ([`sf_map::LightmapPrefix`],
//! `evidence/wave-an-04-mapleft.md`). The raster is 128 x 128 whatever the map's side, so a cell
//! is addressed at the map's scale-down ([`sf_map::Lightmap::texel_for_cell`]) and a marker is
//! drawn at the centre of its own destination cell ([`Minimap::marker_pixel`]).
//!
//! `label_id` is a **TextID** into the game's text chunk (2016), not a runtime id. The renderer
//! does not read the database (`sf-data` is layer 2 and the renderer only needs the number), so
//! the caller passes the resolved names in as [`MarkerLabel`]s. When it passes none, the legend
//! and the report carry the **id** and say so - the slice never invents a name.
//!
//! # What the run is, and what it is not
//!
//! [`run_ui`] composes `frames` frames at a stated cadence and writes the last one through the
//! capture path, reporting what it presented, how long it took and how far it drifted - the same
//! shape [`crate::video::run_video_bounded`] uses. A drift beyond
//! [`ui_drift_tolerance_seconds`] is a **named refusal** ([`refuse_drift`]), not a warning.
//!
//! It draws **only** the HUD text block, the minimap overview and its marker legend. Menus,
//! panels, localisation of UI strings, input and hit-testing are **not** part of this slice, and
//! [`NOT_IN_SLICE`] says so in every report and sidecar.

use crate::error::{err, path_err, ErrorKind, R};
use crate::font::FontTable;
use crate::gpu::Frame;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The capture-metadata schema id for a UI frame.
pub const UI_CAPTURE_SCHEMA: &str = "openforce.ui.frame.v1";

/// The largest surface this module will allocate, in pixels. A bound on a caller's numbers, not
/// a claim about the engine's screens.
pub const MAX_SURFACE_PIXELS: u32 = 4096 * 4096;

/// The largest number of HUD lines one layout accepts. A bound, not a format rule.
pub const MAX_HUD_LINES: usize = 64;

/// What this slice does **not** do. Repeated in the report and the sidecar so a reader of the
/// evidence cannot mistake the slice for the whole UI.
pub const NOT_IN_SLICE: &[&str] = &[
    "the menus (main menu, load/save, options), the rune board, the spellbook, the character \
     sheet and the selection panel are not drawn; this slice draws the HUD block, the minimap \
     and one list panel",
    "UI localisation is not read: the only localised string is the marker label, resolved by the \
     caller from text chunk 2016 at language 1",
    "no interaction: no input, no cursor, no widget hit-testing, no scrolling by the user (the \
     page is chosen by the caller)",
    "the HUD's content is the caller's lines at a fixed origin; no bars, portraits or hotkeys",
    "the field a panel shows as a raw id is not labelled: its meaning is unestablished and the \
     panel says so rather than naming it",
    "what a 0x35 group denotes stays unknown; only its cells and its TextIDs are drawn",
];

// ---------------------------------------------------------------------------------------------
// Metrics and layout
// ---------------------------------------------------------------------------------------------

/// The numbers a HUD layout is built from, copied out of the face so the report can state them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudMetrics {
    /// The sheet's side in texels.
    pub sheet: u32,
    /// The cell's side in texels.
    pub cell: u16,
    /// How far the next line's pen sits below this one: the face's lowest painted row.
    pub line_step: u16,
    /// The bar's row inside a cell: `cell - 1`, or `cell - 2` on the 12 high-bar faces.
    pub baseline_row: u16,
    /// The face's highest painted row; the baseline sits `baseline_row - ink_top` below a line's
    /// ink top.
    pub ink_top: u16,
    /// The face's ink extent (an upper bound on one line, **not** the line step).
    pub line_height: u16,
    /// The advance of a space, so a reader can see the step is not the advance.
    pub space_advance: u16,
    /// Which row the advance bars were read from (`band-last-row`, `above-band-last-row`).
    pub bar_row: String,
}

impl HudMetrics {
    /// Read the numbers out of a measured face.
    pub fn from_table(table: &FontTable) -> Self {
        Self {
            sheet: table.sheet(),
            cell: table.cell(),
            line_step: table.line_step(),
            baseline_row: table.baseline_row(),
            ink_top: table.ink_top(),
            line_height: table.line_height(),
            space_advance: table.advance(b' '),
            bar_row: table.bar_row().label().to_string(),
        }
    }

    /// The distance from a line's ink top to its baseline, in texels.
    pub fn baseline_offset(&self) -> u16 {
        self.baseline_row.saturating_sub(self.ink_top)
    }
}

/// One laid-out line: where its ink top sits, where its baseline sits, and its pen advance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudLine {
    pub text: String,
    /// The surface row of the line's ink top.
    pub top: i32,
    /// The surface row of the line's baseline: `top + baseline_row - ink_top`.
    pub baseline: i32,
    /// The measured pen advance of the line, in texels.
    pub advance: u32,
}

impl HudLine {
    /// How far this line sits below a line at `top`, in rows.
    pub fn step_from(&self, top: i32) -> i32 {
        self.top.saturating_sub(top)
    }
}

/// A laid-out text block: the face's numbers, the step used, and one entry per line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudLayout {
    pub metrics: HudMetrics,
    /// The step actually used between lines. Equal to `metrics.line_step` unless a caller
    /// supplied the engine's own per-line extra.
    pub step: u16,
    pub lines: Vec<HudLine>,
}

impl HudLayout {
    /// The block's height in rows: one line's ink extent plus a step per gap.
    pub fn block_height(&self) -> u32 {
        match self.lines.len() {
            0 => 0,
            n => u32::from(self.metrics.line_height)
                .saturating_add(u32::from(self.step).saturating_mul(n as u32 - 1)),
        }
    }
}

/// Lay out `lines` at the measured metrics: one step per line, baseline from the bar row.
///
/// `origin` is the ink top of the first line. Line `i`'s ink top is
/// `origin.1 + i * line_step` and its baseline is `top + baseline_row - ink_top`.
pub fn hud_layout(table: &FontTable, lines: &[String], origin: (i32, i32)) -> HudLayout {
    hud_layout_with_step(table, lines, origin, table.line_step())
}

/// Lay out `lines` with an explicit step.
///
/// The engine's text loop adds a **caller-supplied** per-line value on top of the face's own
/// step (`0x91EE49`), and every shipped face is measured with that value at zero. A caller that
/// supplies one passes the whole step here; the tests plant the wrong step (a glyph's advance,
/// or the ink extent) through this door and the layout must move, which is what makes
/// [`hud_layout`]'s silence about them a measurement rather than an omission.
pub fn hud_layout_with_step(
    table: &FontTable,
    lines: &[String],
    origin: (i32, i32),
    step: u16,
) -> HudLayout {
    let metrics = HudMetrics::from_table(table);
    let offset = i32::from(metrics.baseline_offset());
    let stride = i32::from(step);
    let out: Vec<HudLine> = lines
        .iter()
        .take(MAX_HUD_LINES)
        .enumerate()
        .map(|(index, text)| {
            let top = origin
                .1
                .saturating_add(stride.saturating_mul(i32::try_from(index).unwrap_or(i32::MAX)));
            HudLine {
                text: text.clone(),
                top,
                baseline: top.saturating_add(offset),
                advance: table.measure_str(text).width,
            }
        })
        .collect();
    HudLayout {
        metrics,
        step,
        lines: out,
    }
}

// ---------------------------------------------------------------------------------------------
// The surface
// ---------------------------------------------------------------------------------------------

/// A rectangle on the surface: a position and a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// Whether a surface position is inside the rectangle.
    pub fn contains(&self, x: u32, y: u32) -> bool {
        let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
            return false;
        };
        x >= self.x
            && y >= self.y
            && x < self
                .x
                .saturating_add(i32::try_from(self.w).unwrap_or(i32::MAX))
            && y < self
                .y
                .saturating_add(i32::try_from(self.h).unwrap_or(i32::MAX))
    }

    /// Whether the rectangle has any area.
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// The smallest rectangle covering both (a union of overlapping or disjoint rectangles).
    pub fn union(&self, other: Rect) -> Rect {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (i64::from(self.x) + i64::from(self.w as i32))
            .max(i64::from(other.x) + i64::from(other.w as i32));
        let y1 = (i64::from(self.y) + i64::from(self.h as i32))
            .max(i64::from(other.y) + i64::from(other.h as i32));
        Rect::new(
            x0,
            y0,
            u32::try_from((x1 - i64::from(x0)).max(0)).unwrap_or(0),
            u32::try_from((y1 - i64::from(y0)).max(0)).unwrap_or(0),
        )
    }

    /// The pixels both rectangles cover (`w`/`h` 0 when they do not overlap).
    pub fn intersection(&self, other: Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (i64::from(self.x) + i64::from(self.w as i32))
            .min(i64::from(other.x) + i64::from(other.w as i32));
        let y1 = (i64::from(self.y) + i64::from(self.h as i32))
            .min(i64::from(other.y) + i64::from(other.h as i32));
        Rect::new(
            x0,
            y0,
            u32::try_from((x1 - i64::from(x0)).max(0)).unwrap_or(0),
            u32::try_from((y1 - i64::from(y0)).max(0)).unwrap_or(0),
        )
    }
}

/// An RGBA8 raster, top row first: the frame a capture is written from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    /// Draws outside this rectangle are dropped (a partial redraw repaints only what changed).
    clip: Option<Rect>,
    /// The bounds of every draw attempted inside the surface, before the clip (see
    /// [`Surface::track`]).
    touched: Option<TouchBounds>,
    tracking: bool,
}

/// Half-open pixel bounds `(x0, y0, x1, y1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TouchBounds(u32, u32, u32, u32);

impl Surface {
    /// A black, fully opaque surface.
    pub fn new(width: u32, height: u32) -> R<Self> {
        if width == 0 || height == 0 {
            return Err(err(
                ErrorKind::Schema,
                "a UI surface needs a non-zero width and height",
            ));
        }
        let pixels = width
            .checked_mul(height)
            .filter(|n| *n <= MAX_SURFACE_PIXELS)
            .ok_or_else(|| {
                err(
                    ErrorKind::Limit,
                    format!(
                        "a {width}x{height} surface exceeds the {MAX_SURFACE_PIXELS}-pixel bound"
                    ),
                )
            })?;
        let bytes = usize::try_from(pixels)
            .ok()
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| {
                err(
                    ErrorKind::Limit,
                    "the surface has no representable byte size",
                )
            })?;
        Ok(Self {
            width,
            height,
            rgba8: vec![0u8; bytes],
            clip: None,
            touched: None,
            tracking: false,
        })
    }

    /// A surface over the pixels of `frame` (no copy). The frame must be a whole `width x height`
    /// RGBA8 picture; otherwise it comes back as the error.
    pub fn from_frame(frame: Frame) -> Result<Self, Frame> {
        let bytes = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|n| n.checked_mul(4));
        if frame.width == 0 || frame.height == 0 || bytes != Some(frame.rgba8.len()) {
            return Err(frame);
        }
        Ok(Self {
            width: frame.width,
            height: frame.height,
            rgba8: frame.rgba8,
            clip: None,
            touched: None,
            tracking: false,
        })
    }

    /// Whether a draw covering the whole rectangle would reach every pixel of it: `false` while
    /// a clip cuts the rectangle (a partial repaint leaves the rest unpainted, so a picture of
    /// the rectangle cannot be kept from such a paint).
    pub fn clip_free(&self, x: i32, y: i32, w: u32, h: u32) -> bool {
        match self.clip.filter(|_| !self.tracking) {
            None => true,
            Some(c) => {
                x >= c.x
                    && y >= c.y
                    && x + i32::try_from(w).unwrap_or(i32::MAX)
                        <= c.x + i32::try_from(c.w).unwrap_or(i32::MAX)
                    && y + i32::try_from(h).unwrap_or(i32::MAX)
                        <= c.y + i32::try_from(c.h).unwrap_or(i32::MAX)
            }
        }
    }

    /// Only pixels inside `clip` change from now on (`None`: the whole surface). A partial redraw
    /// replays the whole painting under a clip, so what it leaves is what a full redraw would.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    /// The pixel rows and columns a draw may touch: `(x0, y0, x1, y1)`, half-open, the surface
    /// cut by the clip (the whole surface while the bounds of a draw are being tracked, which is
    /// measured before the clip). Drawing loops use it to skip what the clip would drop anyway.
    pub fn draw_bounds(&self) -> (i32, i32, i32, i32) {
        let (w, h) = (
            i32::try_from(self.width).unwrap_or(i32::MAX),
            i32::try_from(self.height).unwrap_or(i32::MAX),
        );
        match self.clip.filter(|_| !self.tracking) {
            None => (0, 0, w, h),
            Some(c) => (
                c.x.max(0),
                c.y.max(0),
                c.x.saturating_add(i32::try_from(c.w).unwrap_or(i32::MAX))
                    .min(w),
                c.y.saturating_add(i32::try_from(c.h).unwrap_or(i32::MAX))
                    .min(h),
            ),
        }
    }

    /// A copy of this surface's `w` x `h` rectangle at `(x, y)`, alpha and all: a window's
    /// painted picture, kept so the next repaint lays it back instead of drawing it again.
    /// The rectangle is copied as stored, so laying it back is a plain copy over a repaint of
    /// the same background.
    pub fn rect_surface(&self, x: i32, y: i32, w: u32, h: u32) -> Option<Surface> {
        if w == 0 || h == 0 {
            return None;
        }
        let mut pic = Surface::new(w, h).ok()?;
        let stride = self.width as usize * 4;
        let pic_stride = w as usize * 4;
        for row in 0..h as usize {
            let sy = y as usize + row;
            if y < 0 || sy >= self.height as usize {
                continue;
            }
            let (start, end) = (
                sy * stride + x.max(0) as usize * 4,
                sy * stride + (x.max(0) as usize + w as usize) * 4,
            );
            let (Some(src), Some(dst)) = (
                self.rgba8.get(start..end),
                pic.rgba8.get_mut(row * pic_stride..(row + 1) * pic_stride),
            ) else {
                continue;
            };
            dst.copy_from_slice(src);
        }
        Some(pic)
    }

    /// Lay `pic` (a rectangle cut by [`Surface::rect_surface`]) back over this surface with its
    /// top-left at `(x, y)`: a plain copy, the picture already is the composite the paint left.
    /// Inside the clip only (round 62): every draw honours the clip, and a clipped HUD replay
    /// that lays a kept window picture back must not overwrite the frame outside the repainted
    /// zone — an unclipped copy replaced the inventory window's whole rectangle with the cached
    /// picture (the 3-D hero of the equipment page vanished on the next partial repaint) and
    /// wiped the merchant's content outside the zone (the window showed the bare frame).
    pub fn lay_over(&mut self, x: i32, y: i32, pic: &Surface) {
        let (cx0, cy0, cx1, cy1) = self.draw_bounds();
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        let stride = self.width as usize * 4;
        let pic_stride = pic.width as usize * 4;
        for row in 0..pic.height as usize {
            let dy = i64::from(y) + row as i64;
            if dy < i64::from(cy0) || dy >= i64::from(cy1) {
                continue;
            }
            // The row's columns inside the clip, as offsets into `pic`.
            let dx0 = (i64::from(x)).max(i64::from(cx0));
            let dx1 = (i64::from(x) + pic.width as i64).min(i64::from(cx1));
            if dx0 >= dx1 {
                continue;
            }
            let from = row * pic_stride + (dx0 - i64::from(x)) as usize * 4;
            let len = (dx1 - dx0) as usize * 4;
            let (Some(dst), Some(src)) = (
                self.rgba8.get_mut(
                    dy as usize * stride + dx0 as usize * 4
                        ..dy as usize * stride + dx0 as usize * 4 + len,
                ),
                pic.rgba8.get(from..from + len),
            ) else {
                continue;
            };
            dst.copy_from_slice(src);
        }
    }

    /// Copy the pixels of `src` (a surface of the same size) over this one inside the clip,
    /// replacing what is there. A surface of another size is left alone.
    pub fn copy_from(&mut self, src: &Surface) {
        if (src.width, src.height) != (self.width, self.height) {
            return;
        }
        let (x0, y0, x1, y1) = self.draw_bounds();
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize * 4;
        for y in y0 as usize..y1 as usize {
            let (start, end) = (y * stride + x0 as usize * 4, y * stride + x1 as usize * 4);
            if let (Some(to), Some(from)) =
                (self.rgba8.get_mut(start..end), src.rgba8.get(start..end))
            {
                to.copy_from_slice(from);
            }
        }
    }

    /// Make the pixels of `rect` (cut by the clip) transparent again.
    pub fn clear_rect(&mut self, rect: Rect) {
        let (cx0, cy0, cx1, cy1) = self.draw_bounds();
        let x0 = rect.x.max(cx0);
        let y0 = rect.y.max(cy0);
        let x1 = rect
            .x
            .saturating_add(i32::try_from(rect.w).unwrap_or(i32::MAX))
            .min(cx1);
        let y1 = rect
            .y
            .saturating_add(i32::try_from(rect.h).unwrap_or(i32::MAX))
            .min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize * 4;
        for y in y0..y1 {
            let start = y as usize * stride + x0 as usize * 4;
            let end = y as usize * stride + x1 as usize * 4;
            if let Some(row) = self.rgba8.get_mut(start..end) {
                row.fill(0);
            }
        }
    }

    /// Start (or stop) recording the bounds of what is drawn, before the clip: the extent of a
    /// window or a tooltip, measured while it is painted. Starting clears the record.
    pub fn track(&mut self, on: bool) {
        self.tracking = on;
        self.touched = None;
    }

    /// The bounds of everything drawn since [`Surface::track`] was switched on.
    pub fn touched(&self) -> Option<Rect> {
        self.touched.map(|TouchBounds(x0, y0, x1, y1)| {
            Rect::new(
                i32::try_from(x0).unwrap_or(i32::MAX),
                i32::try_from(y0).unwrap_or(i32::MAX),
                x1 - x0,
                y1 - y0,
            )
        })
    }

    fn note_touch(&mut self, x: u32, y: u32) {
        self.touched = Some(match self.touched {
            None => TouchBounds(x, y, x + 1, y + 1),
            Some(TouchBounds(x0, y0, x1, y1)) => {
                TouchBounds(x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1))
            }
        });
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, row by row, four bytes each (RGBA).
    pub fn rgba8(&self) -> &[u8] {
        &self.rgba8
    }

    /// The pixel at `(x, y)`, or `None` outside the surface.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?
            .checked_mul(4)?;
        let px = self.rgba8.get(at..at.checked_add(4)?)?;
        Some([*px.first()?, *px.get(1)?, *px.get(2)?, *px.get(3)?])
    }

    /// Scale every pixel's colour by `1 + percent / 100` (inside the clip), never past its alpha
    /// (the pixels are premultiplied): a button picture's pressed brightness (0x0091D5F0).
    pub fn brighten(&mut self, percent: u32) {
        let (x0, y0, x1, y1) = self.draw_bounds();
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize * 4;
        for y in y0 as usize..y1 as usize {
            let (a, b) = (y * stride + x0 as usize * 4, y * stride + x1 as usize * 4);
            let Some(row) = self.rgba8.get_mut(a..b) else {
                continue;
            };
            for px in row.as_chunks_mut::<4>().0 {
                let alpha = px[3];
                for c in &mut px[..3] {
                    let lit = u32::from(*c).saturating_mul(100 + percent) / 100;
                    *c = u8::try_from(lit).unwrap_or(u8::MAX).min(alpha);
                }
            }
        }
    }

    /// Fill the whole surface with a colour.
    pub fn fill(&mut self, colour: [u8; 4]) {
        if self.clip.is_some() || self.tracking {
            let (w, h) = (self.width, self.height);
            self.fill_rect(Rect::new(0, 0, w, h), colour);
            return;
        }
        for px in self.rgba8.as_chunks_mut::<4>().0.iter_mut() {
            *px = colour;
        }
    }

    /// Fill a rectangle, clipped to the surface.
    pub fn fill_rect(&mut self, rect: Rect, colour: [u8; 4]) {
        let (cx0, cy0, cx1, cy1) = self.draw_bounds();
        let x0 = rect.x.max(cx0);
        let y0 = rect.y.max(cy0);
        let x1 = rect
            .x
            .saturating_add(i32::try_from(rect.w).unwrap_or(i32::MAX))
            .min(cx1);
        let y1 = rect
            .y
            .saturating_add(i32::try_from(rect.h).unwrap_or(i32::MAX))
            .min(cy1);
        if !self.tracking && colour[3] != 0 {
            // Row by row, the bounds already cut by the surface and the clip (`draw_bounds`):
            // no per-pixel checks (a tooltip box at 4K is 0.4 M texels, filled twice).
            let (w, h) = (i64::from(self.width), i64::from(self.height));
            let (x0, x1) = (i64::from(x0).clamp(0, w), i64::from(x1).clamp(0, w));
            let (y0, y1) = (i64::from(y0).clamp(0, h), i64::from(y1).clamp(0, h));
            for y in y0..y1 {
                let (Ok(a), Ok(b)) = (
                    usize::try_from((y * w + x0) * 4),
                    usize::try_from((y * w + x1) * 4),
                ) else {
                    continue;
                };
                if let Some(row) = self.rgba8.get_mut(a..b) {
                    for px in row.as_chunks_mut::<4>().0 {
                        blend_straight(px.as_mut_slice(), colour);
                    }
                }
            }
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) {
                    self.blend(x, y, colour);
                }
            }
        }
    }

    /// Alpha-blend one source colour over one pixel; out-of-bounds writes are dropped and
    /// reported as `false`.
    pub fn blend(&mut self, x: u32, y: u32, colour: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        if self.tracking {
            self.note_touch(x, y);
        }
        if let Some(clip) = &self.clip {
            if !clip.contains(x, y) {
                return false;
            }
        }
        let Some(at) = (y as usize)
            .checked_mul(self.width as usize)
            .and_then(|row| row.checked_add(x as usize))
            .and_then(|index| index.checked_mul(4))
        else {
            return false;
        };
        let Some(end) = at.checked_add(4) else {
            return false;
        };
        let Some(px) = self.rgba8.get_mut(at..end) else {
            return false;
        };
        blend_straight(px, colour)
    }

    /// Blend one already-premultiplied source pixel over this (premultiplied) surface:
    /// `dst = src + dst * (1 - a)`. Used where a picture drawn on its own surface is laid over
    /// another layer (a clipped skin), so its coverage is not multiplied in twice.
    pub fn blend_premultiplied(&mut self, x: u32, y: u32, colour: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        if self.tracking {
            self.note_touch(x, y);
        }
        if let Some(clip) = &self.clip {
            if !clip.contains(x, y) {
                return false;
            }
        }
        let Some(at) = (y as usize)
            .checked_mul(self.width as usize)
            .and_then(|row| row.checked_add(x as usize))
            .and_then(|index| index.checked_mul(4))
        else {
            return false;
        };
        let Some(px) = self.rgba8.get_mut(at..at + 4) else {
            return false;
        };
        let alpha = u32::from(colour[3]);
        if alpha == 255 {
            px.copy_from_slice(&colour);
            return true;
        }
        if alpha == 0 {
            return false;
        }
        let inverse = 255 - alpha;
        for (channel, src) in colour.iter().enumerate() {
            let src = u32::from(*src);
            let dst = u32::from(px.get(channel).copied().unwrap_or(0));
            let mixed = src + (dst * inverse + 127) / 255;
            if let Some(slot) = px.get_mut(channel) {
                *slot = u8::try_from(mixed.min(255)).unwrap_or(255);
            }
        }
        true
    }

    /// Blend sampled texels `(x, y, texel)` in the row-major order the samplers produce them:
    /// a run of consecutive columns on one row is written through one destination slice (the
    /// per-pixel bounds, clip and index checks of [`Surface::blend`] hoisted out of the loop),
    /// the rest one texel at a time. The same pixels and the same blended-texel count as
    /// calling [`Surface::blend`] per texel.
    pub fn blend_texels(&mut self, texels: &[(u32, u32, [u8; 4])]) -> usize {
        let mut written = 0usize;
        let mut i = 0;
        while i < texels.len() {
            let Some((x0, y, _)) = texels.get(i) else {
                break;
            };
            let (x0, y) = (*x0, *y);
            // The run: consecutive columns (x0 + k) on the same row.
            let mut run = 1usize;
            while i + run < texels.len() {
                let Some((x, ny, _)) = texels.get(i + run) else {
                    break;
                };
                if *ny != y || u64::from(*x) != u64::from(x0) + run as u64 {
                    break;
                }
                run += 1;
            }
            let slice = texels.get(i..i + run).unwrap_or(&[]);
            written += self.blend_texel_run(y, x0, slice);
            i += run;
        }
        written
    }

    /// Blend one kept sprite image: `cols` x `rows` colours, row-major, with its top-left at
    /// `(x, y)` (surface pixels, which may be negative or past the edge). The pixels, the clip
    /// and the blended-texel count are those of [`Surface::blend`] over each texel - a sampled
    /// sprite is kept once and laid down again wherever it moves (the minimap's dots).
    pub fn blend_tile(
        &mut self,
        x: i32,
        y: i32,
        cols: u32,
        rows: u32,
        texels: &[[u8; 4]],
    ) -> usize {
        let cols = cols as usize;
        let rows = rows as usize;
        let (width, height) = (self.width as i64, self.height as i64);
        // A piece whose extent does not match the image has nothing to lay down (and bounds the
        // row offsets below).
        let Some(len) = cols.checked_mul(rows) else {
            return 0;
        };
        if len == 0 || texels.len() < len {
            return 0;
        }
        // The clip's row band and column range, as the per-pixel `contains` test keeps them.
        let (clip_x0, clip_x1, clip_y0, clip_y1) = match &self.clip {
            None => (0, width, 0, height),
            Some(c) => (
                i64::from(c.x.max(0)),
                i64::from(c.x).saturating_add(i64::from(c.w)),
                i64::from(c.y.max(0)),
                i64::from(c.y).saturating_add(i64::from(c.h)),
            ),
        };
        let mut written = 0usize;
        for row in 0..rows {
            let dy = i64::from(y) + row as i64;
            if dy < 0 || dy >= height {
                continue;
            }
            // The columns the surface keeps (the per-pixel blend drops a negative or
            // past-the-edge column before it looks at the clip) ...
            let sx0 = i64::from(x).max(0);
            let sx1 = (i64::from(x) + cols as i64).min(width);
            if sx0 >= sx1 {
                continue;
            }
            if self.tracking {
                // Noted before the clip: the extent is measured before it (`draw_bounds`).
                self.note_touch(sx0 as u32, dy as u32);
                self.note_touch((sx1 - 1) as u32, dy as u32);
            }
            // ... and then those the clip keeps.
            let x0 = sx0.max(clip_x0);
            let x1 = sx1.min(clip_x1);
            if dy < clip_y0 || dy >= clip_y1 || x0 >= x1 {
                continue;
            }
            let Some(row_texels) = texels.get(row * cols..row * cols + cols) else {
                continue;
            };
            let skip = (x0 - i64::from(x)) as usize;
            let Some(kept) = row_texels.get(skip..skip + (x1 - x0) as usize) else {
                continue;
            };
            let stride = self.width as usize * 4;
            let base = dy as usize * stride + x0 as usize * 4;
            let Some(dst) = self.rgba8.get_mut(base..base + kept.len() * 4) else {
                continue;
            };
            written += Self::blend_colours_into(dst, kept.iter().copied());
        }
        written
    }

    /// The per-texel arithmetic of [`Surface::blend`] over one destination span and the run's
    /// texels: opaque replaces, transparent skips, the rest mix (round half up) and their
    /// coverage adds.
    fn blend_colours_into(dst: &mut [u8], run: impl Iterator<Item = [u8; 4]>) -> usize {
        let mut written = 0usize;
        let (pxs, _) = dst.as_chunks_mut::<4>();
        for (px, colour) in pxs.iter_mut().zip(run) {
            let alpha = u32::from(colour[3]);
            if alpha == 255 {
                px.copy_from_slice(&colour);
                written += 1;
                continue;
            }
            if alpha == 0 {
                continue;
            }
            let inverse = 255 - alpha;
            for (channel, (slot, src)) in px.iter_mut().zip(colour.iter()).enumerate() {
                let src = u32::from(*src);
                let dst = u32::from(*slot);
                let mixed = match channel {
                    // The coverage: `alpha + below * (1 - alpha)` (the surface holds
                    // premultiplied pixels; see [`Surface::blend`]).
                    3 => (alpha * 255 + dst * inverse + 127) / 255,
                    _ => (src * alpha + dst * inverse + 127) / 255,
                };
                *slot = u8::try_from(mixed.min(255)).unwrap_or(255);
            }
            written += 1;
        }
        written
    }

    /// [`Surface::blend_texels`] for one run: `run.len()` texels for the consecutive columns
    /// `x0..` on row `y`, the same arithmetic as [`Surface::blend`].
    fn blend_texel_run(&mut self, y: u32, x0: u32, run: &[(u32, u32, [u8; 4])]) -> usize {
        // The in-surface part of the run: the per-pixel blend drops a row past the bottom and
        // columns past the right edge before anything else.
        let mut len = run.len();
        if len == 0 || y >= self.height || x0 as usize >= self.width as usize {
            return 0;
        }
        len = len.min(self.width as usize - x0 as usize);
        if self.tracking {
            // Noted before the clip, as the per-pixel blend does: the extent is measured
            // before the clip (`Surface::draw_bounds` ignores it while tracking).
            self.note_touch(x0, y);
            self.note_touch(x0 + (len - 1) as u32, y);
        }
        let mut start = 0usize;
        if let Some(clip) = &self.clip {
            // The clip's row band and column range, as the per-pixel `contains` test keeps
            // them; the run is cut to the columns once.
            let cy0 = i64::from(clip.y.max(0));
            let cy1 = i64::from(clip.y).saturating_add(i64::from(clip.h));
            if i64::from(y) < cy0 || i64::from(y) >= cy1 {
                return 0;
            }
            let clip_x0 = i64::from(clip.x.max(0));
            let clip_x1 = i64::from(clip.x).saturating_add(i64::from(clip.w));
            let from = (clip_x0 - i64::from(x0)).max(0) as usize;
            let to = (clip_x1 - i64::from(x0)).clamp(0, len as i64) as usize;
            start = from.min(len);
            len = to.saturating_sub(start);
            if len == 0 {
                return 0;
            }
        }
        let stride = self.width as usize * 4;
        let base = y as usize * stride + (x0 as usize + start) * 4;
        let Some(dst) = self.rgba8.get_mut(base..base + len * 4) else {
            return 0;
        };
        Self::blend_run_into(dst, run.iter().skip(start).take(len))
    }

    /// [`Surface::blend_texels`] for one run: the per-texel arithmetic of [`Surface::blend`] over
    /// a run of `(x, y, colour)` texels.
    fn blend_run_into<'a>(
        dst: &mut [u8],
        run: impl Iterator<Item = &'a (u32, u32, [u8; 4])>,
    ) -> usize {
        Self::blend_colours_into(dst, run.map(|(_, _, colour)| *colour))
    }

    /// The bytes of one row (four a pixel), or `None` past the bottom.
    pub fn row(&self, y: u32) -> Option<&[u8]> {
        if y >= self.height {
            return None;
        }
        let stride = self.width as usize * 4;
        let at = y as usize * stride;
        self.rgba8.get(at..at + stride)
    }

    /// The bounding box of the pixels where this surface differs from `other` (surfaces of the
    /// same size; `None` when they are identical). A partial repaint of a picture that replaced
    /// a like-sized one repaints only this box.
    pub fn diff_bounds(&self, other: &Surface) -> Option<Rect> {
        if (self.width, self.height) != (other.width, other.height) {
            return None;
        }
        // The true bounding box over every differing texel (the texels are four bytes each; a
        // first/last pair would give only the columns of the first and last difference). Rows are
        // compared whole first (perf3-r68: the detail bust's per-step picture compared texel by
        // texel was ~0.3 ms at 4K); only a differing row is searched for its columns.
        let stride = self.width as usize * 4;
        if stride == 0 {
            return None;
        }
        let mut bounds: Option<(usize, usize, usize, usize)> = None;
        for (y, (ra, rb)) in self
            .rgba8
            .chunks(stride)
            .zip(other.rgba8.chunks(stride))
            .enumerate()
        {
            if ra == rb {
                continue;
            }
            let (ta, tb) = (ra.as_chunks::<4>().0, rb.as_chunks::<4>().0);
            let texels = || ta.iter().zip(tb.iter());
            let Some(first) = texels().position(|(a, b)| a != b) else {
                continue;
            };
            let last = texels().rposition(|(a, b)| a != b).unwrap_or(first);
            bounds = Some(match bounds {
                Some((x0, y0, x1, y1)) => (x0.min(first), y0.min(y), x1.max(last), y1.max(y)),
                None => (first, y, last, y),
            });
        }
        let (x0, y0, x1, y1) = bounds?;
        Some(Rect::new(
            i32::try_from(x0).unwrap_or(0),
            i32::try_from(y0).unwrap_or(0),
            u32::try_from(x1 - x0 + 1).unwrap_or(0),
            u32::try_from(y1 - y0 + 1).unwrap_or(0),
        ))
    }
    /// Blend a horizontal run of sampled (straight-alpha) texels along row `y` from column `x0`:
    /// the pixels and the count [`Surface::blend_texels`] gives for the same run, without the
    /// coordinates stored beside every texel and with the division by 255 done by shifts.
    pub fn blend_straight_span(&mut self, y: u32, x0: u32, texels: &[[u8; 4]]) -> usize {
        let mut len = texels.len();
        if len == 0 || y >= self.height || x0 as usize >= self.width as usize {
            return 0;
        }
        len = len.min(self.width as usize - x0 as usize);
        if self.tracking {
            self.note_touch(x0, y);
            self.note_touch(x0 + (len - 1) as u32, y);
        }
        let mut start = 0usize;
        if let Some(clip) = &self.clip {
            let cy0 = i64::from(clip.y.max(0));
            let cy1 = i64::from(clip.y).saturating_add(i64::from(clip.h));
            if i64::from(y) < cy0 || i64::from(y) >= cy1 {
                return 0;
            }
            let clip_x0 = i64::from(clip.x.max(0));
            let clip_x1 = i64::from(clip.x).saturating_add(i64::from(clip.w));
            let from = (clip_x0 - i64::from(x0)).max(0) as usize;
            let to = (clip_x1 - i64::from(x0)).clamp(0, len as i64) as usize;
            start = from.min(len);
            len = to.saturating_sub(start);
            if len == 0 {
                return 0;
            }
        }
        let stride = self.width as usize * 4;
        let base = y as usize * stride + (x0 as usize + start) * 4;
        let Some(dst) = self.rgba8.get_mut(base..base + len * 4) else {
            return 0;
        };
        let mut written = 0usize;
        let (pxs, _) = dst.as_chunks_mut::<4>();
        for (px, colour) in pxs.iter_mut().zip(texels.iter().skip(start).take(len)) {
            let alpha = u32::from(colour[3]);
            if alpha == 255 {
                px.copy_from_slice(colour);
                written += 1;
                continue;
            }
            if alpha == 0 {
                continue;
            }
            let inverse = 255 - alpha;
            for (channel, (slot, src)) in px.iter_mut().zip(colour.iter()).enumerate() {
                let src = u32::from(*src);
                let dst = u32::from(*slot);
                let sum = match channel {
                    3 => alpha * 255 + dst * inverse + 127,
                    _ => src * alpha + dst * inverse + 127,
                };
                *slot = div255(sum).min(255) as u8;
            }
            written += 1;
        }
        written
    }

    /// Blend a horizontal run of already-premultiplied texels along row `y`, starting at
    /// column `x0`: the arithmetic of [`Surface::blend_premultiplied`], the transparent texels
    /// skipped, the per-pixel bounds, clip and index checks hoisted out of the loop. The run
    /// is cut to the clip once. Returns the texels blended.
    pub fn blend_premultiplied_span(&mut self, y: u32, x0: u32, texels: &[[u8; 4]]) -> usize {
        let mut len = texels.len();
        if len == 0 || y >= self.height || x0 as usize >= self.width as usize {
            return 0;
        }
        len = len.min(self.width as usize - x0 as usize);
        if self.tracking {
            // Noted before the clip, as the per-texel blend does.
            self.note_touch(x0, y);
            self.note_touch(x0 + (len - 1) as u32, y);
        }
        let mut start = 0usize;
        if let Some(clip) = &self.clip {
            let cy0 = i64::from(clip.y.max(0));
            let cy1 = i64::from(clip.y).saturating_add(i64::from(clip.h));
            if i64::from(y) < cy0 || i64::from(y) >= cy1 {
                return 0;
            }
            let clip_x0 = i64::from(clip.x.max(0));
            let clip_x1 = i64::from(clip.x).saturating_add(i64::from(clip.w));
            let from = (clip_x0 - i64::from(x0)).max(0) as usize;
            let to = (clip_x1 - i64::from(x0)).clamp(0, len as i64) as usize;
            start = from.min(len);
            len = to.saturating_sub(start);
            if len == 0 {
                return 0;
            }
        }
        let stride = self.width as usize * 4;
        let base = y as usize * stride + (x0 as usize + start) * 4;
        let Some(dst) = self.rgba8.get_mut(base..base + len * 4) else {
            return 0;
        };
        let mut written = 0usize;
        let (pxs, _) = dst.as_chunks_mut::<4>();
        for (px, colour) in pxs.iter_mut().zip(texels.iter().skip(start).take(len)) {
            let alpha = u32::from(colour[3]);
            if alpha == 255 {
                px.copy_from_slice(colour);
                written += 1;
                continue;
            }
            if alpha == 0 {
                continue;
            }
            let inverse = 255 - alpha;
            for (slot, src) in px.iter_mut().zip(colour.iter()) {
                let src = u32::from(*src);
                let dst = u32::from(*slot);
                let mixed = src + (dst * inverse + 127) / 255;
                *slot = u8::try_from(mixed.min(255)).unwrap_or(255);
            }
            written += 1;
        }
        written
    }

    /// The frame this surface holds.
    pub fn into_frame(self) -> Frame {
        Frame {
            width: self.width,
            height: self.height,
            rgba8: self.rgba8,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The face, and drawing text with it
// ---------------------------------------------------------------------------------------------

/// `x / 255` for `x` below 65 535, by shifts (exact: the identity the 8-bit mixers use).
#[inline]
fn div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

/// A measured face **plus its pixels**, so a glyph's ink can be drawn and not only measured.
///
/// [`FontTable`] deliberately keeps the numbers, not the picture; the painter needs both, so it
/// decodes the sheet once, measures it with the crate's own reader and keeps the RGBA8 the
/// reader measured. The two can therefore never come from different bytes.
#[derive(Clone, Debug)]
pub struct FontAtlas {
    name: String,
    sheet: u32,
    cell: u16,
    pixels: Vec<u8>,
    table: FontTable,
    /// The face's `_outline` sibling's pixels: the engine's second display (`font[1]`), drawn as
    /// pass 0 under the plain text (`0x00938C80`, UI-01-238). `None` for a face whose install has
    /// no sibling (every odd `_neg` face).
    outline: Option<Vec<u8>>,
}

impl FontAtlas {
    /// Measure and keep a decoded RGBA8 sheet (display order, row 0 on top).
    pub fn from_rgba(name: impl Into<String>, width: u32, height: u32, rgba: &[u8]) -> R<Self> {
        let table = FontTable::from_rgba(width, height, rgba)?;
        Ok(Self {
            name: name.into(),
            sheet: width,
            cell: table.cell(),
            pixels: rgba.to_vec(),
            table,
            outline: None,
        })
    }

    /// Decode a `.tga` face and keep its pixels.
    pub fn from_tga(name: impl Into<String>, bytes: &[u8]) -> R<Self> {
        let image = sf_image::decode_tga(bytes)?;
        Self::from_rgba(name, image.width, image.height, &image.pixels)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn table(&self) -> &FontTable {
        &self.table
    }

    /// Fold the face's `_outline` sheet into this atlas: the engine's metric pass (`UI-01-236`)
    /// makes each glyph's box the union of the two sheets' ink boxes and keeps the plain sheet's
    /// advance, and the engine's draw (`0x00938C80`, `UI-01-238`) then paints **pass 0** from the
    /// `_outline` display before **pass 1** from the plain one, over the same merged cells. This
    /// keeps the sibling's pixels, so [`Self::draw_text_tinted`] draws that shadow layer; the
    /// union's extra texel has ink in the sibling, which is what makes the outline visible.
    pub fn merge_outline(&mut self, outline: &FontAtlas) {
        self.table.merge_outline(outline.table());
        self.outline = Some(outline.pixels.clone());
    }

    /// Whether this face has an `_outline` sibling (its shadow pass is drawn).
    pub fn has_outline(&self) -> bool {
        self.outline.is_some()
    }

    /// The pen advance of a string, in texels.
    pub fn text_width(&self, text: &str) -> u32 {
        self.table.measure_str(text).width
    }

    /// Draw one line: the glyphs' ink, with the pen at `x` and the line's ink top at `top`.
    ///
    /// The pen's x is the bar's start (`Glyph::bar_start`), so a glyph's pixel column is
    /// `x + ink.left - bar_start`; the ink row is `top + ink.top - ink_top`. A glyph or a line
    /// that runs off the surface is clipped, never wrapped and never panicked over. Returns how
    /// many texels were painted.
    pub fn draw_text(&self, surface: &mut Surface, x: i32, top: i32, text: &str) -> u64 {
        self.draw_text_tinted(surface, x, top, text, [255, 255, 255])
    }

    /// [`FontAtlas::draw_text`] with the ink painted in `rgb` instead of white (the sheet's
    /// alpha is still the coverage). Added for the UI screens (`sf-ui`), whose labels carry a
    /// colour.
    ///
    /// A face with an `_outline` sibling draws **two passes** as the engine does (`0x00938C80`,
    /// UI-01-238): pass 0 from the sibling under the text, then pass 1 in `rgb`. The sibling's
    /// texels keep their own colour (the shipped sheets are black), so `rgb` never tints the
    /// outline.
    pub fn draw_text_tinted(
        &self,
        surface: &mut Surface,
        x: i32,
        top: i32,
        text: &str,
        rgb: [u8; 3],
    ) -> u64 {
        self.draw_outline(surface, x, top, text)
            .saturating_add(self.draw_ink(surface, x, top, text, rgb))
    }

    /// The first of [`Self::draw_text_tinted`]'s passes alone: the `_outline` sibling's texels.
    pub fn draw_outline(&self, surface: &mut Surface, x: i32, top: i32, text: &str) -> u64 {
        self.outline.as_deref().map_or(0, |outline| {
            self.draw_pass(surface, x, top, text, outline, None)
        })
    }

    /// The second pass alone: the plain sheet's ink in `rgb`.
    pub fn draw_ink(
        &self,
        surface: &mut Surface,
        x: i32,
        top: i32,
        text: &str,
        rgb: [u8; 3],
    ) -> u64 {
        self.draw_pass(surface, x, top, text, &self.pixels, Some(rgb))
    }

    /// One draw pass of `text` at `(x, top)` reading the texels of `pixels` (the plain sheet or
    /// its `_outline` sibling): `tint` paints the caller's colour with the texel's alpha, and
    /// `None` keeps the texel's own colour (the outline pass). The quad is the merged cell box, so
    /// both passes read the same cell coordinates.
    fn draw_pass(
        &self,
        surface: &mut Surface,
        x: i32,
        top: i32,
        text: &str,
        pixels: &[u8],
        tint: Option<[u8; 3]>,
    ) -> u64 {
        let face_top = i32::from(self.table.ink_top());
        let mut pen = x;
        let mut painted = 0u64;
        for scalar in text.chars() {
            // The cell of the character in the text language's sheet (LANG-01): its code-page
            // byte, so Russian and Polish letters find their own sheets' cells.
            let glyph =
                sf_data::language::font_code(scalar).and_then(|code| self.table.glyph(code));
            let Some(glyph) = glyph else {
                pen = pen.saturating_add(i32::from(self.table.fallback()));
                continue;
            };
            if let Some(ink) = glyph.ink {
                let left = pen
                    .saturating_add(i32::from(ink.left))
                    .saturating_sub(i32::from(glyph.bar_start));
                let y0 = top
                    .saturating_add(i32::from(ink.top))
                    .saturating_sub(face_top);
                let cell = u32::from(self.cell);
                let sx0 = u32::from(glyph.column).saturating_mul(cell);
                let sy0 = u32::from(glyph.row).saturating_mul(cell);
                for row in 0..u32::from(ink.height()) {
                    for column in 0..u32::from(ink.width()) {
                        let x_at = sx0
                            .saturating_add(u32::from(ink.left))
                            .saturating_add(column);
                        let y_at = sy0.saturating_add(u32::from(ink.top)).saturating_add(row);
                        let (alpha, colour) = Self::texel(pixels, self.sheet, x_at, y_at);
                        if alpha == 0 {
                            continue;
                        }
                        let px = i64::from(left) + i64::from(column);
                        let py = i64::from(y0) + i64::from(row);
                        let (Ok(px), Ok(py)) = (u32::try_from(px), u32::try_from(py)) else {
                            continue;
                        };
                        let rgb = tint.unwrap_or(colour);
                        if surface.blend(px, py, [rgb[0], rgb[1], rgb[2], alpha]) {
                            painted = painted.saturating_add(1);
                        }
                    }
                }
            }
            pen = pen.saturating_add(i32::from(glyph.advance));
        }
        painted
    }

    /// One sheet texel's `(alpha, rgb)`, or `(0, black)` outside the sheet.
    fn texel(pixels: &[u8], sheet: u32, x: u32, y: u32) -> (u8, [u8; 3]) {
        let at = (y as usize)
            .checked_mul(sheet as usize)
            .and_then(|row| row.checked_add(x as usize))
            .and_then(|index| index.checked_mul(4));
        let Some(at) = at else {
            return (0, [0, 0, 0]);
        };
        match pixels.get(at..at.saturating_add(4)) {
            Some(texel) => (
                texel.get(3).copied().unwrap_or(0),
                [
                    texel.first().copied().unwrap_or(0),
                    texel.get(1).copied().unwrap_or(0),
                    texel.get(2).copied().unwrap_or(0),
                ],
            ),
            None => (0, [0, 0, 0]),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The minimap
// ---------------------------------------------------------------------------------------------

/// A resolved marker label: a TextID and the name the caller resolved for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerLabel {
    pub id: u16,
    /// The name the caller read from text chunk 2016, or `None` when it could not.
    pub name: Option<String>,
}

impl MarkerLabel {
    /// `Name (id)`, or `label (id)` when the caller resolved no name.
    pub fn legend(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} ({})", self.id),
            None => format!("label ({})", self.id),
        }
    }
}

/// One marker: a map cell and the TextID naming it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimapMarker {
    pub x: u16,
    pub y: u16,
    pub label_id: u16,
}

/// The minimap: the map's `0x35` raster, its markers, and the labels the caller resolved.
#[derive(Clone, Debug)]
pub struct Minimap {
    side: u16,
    raster_width: u16,
    raster_height: u16,
    /// `width * height * 3` RGB bytes, row-major.
    rgb: Vec<u8>,
    markers: Vec<MinimapMarker>,
    labels: Vec<MarkerLabel>,
}

/// What drawing the minimap did. Every count names what it counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimapReport {
    /// The map's side in cells.
    pub side: u16,
    /// The raster's size in texels, as the chunk carries it.
    pub raster: [u16; 2],
    /// The markers the prefix held.
    pub markers: usize,
    /// How many were drawn (a marker outside the map's own `[0, side)` corner is refused).
    pub markers_drawn: usize,
    /// How many were not drawn: a cell outside the map's `[0, side)` corner, or no room in the
    /// drawn rectangle. Refused rather than clipped.
    pub markers_outside: usize,
    /// The distinct TextIDs, ascending.
    pub label_ids: Vec<u16>,
    /// How many of those the caller resolved to a name.
    pub labels_resolved: usize,
    /// Where the names came from, or why they are ids.
    pub label_source: String,
    /// One legend line per distinct label, in first-appearance order.
    pub legend: Vec<String>,
}

impl Minimap {
    /// Build from a raster, a side and markers; the raster length must be `w * h * 3`.
    pub fn new(
        side: u16,
        raster_width: u16,
        raster_height: u16,
        rgb: Vec<u8>,
        markers: Vec<MinimapMarker>,
        labels: Vec<MarkerLabel>,
    ) -> R<Self> {
        if side == 0 {
            return Err(err(
                ErrorKind::Schema,
                "a minimap needs a non-zero map side",
            ));
        }
        if raster_width == 0 || raster_height == 0 {
            return Err(err(ErrorKind::Schema, "a minimap needs a non-zero raster"));
        }
        let needed = usize::from(raster_width)
            .checked_mul(usize::from(raster_height))
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(|| {
                err(
                    ErrorKind::Limit,
                    "the minimap raster has no representable size",
                )
            })?;
        if rgb.len() != needed {
            return Err(err(
                ErrorKind::Parse,
                format!(
                    "the minimap raster holds {} bytes; {needed} are required for {}x{} RGB",
                    rgb.len(),
                    raster_width,
                    raster_height
                ),
            ));
        }
        Ok(Self {
            side,
            raster_width,
            raster_height,
            rgb,
            markers,
            labels,
        })
    }

    /// Build from a decoded `0x35` lightmap and its markers.
    ///
    /// The cells are the chunk's own; a marker outside `[0, side)` stays in the list and is
    /// counted as refused at draw time, so the report can say so.
    pub fn from_lightmap(
        lightmap: &sf_map::Lightmap,
        side: u16,
        labels: Vec<MarkerLabel>,
    ) -> R<Self> {
        let markers = lightmap
            .markers
            .as_ref()
            .map(|prefix| {
                prefix
                    .iter()
                    .map(|m| MinimapMarker {
                        x: m.x,
                        y: m.y,
                        label_id: m.label_id,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self::new(
            side,
            lightmap.width,
            lightmap.height,
            // The chunk's bytes are B, G, R (a 24-bit D3D surface, MAP-01-11): display order.
            lightmap
                .pixels
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[b, g, r]| [r, g, b])
                .collect(),
            markers,
            labels,
        )
    }

    pub fn markers(&self) -> &[MinimapMarker] {
        &self.markers
    }

    /// The raster texel that covers a map cell: the map's own scale-down.
    pub fn texel_for_cell(&self, x: u16, y: u16) -> Option<[u8; 3]> {
        if y >= self.side || x >= self.side {
            return None;
        }
        let tx =
            usize::from(x).checked_mul(usize::from(self.raster_width))? / usize::from(self.side);
        let ty =
            usize::from(y).checked_mul(usize::from(self.raster_height))? / usize::from(self.side);
        self.texel(tx, ty)
    }

    /// The raster texel at `(x, y)`, or `None` outside the raster.
    pub fn texel(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if x >= usize::from(self.raster_width) || y >= usize::from(self.raster_height) {
            return None;
        }
        let at = y
            .checked_mul(usize::from(self.raster_width))?
            .checked_add(x)?
            .checked_mul(3)?;
        let px = self.rgb.get(at..at.checked_add(3)?)?;
        Some([*px.first()?, *px.get(1)?, *px.get(2)?])
    }

    /// The destination pixel at the centre of a marker's own cell.
    ///
    /// `px = rect.x + (cell_x * rect.w + rect.w / 2) / side`, clamped into the rectangle. The
    /// half-width rounds to the cell's centre, so the pixel lies inside the cell's own
    /// destination span at every scale (checked in the tests at sides 4 to 1024 against
    /// rectangles from the raster's size up), and a marker and the overview under it read the
    /// same cell - exactly the same raster texel when the overview is drawn at the raster's own
    /// size.
    pub fn marker_pixel(&self, x: u16, y: u16, rect: Rect) -> Option<(u32, u32)> {
        if x >= self.side || y >= self.side || rect.is_empty() {
            return None;
        }
        let width = u64::from(rect.w);
        let height = u64::from(rect.h);
        let side = u64::from(self.side);
        let px = (u64::from(x) * width + width / 2) / side;
        let py = (u64::from(y) * height + height / 2) / side;
        let px = px.min(width.saturating_sub(1));
        let py = py.min(height.saturating_sub(1));
        let x = i64::from(rect.x) + i64::try_from(px).unwrap_or(i64::MAX);
        let y = i64::from(rect.y) + i64::try_from(py).unwrap_or(i64::MAX);
        Some((u32::try_from(x).ok()?, u32::try_from(y).ok()?))
    }

    /// Draw the raster (nearest texel), a one-pixel border and every marker on its own cell.
    pub fn draw(&self, surface: &mut Surface, rect: Rect) -> MinimapReport {
        let mut report = MinimapReport {
            side: self.side,
            raster: [self.raster_width, self.raster_height],
            markers: self.markers.len(),
            markers_drawn: 0,
            markers_outside: 0,
            label_ids: Vec::new(),
            labels_resolved: 0,
            label_source: self.label_source(),
            legend: Vec::new(),
        };
        if rect.is_empty() {
            return report;
        }
        // The overview: nearest texel, so the drawn pixel is the chunk's own colour.
        for row in 0..rect.h {
            for column in 0..rect.w {
                let tx = u64::from(column) * u64::from(self.raster_width) / u64::from(rect.w);
                let ty = u64::from(row) * u64::from(self.raster_height) / u64::from(rect.h);
                let Some(texel) = self.texel(
                    usize::try_from(tx).unwrap_or(0),
                    usize::try_from(ty).unwrap_or(0),
                ) else {
                    continue;
                };
                let x = u32::try_from(rect.x.max(0))
                    .unwrap_or(0)
                    .saturating_add(column);
                let y = u32::try_from(rect.y.max(0))
                    .unwrap_or(0)
                    .saturating_add(row);
                surface.blend(x, y, [texel[0], texel[1], texel[2], 255]);
            }
        }
        // The border, outside the raster: a row/column of grey.
        let border = [200, 200, 200, 255];
        surface.fill_rect(
            Rect::new(rect.x, rect.y.saturating_sub(1), rect.w, 1),
            border,
        );
        surface.fill_rect(
            Rect::new(
                rect.x,
                rect.y
                    .saturating_add(i32::try_from(rect.h).unwrap_or(i32::MAX)),
                rect.w,
                1,
            ),
            border,
        );
        surface.fill_rect(
            Rect::new(rect.x.saturating_sub(1), rect.y, 1, rect.h),
            border,
        );
        surface.fill_rect(
            Rect::new(
                rect.x
                    .saturating_add(i32::try_from(rect.w).unwrap_or(i32::MAX)),
                rect.y,
                1,
                rect.h,
            ),
            border,
        );
        // The markers, each at its own cell's centre, in the label's colour.
        for marker in &self.markers {
            let Some((px, py)) = self.marker_pixel(marker.x, marker.y, rect) else {
                report.markers_outside = report.markers_outside.saturating_add(1);
                continue;
            };
            let colour = label_colour(marker.label_id);
            for dy in 0..3i32 {
                for dx in 0..3i32 {
                    let x = i64::from(px) + i64::from(dx) - 1;
                    let y = i64::from(py) + i64::from(dy) - 1;
                    if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) {
                        if rect.contains(x, y) {
                            surface.blend(x, y, colour);
                        }
                    }
                }
            }
            report.markers_drawn = report.markers_drawn.saturating_add(1);
            if !report.label_ids.contains(&marker.label_id) {
                report.label_ids.push(marker.label_id);
            }
        }
        report.label_ids.sort_unstable();
        report.labels_resolved = report
            .label_ids
            .iter()
            .filter(|id| self.label_for(**id).is_some())
            .count();
        report.legend = self.legend();
        report
    }

    /// The name the caller resolved for a TextID, when it did.
    pub fn label_for(&self, id: u16) -> Option<&str> {
        self.labels
            .iter()
            .find(|label| label.id == id)
            .and_then(|label| label.name.as_deref())
    }

    /// One legend line per distinct label, in first-appearance order.
    pub fn legend(&self) -> Vec<String> {
        let mut seen: Vec<u16> = Vec::new();
        let mut out = Vec::new();
        for marker in &self.markers {
            if seen.contains(&marker.label_id) {
                continue;
            }
            seen.push(marker.label_id);
            let label = self
                .labels
                .iter()
                .find(|label| label.id == marker.label_id)
                .cloned()
                .unwrap_or(MarkerLabel {
                    id: marker.label_id,
                    name: None,
                });
            out.push(label.legend());
        }
        out
    }

    /// Where the names came from, or why they are ids.
    pub fn label_source(&self) -> String {
        if self.labels.is_empty() {
            return "unresolved: the caller passed no TextID table; the legend shows the ids"
                .to_string();
        }
        let named = self.labels.iter().filter(|l| l.name.is_some()).count();
        if named == 0 {
            return format!(
                "unresolved: the caller passed {} TextIDs and named none (text chunk 2016 was \
                 not read); the legend shows the ids",
                self.labels.len()
            );
        }
        format!(
            "caller-resolved: {named} of {} distinct TextIDs named (text chunk 2016, language 1)",
            self.labels.len()
        )
    }
}

/// A marker's colour: one of six, chosen by the TextID so the same label always reads the same.
pub fn label_colour(label_id: u16) -> [u8; 4] {
    const PALETTE: [[u8; 3]; 6] = [
        [255, 210, 100],
        [120, 200, 255],
        [255, 130, 130],
        [150, 240, 150],
        [230, 160, 255],
        [255, 255, 255],
    ];
    let index = usize::from(label_id) % PALETTE.len();
    let colour = PALETTE.get(index).copied().unwrap_or([255, 255, 255]);
    [colour[0], colour[1], colour[2], 255]
}

// ---------------------------------------------------------------------------------------------
// The paced run and its capture
// ---------------------------------------------------------------------------------------------

/// Where a UI run writes its last frame.
#[derive(Clone, Debug)]
pub struct UiCaptureRequest {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
}

/// Where a panel goes on the frame, and which page of it to draw.
#[derive(Clone, Debug)]
pub struct PanelRequest {
    pub panel: crate::panel::Panel,
    pub rect: Rect,
    /// The page to draw, 0-based. A page past the last is refused by name.
    pub page: usize,
}

/// What to draw, how often, and where the artefact goes.
pub struct UiRunRequest {
    pub atlas: FontAtlas,
    /// The HUD text block, one entry per line.
    pub hud_lines: Vec<String>,
    /// The HUD block's origin: the ink top of its first line.
    pub hud_origin: (i32, i32),
    /// The minimap, when this frame draws one. A panel-only frame draws none, and its minimap
    /// report is the empty one (`side` 0: no raster in this frame).
    pub minimap: Option<Minimap>,
    /// Where the overview goes.
    pub minimap_rect: Rect,
    /// The marker legend's origin (the ink top of its first line).
    pub legend_origin: (i32, i32),
    /// A panel built from data outside the renderer (the save's own rows), when the frame has
    /// one. It is drawn last, over everything else.
    pub panel: Option<PanelRequest>,
    pub width: u32,
    pub height: u32,
    /// The cadence, in frames per second.
    pub fps: f64,
    /// How many frames to compose.
    pub frames: u64,
    /// Whether to wait for the cadence. `false` composes as fast as it can, which the drift
    /// report then shows as a short run.
    pub pace: bool,
    pub capture: Option<UiCaptureRequest>,
    /// What is drawn: the map's name, so the sidecar says what the frame shows.
    pub subject: String,
    pub tick: u64,
    pub sim_hash: String,
    pub build: String,
    /// The clock origin the report's times are measured from.
    pub epoch: Instant,
}

/// The metadata sidecar written beside a UI frame: the numbers the drawing used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiCaptureMetadata {
    pub schema: String,
    /// What the frame shows: the map's name.
    pub subject: String,
    pub tick: u64,
    pub sim_hash: String,
    pub build: String,
    pub resolution: [u32; 2],
    /// The image's file name, relative to the metadata file.
    pub image: String,
    /// The face's measured numbers, so a reader can re-derive every line position.
    pub metrics: HudMetrics,
    /// The laid-out HUD lines with their ink tops and baselines.
    pub hud: Vec<HudLine>,
    /// The step the layout used.
    pub line_step_used: u16,
    /// The minimap draw report: side, raster, markers, labels. The empty report (`side` 0) means
    /// this frame drew no minimap.
    pub minimap: MinimapReport,
    /// The panel this frame drew, with its page, its rows and the reason any field is raw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<crate::panel::PanelLayout>,
    /// Frames composed in the run the capture came from.
    pub frames_presented: u64,
    pub wall_seconds: f64,
    pub cadence_seconds: f64,
    pub drift_seconds: f64,
    pub drift_frames: f64,
    pub tolerance_seconds: f64,
    pub paced: bool,
    /// What this slice does not do.
    pub not_in_slice: Vec<String>,
}

/// A written UI capture.
#[derive(Clone, Debug)]
pub struct UiCaptureResult {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    pub metadata: UiCaptureMetadata,
}

/// What a UI run did. Every field names what it counts; the drift is stated against the cadence.
#[derive(Clone, Debug)]
pub struct UiRunReport {
    /// Frames composed and written through the capture path (no window surface is opened).
    pub frames_presented: u64,
    /// The cadence the run was asked for, in frames per second.
    pub fps: f64,
    /// The wall time from the first frame's start to the last frame's draw.
    pub wall_seconds: f64,
    /// Where the cadence puts the last frame: `(frames - 1) / fps`.
    pub cadence_seconds: f64,
    /// `wall_seconds - cadence_seconds`: positive means the run was late.
    pub drift_seconds: f64,
    /// The same drift in frames.
    pub drift_frames: f64,
    /// The tolerance the run is held to.
    pub tolerance_seconds: f64,
    /// Whether the drift is inside the tolerance.
    pub within_tolerance: bool,
    /// Whether the run waited for its cadence.
    pub paced: bool,
    /// The laid-out HUD block.
    pub layout: HudLayout,
    /// Texels of glyph ink the last frame carries.
    pub glyph_texels: u64,
    /// The minimap draw report from the last frame.
    pub minimap: MinimapReport,
    /// The panel the last frame drew, when it drew one.
    pub panel: Option<crate::panel::PanelLayout>,
    /// The windowed presentation's own report: whether frames reached a window surface, and the
    /// comparison that makes the capture those pixels. `None` for the CPU-only compose path.
    pub presentation: Option<crate::ui_window::PresentationReport>,
    /// The written capture, when one was asked for.
    pub capture: Option<UiCaptureResult>,
    /// What this slice does not do.
    pub not_in_slice: Vec<String>,
}

/// The tolerance a UI run is held to, in seconds: one frame period plus the same fixed 50 ms
/// [`crate::video::drift_tolerance_seconds`] uses, so the HUD is held to the cutscene's rule.
pub fn ui_drift_tolerance_seconds(fps: f64) -> f64 {
    crate::video::drift_tolerance_seconds(fps)
}

/// Refuse a run whose drift is beyond `tolerance`, naming which way it went.
///
/// A **short** run (it presented its frames faster than the cadence, so `drift < -tolerance`)
/// did not show the HUD at the stated frame rate; a **late** run could not keep up. Both are
/// refusals, not warnings - the same rule `video.play` applies.
pub fn refuse_drift(report: &UiRunReport, tolerance: f64) -> R<()> {
    if report.drift_seconds < -tolerance {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "the UI run is short: {} frames in {:.3} s, but the {:.3} fps cadence puts the \
                 last frame at {:.3} s, so the drift is {:.3} s ({:.2} frames) and the tolerance \
                 is {tolerance:.3} s",
                report.frames_presented,
                report.wall_seconds,
                report.fps,
                report.cadence_seconds,
                report.drift_seconds,
                report.drift_frames
            ),
        ));
    }
    if report.drift_seconds > tolerance {
        return Err(err(
            ErrorKind::Internal,
            format!(
                "the UI run drifted beyond its tolerance: {} frames in {:.3} s against a \
                 {:.3} fps cadence of {:.3} s; the drift is {:.3} s ({:.2} frames), the \
                 tolerance {tolerance:.3} s",
                report.frames_presented,
                report.wall_seconds,
                report.fps,
                report.cadence_seconds,
                report.drift_seconds,
                report.drift_frames
            ),
        ));
    }
    Ok(())
}

/// Everything a frame draws, laid out once so the CPU compose and the presented run compose the
/// **same** frame from the same numbers.
pub(crate) struct UiFrames {
    pub hud: HudLayout,
    pub legend: HudLayout,
    pub panel: Option<crate::panel::PanelLayout>,
}

/// What a UI run's clock did: the block the cutscene's report publishes, in the same shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct UiTiming {
    pub frames: u64,
    pub wall_seconds: f64,
    pub cadence_seconds: f64,
    pub drift_seconds: f64,
    pub tolerance_seconds: f64,
    pub paced: bool,
}

impl UiTiming {
    /// The timing of `frames` frames at `fps` that took `wall_seconds` from the first frame's
    /// start to the last frame's draw.
    pub(crate) fn after(frames: u64, wall_seconds: f64, fps: f64, paced: bool) -> Self {
        let cadence_seconds = (frames.saturating_sub(1)) as f64 / fps;
        Self {
            frames,
            wall_seconds,
            cadence_seconds,
            drift_seconds: wall_seconds - cadence_seconds,
            tolerance_seconds: ui_drift_tolerance_seconds(fps),
            paced,
        }
    }

    pub(crate) fn within_tolerance(self) -> bool {
        self.drift_seconds.abs() <= self.tolerance_seconds
    }

    pub(crate) fn drift_frames(self, fps: f64) -> f64 {
        self.drift_seconds * fps
    }
}

/// Check the request's bounds and lay out every block it draws.
///
/// Both paths call this, so a request the CPU path refuses cannot be drawn by the window and a
/// refused page cannot become a page of pixels.
pub(crate) fn plan_ui(request: &UiRunRequest) -> R<UiFrames> {
    if request.frames == 0 {
        return Err(err(ErrorKind::Limit, "a UI run needs at least one frame"));
    }
    if !request.fps.is_finite() || request.fps <= 0.0 {
        return Err(err(ErrorKind::Schema, "a UI run needs a usable frame rate"));
    }
    if request.hud_lines.len() > MAX_HUD_LINES {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "the HUD block holds {} lines; the bound is {MAX_HUD_LINES}",
                request.hud_lines.len()
            ),
        ));
    }
    let hud = hud_layout(&request.atlas.table, &request.hud_lines, request.hud_origin);
    let legend_lines = request
        .minimap
        .as_ref()
        .map(|minimap| minimap.legend())
        .unwrap_or_default();
    let legend = hud_layout(&request.atlas.table, &legend_lines, request.legend_origin);
    let panel = match &request.panel {
        Some(panel) => Some(crate::panel::panel_layout(
            &request.atlas.table,
            &panel.panel,
            panel.rect,
            panel.page,
        )?),
        None => None,
    };
    Ok(UiFrames { hud, legend, panel })
}

/// Compose one frame on the CPU: the HUD block, the minimap and its legend, then the panel.
///
/// The returned count is the glyph texels this frame painted, and the report is the minimap's
/// own (`MinimapReport::default()`, `side` 0, when the frame draws no minimap).
pub(crate) fn compose_ui_frame(
    request: &UiRunRequest,
    frames: &UiFrames,
) -> R<(Surface, u64, MinimapReport)> {
    let mut frame = Surface::new(request.width, request.height)?;
    frame.fill([16, 20, 24, 255]);
    let mut painted = 0u64;
    for line in &frames.hud.lines {
        painted = painted.saturating_add(request.atlas.draw_text(
            &mut frame,
            request.hud_origin.0,
            line.top,
            &line.text,
        ));
    }
    let minimap_report = match &request.minimap {
        Some(minimap) => minimap.draw(&mut frame, request.minimap_rect),
        None => MinimapReport::default(),
    };
    for line in &frames.legend.lines {
        painted = painted.saturating_add(request.atlas.draw_text(
            &mut frame,
            request.legend_origin.0,
            line.top,
            &line.text,
        ));
    }
    if let Some(panel) = &frames.panel {
        painted =
            painted.saturating_add(crate::panel::draw_panel(&mut frame, &request.atlas, panel));
    }
    Ok((frame, painted, minimap_report))
}

/// Wait for frame `index`'s slot in the cadence, measured from `started`.
pub(crate) fn wait_for_slot(started: Instant, index: u64, fps: f64) {
    let target = index as f64 / fps;
    let since = started.elapsed().as_secs_f64();
    if target > since {
        std::thread::sleep(std::time::Duration::from_secs_f64(target - since));
    }
}

/// The report of a run, from the numbers both paths produce.
pub(crate) fn ui_run_report(
    request: &UiRunRequest,
    frames: &UiFrames,
    minimap: &MinimapReport,
    glyph_texels: u64,
    timing: UiTiming,
) -> UiRunReport {
    UiRunReport {
        frames_presented: timing.frames,
        fps: request.fps,
        wall_seconds: timing.wall_seconds,
        cadence_seconds: timing.cadence_seconds,
        drift_seconds: timing.drift_seconds,
        drift_frames: timing.drift_frames(request.fps),
        tolerance_seconds: timing.tolerance_seconds,
        within_tolerance: timing.within_tolerance(),
        paced: timing.paced,
        layout: frames.hud.clone(),
        glyph_texels,
        minimap: minimap.clone(),
        panel: frames.panel.clone(),
        presentation: None,
        capture: None,
        not_in_slice: NOT_IN_SLICE.iter().map(|s| (*s).to_string()).collect(),
    }
}

/// Write a frame through the capture path: the PNG, then the sidecar with the numbers that made
/// it. Both paths use this one writer, so a presented capture and a composed capture cannot
/// disagree about what they claim.
pub(crate) fn write_ui_capture(
    request: &UiRunRequest,
    frames: &UiFrames,
    minimap: &MinimapReport,
    image: &Frame,
    timing: UiTiming,
) -> R<Option<UiCaptureResult>> {
    let Some(capture_request) = &request.capture else {
        return Ok(None);
    };
    let metadata = UiCaptureMetadata {
        schema: UI_CAPTURE_SCHEMA.to_string(),
        subject: request.subject.clone(),
        tick: request.tick,
        sim_hash: request.sim_hash.clone(),
        build: request.build.clone(),
        resolution: [image.width, image.height],
        image: capture_request
            .image_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| capture_request.image_path.display().to_string()),
        metrics: frames.hud.metrics.clone(),
        hud: frames.hud.lines.clone(),
        line_step_used: frames.hud.step,
        minimap: minimap.clone(),
        panel: frames.panel.clone(),
        frames_presented: timing.frames,
        wall_seconds: timing.wall_seconds,
        cadence_seconds: timing.cadence_seconds,
        drift_seconds: timing.drift_seconds,
        drift_frames: timing.drift_frames(request.fps),
        tolerance_seconds: timing.tolerance_seconds,
        paced: timing.paced,
        not_in_slice: NOT_IN_SLICE.iter().map(|s| (*s).to_string()).collect(),
    };
    crate::capture::write_png(&capture_request.image_path, image)?;
    write_metadata(&capture_request.metadata_path, &metadata)?;
    Ok(Some(UiCaptureResult {
        image_path: capture_request.image_path.clone(),
        metadata_path: capture_request.metadata_path.clone(),
        metadata,
    }))
}

/// Compose `frames` frames at `fps`, then write the last one through the capture path.
pub fn run_ui(request: UiRunRequest) -> R<UiRunReport> {
    let frames = plan_ui(&request)?;
    let started = Instant::now();
    let mut last: Option<(Surface, u64, MinimapReport)> = None;
    for index in 0..request.frames {
        if request.pace {
            wait_for_slot(started, index, request.fps);
        }
        let (surface, painted, minimap) = compose_ui_frame(&request, &frames)?;
        last = Some((surface, painted, minimap));
    }
    let timing = UiTiming::after(
        request.frames,
        started.elapsed().as_secs_f64(),
        request.fps,
        request.pace,
    );
    let (surface, glyph_texels, minimap) =
        last.ok_or_else(|| err(ErrorKind::Internal, "the UI run composed no frame"))?;
    let mut report = ui_run_report(&request, &frames, &minimap, glyph_texels, timing);
    report.capture = write_ui_capture(&request, &frames, &minimap, &surface.into_frame(), timing)?;
    Ok(report)
}

fn write_metadata(path: &Path, metadata: &UiCaptureMetadata) -> R<()> {
    let text = serde_json::to_string_pretty(metadata)
        .map_err(|e| err(ErrorKind::Internal, format!("serialise UI metadata: {e}")))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| path_err(ErrorKind::Io, parent, e))?;
    }
    std::fs::write(path, text.as_bytes()).map_err(|e| path_err(ErrorKind::Io, path, e))?;
    Ok(())
}

/// Blend one straight source colour over one premultiplied RGBA pixel (`px` is its four bytes);
/// `false` when nothing was written (a fully transparent source).
fn blend_straight(px: &mut [u8], colour: [u8; 4]) -> bool {
    let alpha = u32::from(colour[3]);
    if alpha == 255 {
        px.copy_from_slice(&colour);
        return true;
    }
    if alpha == 0 {
        return false;
    }
    let inverse = 255 - alpha;
    // The surface holds **premultiplied** pixels: every layer that reads it (the HUD frame,
    // the window presenter) blends with `ONE, ONE_MINUS_SRC_ALPHA`. A straight source thus
    // contributes `colour * alpha`, and its coverage adds to what is already there:
    // `alpha + below * (1 - alpha)` — not `alpha * alpha + ...`, which made every translucent
    // texel of the art (the options panel's 0.5 black, the top bar's slot boxes) see-through.
    for (channel, src) in colour.iter().enumerate().take(3) {
        let src = u32::from(*src);
        let dst = u32::from(px.get(channel).copied().unwrap_or(0));
        let mixed = (src * alpha + dst * inverse + 127) / 255;
        if let Some(slot) = px.get_mut(channel) {
            *slot = u8::try_from(mixed).unwrap_or(255);
        }
    }
    let below = u32::from(px.get(3).copied().unwrap_or(0));
    let covered = (alpha * 255 + below * inverse + 127) / 255;
    if let Some(slot) = px.get_mut(3) {
        *slot = u8::try_from(covered.min(255)).unwrap_or(255);
    }
    true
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

    /// The row-wise box equals the per-texel box (the one before perf3-r68) on random changes.
    #[test]
    fn the_row_wise_diff_box_equals_the_per_texel_box() {
        fn per_texel(a: &Surface, b: &Surface) -> Option<(usize, usize, usize, usize)> {
            let width = (a.width as usize).max(1);
            let mut bounds: Option<(usize, usize, usize, usize)> = None;
            for (i, (p, q)) in a
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .zip(b.rgba8.as_chunks::<4>().0)
                .enumerate()
            {
                if p != q {
                    let (x, y) = (i % width, i / width);
                    bounds = Some(match bounds {
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                        None => (x, y, x, y),
                    });
                }
            }
            bounds
        }
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for round in 0..200 {
            let (w, h) = (1 + next() % 40, 1 + next() % 30);
            let a = Surface::new(w, h).unwrap();
            let mut b = Surface::new(w, h).unwrap();
            for _ in 0..(round % 6) {
                let at = next() as usize % b.rgba8.len();
                b.rgba8[at] ^= 1 + (next() % 255) as u8;
            }
            let want = per_texel(&a, &b).map(|(x0, y0, x1, y1)| {
                (
                    x0 as i32,
                    y0 as i32,
                    (x1 - x0 + 1) as u32,
                    (y1 - y0 + 1) as u32,
                )
            });
            let got = a.diff_bounds(&b).map(|r| (r.x, r.y, r.w, r.h));
            assert_eq!(got, want, "round {round} ({w}x{h})");
        }
    }

    #[test]
    fn the_diff_box_is_in_texels_not_bytes() {
        let a = Surface::new(10, 8).unwrap();
        let mut b = Surface::new(10, 8).unwrap();
        b.blend(3, 2, [255, 255, 255, 255]);
        b.blend(8, 3, [255, 255, 255, 255]);
        b.blend(6, 5, [255, 255, 255, 255]);
        let r = a.diff_bounds(&b).unwrap();
        // The columns of the first (3) and last (6) difference are not the box's: 8 lies right.
        assert_eq!((r.x, r.y, r.w, r.h), (3, 2, 6, 4));
        assert!(a.diff_bounds(&a).is_none());
    }

    #[test]
    fn a_translucent_pixel_over_an_opaque_one_keeps_it_opaque() {
        let mut s = Surface::new(2, 1).unwrap();
        s.blend(0, 0, [200, 100, 50, 255]);
        s.blend(0, 0, [0, 0, 0, 128]);
        let frame = s.into_frame();
        // Darkened, still opaque (the item grid's cells over the window leather).
        assert_eq!(frame.rgba8[3], 255);
        assert!(frame.rgba8[0] < 120 && frame.rgba8[0] > 80);
    }

    #[test]
    fn blended_texel_runs_paint_the_same_pixels_as_per_texel_blends() {
        // A row of texels with every alpha class (opaque, transparent, partial), drawn in runs
        // and one by one, with and without a clip and with tracking on: the same pixels, the
        // same blended count, the same tracked extent.
        let texels: Vec<(u32, u32, [u8; 4])> = (0..12u32)
            .map(|i| {
                let alpha = match i % 4 {
                    0 => 255,
                    1 => 0,
                    2 => 128,
                    _ => 1,
                };
                (4 + i, 3, [i as u8, 200 - i as u8, 50, alpha])
            })
            .collect();
        for clip in [
            None,
            Some(Rect::new(6, 0, 4, 8)),
            Some(Rect::new(-4, 0, 40, 8)),
        ] {
            let mut span = Surface::new(16, 8).unwrap();
            let mut one = Surface::new(16, 8).unwrap();
            span.set_clip(clip);
            one.set_clip(clip);
            span.track(true);
            one.track(true);
            let written = span.blend_texels(&texels);
            let mut written_one = 0;
            for (x, y, texel) in &texels {
                if one.blend(*x, *y, *texel) {
                    written_one += 1;
                }
            }
            assert_eq!(written, written_one, "clip {clip:?}");
            assert_eq!(span.touched(), one.touched(), "clip {clip:?}");
            assert_eq!(span.into_frame().rgba8, one.into_frame().rgba8);
        }
    }

    #[test]
    fn a_kept_sprite_tile_paints_the_same_pixels_as_per_texel_blends() {
        // The minimap's dots are sampled once and laid down again wherever they move: the tile
        // at every origin (also negative and past the edge), with and without a clip and with
        // tracking on, must paint the pixels of a per-texel blend at the same positions.
        let (cols, rows) = (5usize, 4u32);
        let texels: Vec<[u8; 4]> = (0..cols as u32 * rows)
            .map(|i| {
                let alpha = match i % 5 {
                    0 => 255,
                    1 => 0,
                    2 => 128,
                    3 => 7,
                    _ => 200,
                };
                [i as u8, (200 - i) as u8, 50, alpha]
            })
            .collect();
        for clip in [
            None,
            Some(Rect::new(6, 1, 4, 8)),
            Some(Rect::new(-4, 0, 40, 12)),
            // A band shorter than the tile: rows below it must not be written (the per-pixel
            // blend's row test), and neither must columns left of its x.
            Some(Rect::new(6, 1, 4, 2)),
        ] {
            for (x, y) in [(4i32, 2i32), (-2, 1), (14, 6), (12, -3), (20, 20)] {
                let mut tile = Surface::new(18, 10).unwrap();
                let mut one = Surface::new(18, 10).unwrap();
                tile.set_clip(clip);
                one.set_clip(clip);
                tile.track(true);
                one.track(true);
                let written = tile.blend_tile(x, y, cols as u32, rows, &texels);
                let mut written_one = 0;
                for (i, texel) in texels.iter().enumerate() {
                    let (dx, dy) = (x + (i % cols) as i32, y + (i / cols) as i32);
                    if let (Ok(px), Ok(py)) = (u32::try_from(dx), u32::try_from(dy)) {
                        if one.blend(px, py, *texel) {
                            written_one += 1;
                        }
                    }
                }
                assert_eq!(written, written_one, "clip {clip:?} at ({x}, {y})");
                assert_eq!(tile.touched(), one.touched(), "clip {clip:?} at ({x}, {y})");
                assert_eq!(
                    tile.into_frame().rgba8,
                    one.into_frame().rgba8,
                    "clip {clip:?} at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn a_texel_run_cut_by_the_clip_never_writes_outside_it() {
        // A run that starts left of the clip and ends past it: only the inside is written.
        let texels: Vec<(u32, u32, [u8; 4])> =
            (0..10u32).map(|i| (i, 0, [255u8, 0, 0, 255])).collect();
        let mut s = Surface::new(16, 4).unwrap();
        s.set_clip(Some(Rect::new(3, 0, 4, 4)));
        let written = s.blend_texels(&texels);
        assert_eq!(written, 4);
        let frame = s.into_frame();
        for (x, chunk) in frame.rgba8.as_chunks::<4>().0.iter().enumerate() {
            let inside = (3..7).contains(&x);
            assert_eq!(chunk[3] != 0, inside, "column {x}");
        }
    }

    #[test]
    fn a_run_on_a_row_outside_the_clip_writes_nothing() {
        let texels: Vec<(u32, u32, [u8; 4])> =
            (0..4u32).map(|i| (i, 2, [0u8, 255, 0, 255])).collect();
        let mut s = Surface::new(8, 8).unwrap();
        s.set_clip(Some(Rect::new(0, 0, 8, 2)));
        assert_eq!(s.blend_texels(&texels), 0);
        assert!(s.into_frame().rgba8.iter().all(|b| *b == 0));
    }

    #[test]
    fn a_laid_back_picture_is_cut_by_the_clip() {
        // Round 62: a kept window picture laid back over a clipped HUD replay must not
        // overwrite the frame outside the repainted zone (the equipment page's 3-D hero
        // vanished when the next zone repaint replaced the window's rectangle with the cached
        // picture, the merchant's content was wiped by the bare frame).
        let mut pic = Surface::new(4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                pic.blend(x, y, [255, 0, 0, 255]);
            }
        }
        let mut s = Surface::new(16, 8).unwrap();
        s.blend(7, 3, [0, 255, 0, 255]); // a pixel of the last full paint, left of the picture
        s.set_clip(Some(Rect::new(8, 0, 4, 8)));
        s.lay_over(6, 2, &pic);
        let frame = s.into_frame();
        let at = |x: u32, y: u32| {
            let o = (y * 16 + x) as usize * 4;
            [
                frame.rgba8[o],
                frame.rgba8[o + 1],
                frame.rgba8[o + 2],
                frame.rgba8[o + 3],
            ]
        };
        assert_eq!(at(7, 3), [0, 255, 0, 255], "outside the clip: untouched");
        assert_eq!(at(6, 2), [0, 0, 0, 0], "left of the clip: untouched");
        assert_eq!(at(8, 2), [255, 0, 0, 255], "inside the clip: laid back");
        assert_eq!(
            at(9, 5),
            [255, 0, 0, 255],
            "the picture's rows inside the clip"
        );
    }

    #[test]
    fn a_translucent_pixel_on_an_empty_surface_keeps_its_coverage() {
        // The HUD picture is premultiplied (the window blends it with ONE, ONE_MINUS_SRC_ALPHA):
        // a texel of alpha 128 must contribute half, not a quarter (128 * 128 / 255 = 64).
        let mut s = Surface::new(1, 1).unwrap();
        s.blend(0, 0, [255, 0, 0, 128]);
        let frame = s.into_frame();
        assert_eq!(frame.rgba8[3], 128);
        assert_eq!(frame.rgba8[0], 128);
        // And a second half-transparent texel over it gives three quarters.
        s = Surface::from_frame(frame).unwrap();
        s.blend(0, 0, [255, 0, 0, 128]);
        let frame = s.into_frame();
        assert_eq!(frame.rgba8[3], 192);
        assert_eq!(frame.rgba8[0], 192);
    }

    /// A 256-texel sheet whose every cell advances by `advance` and paints a 3 x 2 block at
    /// cell columns 2..4 and rows 2..3, with the bar on the band's last row.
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

    /// [`painted_sheet`]'s outline sibling: the same cell with the ink block one texel further
    /// out on each side and its own, longer bar.
    fn outline_sheet(sheet: u32, advance: u16) -> Vec<u8> {
        let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
        let cell = sheet / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = u32::try_from(index % COLUMNS).unwrap();
            let row = u32::try_from(index / COLUMNS).unwrap();
            let x0 = column * cell;
            let y0 = row * cell;
            for dy in 1..5u32 {
                for dx in 1..6u32 {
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

    #[test]
    fn the_outline_sheet_widens_the_box_through_the_atlas_and_keeps_the_width() {
        // The door the outline pass takes (UI-01-236): the box becomes the union and
        // the pen stays the plain sheet's, so no text changes width.
        let plain = atlas(256, 6);
        let mut merged = atlas(256, 6);
        let outline =
            FontAtlas::from_rgba("synthetic_outline", 256, 256, &outline_sheet(256, 9)).unwrap();
        merged.merge_outline(&outline);
        assert_eq!(
            merged.text_width("SpellForce"),
            plain.text_width("SpellForce")
        );
        assert_ne!(
            outline.table().measure(b"SpellForce").width,
            plain.text_width("SpellForce")
        );
        let box_ = merged.table().glyph(b'A').and_then(|g| g.ink).expect("ink");
        assert_eq!((box_.left, box_.top, box_.right, box_.bottom), (1, 1, 5, 4));
        // The merge keeps the plain sheet's pitch: the screens lay text blocks out by the ink
        // extent, and the engine's own step (`+0x1F94`, the merged maximum) is not modelled.
        assert_eq!(merged.table().line_height(), plain.table().line_height());
    }

    /// A face with its `_outline` sibling draws the sibling as **pass 0** under the plain text
    /// (`0x00938C80`, UI-01-238): the ring the union box added is painted in the sibling's own
    /// colour, and the plain pass keeps the caller's tint.
    #[test]
    fn the_outline_pass_paints_the_siblings_ring_under_the_plain_text() {
        let mut merged = atlas(256, 6);
        let outline =
            FontAtlas::from_rgba("synthetic_outline", 256, 256, &outline_sheet(256, 9)).unwrap();
        merged.merge_outline(&outline);
        assert!(merged.has_outline());
        // A white surface makes both the black ring and the red block visible.
        let white = Frame {
            width: 32,
            height: 32,
            rgba8: vec![255u8; 32 * 32 * 4],
        };
        let mut surface = Surface::from_frame(white.clone()).unwrap();
        merged.draw_text_tinted(&mut surface, 4, 4, "A", [200, 30, 40]);
        let frame = surface.into_frame();
        let pixel = |x: u32, y: u32| {
            let at = ((y * frame.width + x) * 4) as usize;
            [frame.rgba8[at], frame.rgba8[at + 1], frame.rgba8[at + 2]]
        };
        let glyph = merged.table().glyph(b'A').expect("glyph");
        let ink = glyph.ink.expect("ink");
        let ink_top = merged.table().ink_top();
        let left = 4 + i32::from(ink.left) - i32::from(glyph.bar_start);
        let top = 4 + i32::from(ink.top) - i32::from(ink_top);
        // The plain block (cell columns 2..5, rows 2..4) keeps the caller's tint: it is the
        // union-relative (2, 2) texel.
        let plain = pixel(
            u32::try_from(left + 2).unwrap(),
            u32::try_from(top + 2).unwrap(),
        );
        assert_eq!(plain, [200, 30, 40], "the plain pass keeps the tint");
        // The sibling's ring, one texel to the left, is its own black.
        let ring = pixel(
            u32::try_from(left).unwrap(),
            u32::try_from(top + 2).unwrap(),
        );
        assert_eq!(ring, [0, 0, 0], "the outline pass under the text");
        // The same spot without the sibling stays untouched: one pass, the plain box only.
        let mut plain_only = Surface::from_frame(white).unwrap();
        atlas(256, 6).draw_text_tinted(&mut plain_only, 4, 4, "A", [200, 30, 40]);
        let alone = plain_only.into_frame();
        let at = (((u32::try_from(top + 2).unwrap()) * alone.width + u32::try_from(left).unwrap())
            * 4) as usize;
        assert_eq!(
            [alone.rgba8[at], alone.rgba8[at + 1], alone.rgba8[at + 2]],
            [255, 255, 255],
            "no sibling, no ring"
        );
    }

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn the_line_positions_are_the_measured_step_and_baseline() {
        let atlas = atlas(256, 6);
        let table = atlas.table();
        assert_eq!(table.cell(), 16);
        assert_eq!(table.line_step(), 15);
        assert_eq!(table.baseline_row(), 15);
        assert_eq!(table.ink_top(), 2);
        assert_eq!(table.line_height(), 2);
        let layout = hud_layout(table, &lines(&["one", "two", "three"]), (10, 20));
        assert_eq!(layout.metrics.line_step, 15);
        assert_eq!(layout.metrics.baseline_offset(), 13);
        assert_eq!(layout.step, 15);
        // The first line's ink top is the origin; its baseline is 13 rows down.
        let first = layout.lines.first().unwrap();
        assert_eq!((first.top, first.baseline), (20, 33));
        // The second line is one measured step below, not one ink height and not one advance.
        let second = layout.lines.get(1).unwrap();
        assert_eq!((second.top, second.baseline), (35, 48));
        assert_eq!(second.step_from(first.top), i32::from(table.line_step()));
        assert_ne!(second.step_from(first.top), i32::from(table.line_height()));
        // The advance is the measured pen width of the text, per line.
        assert_eq!(first.advance, table.measure(b"one").width);
        // Three lines: one ink extent plus two measured steps.
        assert_eq!(layout.block_height(), 2 + 15 * 2);
    }

    #[test]
    fn a_planted_line_height_of_the_advance_or_the_ink_extent_fails() {
        // The positive control: the same face, laid out with the step a guess would pick. Both
        // guesses must move every line, so the measured layout is a choice and not a coincidence.
        let atlas = atlas(256, 6);
        let table = atlas.table();
        let texts = lines(&["SpellForce", "HUD"]);
        let measured = hud_layout(table, &texts, (0, 0));
        let by_advance = hud_layout_with_step(table, &texts, (0, 0), table.advance(b'A'));
        let by_extent = hud_layout_with_step(table, &texts, (0, 0), table.line_height());
        assert_ne!(measured, by_advance);
        assert_ne!(measured, by_extent);
        assert_eq!(
            measured.lines.get(1).unwrap().top,
            i32::from(table.line_step())
        );
        assert_eq!(
            by_advance.lines.get(1).unwrap().top,
            i32::from(table.advance(b'A'))
        );
        assert_eq!(
            by_extent.lines.get(1).unwrap().top,
            i32::from(table.line_height())
        );
        assert_ne!(
            measured.lines.get(1).unwrap().top,
            by_advance.lines.get(1).unwrap().top
        );
    }

    #[test]
    fn drawing_text_puts_ink_where_the_pen_and_the_ink_box_say() {
        let atlas = atlas(256, 6);
        let layout = hud_layout(atlas.table(), &lines(&["A"]), (8, 4));
        let line = layout.lines.first().unwrap();
        let mut surface = Surface::new(64, 64).unwrap();
        surface.fill([0, 0, 0, 255]);
        let painted = atlas.draw_text(&mut surface, 8, line.top, &line.text);
        assert_eq!(painted, 6, "the synthetic glyph paints 3 x 2 texels");
        // The ink starts at pen + 2, and the line's ink top + 2 because the face's ink top is 2.
        assert_eq!(surface.pixel(10, 4).unwrap(), [255, 255, 255, 255]);
        assert_eq!(surface.pixel(9, 4).unwrap(), [0, 0, 0, 255]);
        assert_eq!(surface.pixel(10, 3).unwrap(), [0, 0, 0, 255]);
        // The pen advances past the glyph: a second 'A' starts 6 texels later.
        let mut second = Surface::new(64, 64).unwrap();
        second.fill([0, 0, 0, 255]);
        atlas.draw_text(&mut second, 8, line.top, "AA");
        assert_eq!(second.pixel(16, 4).unwrap(), [255, 255, 255, 255]);
        // A glyph the face does not carry is the fallback advance and no ink.
        let mut blank = Surface::new(64, 64).unwrap();
        blank.fill([0, 0, 0, 255]);
        assert_eq!(atlas.draw_text(&mut blank, 0, 0, "\u{263a}"), 0);
        assert_eq!(blank, {
            let mut untouched = Surface::new(64, 64).unwrap();
            untouched.fill([0, 0, 0, 255]);
            untouched
        });
    }

    #[test]
    fn drawing_off_the_surface_is_clipped_and_never_panics() {
        let atlas = atlas(256, 6);
        let mut surface = Surface::new(8, 8).unwrap();
        let painted = atlas.draw_text(&mut surface, -100, -100, "SpellForce");
        assert_eq!(painted, 0);
        let painted = atlas.draw_text(&mut surface, 4, 4, "SpellForce");
        assert!(painted > 0, "the visible part must still be drawn");
    }

    #[test]
    fn a_straight_span_blends_the_pixels_the_texel_list_blends() {
        // Every alpha class over a varied backdrop, with and without a clip, tracked or not.
        let texels: Vec<[u8; 4]> = (0..4096u32)
            .map(|i| {
                [
                    (i * 7 % 256) as u8,
                    (i * 13 % 256) as u8,
                    (i * 29 % 256) as u8,
                    (i * 53 % 256) as u8,
                ]
            })
            .collect();
        for clip in [None, Some(Rect::new(3, 1, 40, 2))] {
            for x0 in [0u32, 5, 60] {
                let mut list = Surface::new(64, 3).unwrap();
                let mut span = Surface::new(64, 3).unwrap();
                for s in [&mut list, &mut span] {
                    s.fill([20, 90, 160, 200]);
                    s.set_clip(clip);
                }
                let run: Vec<(u32, u32, [u8; 4])> = texels
                    .iter()
                    .take(64)
                    .enumerate()
                    .map(|(i, t)| (x0 + i as u32, 1, *t))
                    .collect();
                let a = list.blend_texels(&run);
                let b = span.blend_straight_span(1, x0, &texels[..64]);
                assert_eq!(a, b, "count at {x0}, clip {clip:?}");
                assert_eq!(list.into_frame().rgba8, span.into_frame().rgba8, "x0 {x0}");
            }
        }
        for x in 0..65_535u32 {
            assert_eq!(super::div255(x), x / 255, "{x}");
        }
    }

    #[test]
    fn a_clipped_replay_leaves_what_a_full_draw_leaves() {
        // Paint a scene in layers, change one layer, and repaint only a zone under a clip: the
        // surface must equal a full repaint of the changed scene.
        let paint = |s: &mut Surface, red: u8| {
            s.fill_rect(Rect::new(0, 0, 20, 20), [10, 20, 30, 255]);
            s.fill_rect(Rect::new(4, 4, 8, 8), [red, 0, 0, 128]);
            s.fill_rect(Rect::new(10, 10, 8, 8), [0, 200, 0, 90]);
        };
        let mut kept = Surface::new(20, 20).unwrap();
        paint(&mut kept, 100);
        let zone = Rect::new(2, 2, 12, 12);
        kept.set_clip(Some(zone));
        kept.clear_rect(zone);
        paint(&mut kept, 250);
        kept.set_clip(None);
        let mut fresh = Surface::new(20, 20).unwrap();
        paint(&mut fresh, 250);
        // The zone was cleared and repainted from the bottom up ...
        assert_eq!(kept.pixel(4, 4), fresh.pixel(4, 4));
        assert_eq!(kept.pixel(11, 11), fresh.pixel(11, 11));
        // ... and nothing outside it moved.
        let mut first = Surface::new(20, 20).unwrap();
        paint(&mut first, 100);
        for y in 0..20 {
            for x in 0..20 {
                if !zone.contains(x, y) {
                    assert_eq!(kept.pixel(x, y), first.pixel(x, y), "({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn tracking_measures_the_draw_before_the_clip() {
        let mut s = Surface::new(40, 40).unwrap();
        s.set_clip(Some(Rect::new(0, 0, 1, 1)));
        s.track(true);
        s.fill_rect(Rect::new(5, 6, 10, 4), [1, 2, 3, 255]);
        assert_eq!(s.touched(), Some(Rect::new(5, 6, 10, 4)));
        assert_eq!(s.pixel(6, 7), Some([0, 0, 0, 0]), "the clip still holds");
    }

    #[test]
    fn the_row_fast_fill_gives_the_pixels_of_the_per_pixel_blend() {
        // residue-r60: an untracked fill runs row by row; tracked it still blends texel by
        // texel (and writes the same pixels inside the clip).
        for colour in [
            [200, 100, 50, 255],
            [22, 17, 10, 238],
            [9, 9, 9, 1],
            [5, 5, 5, 0],
        ] {
            for clip in [
                None,
                Some(Rect::new(3, 4, 9, 7)),
                Some(Rect::new(-5, -5, 20, 20)),
            ] {
                let paint = |track: bool| {
                    let mut s = Surface::new(16, 12).unwrap();
                    s.fill_rect(Rect::new(0, 0, 16, 12), [40, 80, 120, 200]);
                    s.set_clip(clip);
                    s.track(track);
                    s.fill_rect(Rect::new(-2, 2, 30, 6), colour);
                    s
                };
                assert_eq!(
                    paint(false).rgba8(),
                    paint(true).rgba8(),
                    "{colour:?} {clip:?}"
                );
            }
        }
    }

    /// An 8 x 8 raster whose texel `(x, y)` encodes its own coordinates, so a sampled pixel can
    /// be traced back to the cell it came from.
    fn encoded_raster() -> Vec<u8> {
        let mut rgb = Vec::new();
        for y in 0..8u16 {
            for x in 0..8u16 {
                rgb.push(u8::try_from(x * 16).unwrap());
                rgb.push(u8::try_from(y * 16).unwrap());
                rgb.push(0);
            }
        }
        rgb
    }

    fn minimap(side: u16, markers: Vec<MinimapMarker>, labels: Vec<MarkerLabel>) -> Minimap {
        Minimap::new(side, 8, 8, encoded_raster(), markers, labels).unwrap()
    }

    #[test]
    fn a_marker_lands_on_the_raster_texel_of_its_own_cell() {
        // Two readings of "on its cell": the destination pixel lies inside the cell's own
        // destination span at every scale, and when the overview is drawn at the raster's size
        // the texel under that pixel is the cell's texel.
        for (side, rect_side) in [
            (8u16, 8u32),
            (8, 128),
            (32, 128),
            (64, 128),
            (128, 128),
            (512, 128),
            (1024, 160),
        ] {
            let cells = [
                (0u16, 0u16),
                (3, 5),
                (side / 2, side - 1),
                (side - 1, side / 2),
            ];
            let markers = cells
                .iter()
                .map(|(x, y)| MinimapMarker {
                    x: *x,
                    y: *y,
                    label_id: 1048,
                })
                .collect::<Vec<_>>();
            let map = minimap(side, markers.clone(), Vec::new());
            let rect = Rect::new(10, 20, rect_side, rect_side);
            for marker in &markers {
                let (px, py) = map.marker_pixel(marker.x, marker.y, rect).unwrap();
                assert!(
                    rect.contains(px, py),
                    "the marker is inside the map rectangle"
                );
                let column = px - u32::try_from(rect.x).unwrap();
                let row = py - u32::try_from(rect.y).unwrap();
                // The pixel lies inside the cell's destination span on both axes.
                for (cell, pixel) in [(marker.x, column), (marker.y, row)] {
                    let start = u32::from(cell) * rect_side / u32::from(side);
                    let end = (u32::from(cell) + 1) * rect_side / u32::from(side);
                    assert!(
                        start <= pixel && pixel <= end,
                        "side {side}, rect {rect_side}: cell {cell} landed at pixel {pixel} \
                         outside {start}..={end}"
                    );
                }
                // At the raster's own size the drawn texel is the cell's texel.
                if rect_side == 8 {
                    let sampled = map
                        .texel(
                            usize::try_from(column).unwrap(),
                            usize::try_from(row).unwrap(),
                        )
                        .unwrap();
                    assert_eq!(
                        sampled,
                        map.texel_for_cell(marker.x, marker.y).unwrap(),
                        "side {side}: marker {},{} landed on another cell",
                        marker.x,
                        marker.y
                    );
                }
            }
        }
    }

    #[test]
    fn an_off_by_one_marker_lands_on_a_different_cell() {
        // The control: shift every marker one cell and both the destination pixel and the texel
        // under it must move (a raster of one texel per cell, so the two cannot coincide).
        let markers = vec![
            MinimapMarker {
                x: 4,
                y: 4,
                label_id: 1048,
            },
            MinimapMarker {
                x: 5,
                y: 4,
                label_id: 1050,
            },
        ];
        let map = minimap(8, markers, Vec::new());
        let rect = Rect::new(0, 0, 128, 128);
        let (a, _) = map.marker_pixel(4, 4, rect).unwrap();
        let (b, _) = map.marker_pixel(5, 4, rect).unwrap();
        assert_ne!(a, b, "adjacent cells have distinct destination pixels");
        assert_eq!(a, 4 * 128 / 8 + 8);
        assert_eq!(b, 5 * 128 / 8 + 8);
        let texel_a = map
            .texel(usize::try_from(a * 8 / rect.w).unwrap(), 4)
            .unwrap();
        let texel_b = map
            .texel(usize::try_from(b * 8 / rect.w).unwrap(), 4)
            .unwrap();
        assert_ne!(texel_a, texel_b);
        // A cell outside the map's corner is refused, not clipped.
        assert!(map.marker_pixel(8, 0, rect).is_none());
    }

    #[test]
    fn the_minimap_draws_the_raster_and_the_markers_and_reports_the_labels() {
        let labels = vec![
            MarkerLabel {
                id: 1048,
                name: Some("Humans".to_string()),
            },
            MarkerLabel {
                id: 1053,
                name: None,
            },
        ];
        let markers = vec![
            MinimapMarker {
                x: 2,
                y: 3,
                label_id: 1048,
            },
            MinimapMarker {
                x: 6,
                y: 1,
                label_id: 1053,
            },
        ];
        let map = minimap(8, markers, labels);
        let mut surface = Surface::new(160, 160).unwrap();
        let rect = Rect::new(10, 10, 64, 64);
        let report = map.draw(&mut surface, rect);
        assert_eq!(report.markers, 2);
        assert_eq!(report.markers_drawn, 2);
        assert_eq!(report.markers_outside, 0);
        assert_eq!(report.label_ids, vec![1048, 1053]);
        assert_eq!(report.labels_resolved, 1);
        assert_eq!(
            report.legend,
            vec!["Humans (1048)".to_string(), "label (1053)".to_string()]
        );
        assert!(report.label_source.contains("1 of 2"));
        // A texel of the raster is on the surface at the rect's top-left.
        let texel = map.texel(0, 0).unwrap();
        assert_eq!(
            surface.pixel(10, 10).unwrap(),
            [texel[0], texel[1], texel[2], 255]
        );
        // The marker is drawn over its own cell in the label's colour.
        let (px, py) = map.marker_pixel(2, 3, rect).unwrap();
        assert_eq!(surface.pixel(px, py).unwrap(), label_colour(1048));
        // The border is outside the raster.
        assert_eq!(surface.pixel(9, 10).unwrap(), [200, 200, 200, 255]);
    }

    #[test]
    fn an_unknown_lightmap_size_and_a_short_raster_are_refused() {
        assert!(Minimap::new(0, 8, 8, encoded_raster(), Vec::new(), Vec::new()).is_err());
        assert!(Minimap::new(8, 0, 8, encoded_raster(), Vec::new(), Vec::new()).is_err());
        assert!(Minimap::new(8, 8, 8, vec![0; 10], Vec::new(), Vec::new()).is_err());
        assert!(Surface::new(0, 8).is_err());
        assert!(Surface::new(65_536, 65_536).is_err());
    }

    fn request(images: &Path, frames: u64, fps: f64, pace: bool) -> UiRunRequest {
        let atlas = atlas(256, 6);
        let minimap = minimap(
            8,
            vec![MinimapMarker {
                x: 3,
                y: 4,
                label_id: 1048,
            }],
            vec![MarkerLabel {
                id: 1048,
                name: Some("Humans".to_string()),
            }],
        );
        UiRunRequest {
            atlas,
            hud_lines: lines(&["OpenForce HUD", "markers 1"]),
            hud_origin: (8, 6),
            minimap: Some(minimap),
            minimap_rect: Rect::new(40, 40, 64, 64),
            legend_origin: (8, 90),
            panel: None,
            width: 128,
            height: 128,
            fps,
            frames,
            pace,
            capture: Some(UiCaptureRequest {
                image_path: images.join("hud.png"),
                metadata_path: images.join("hud.json"),
            }),
            subject: "synthetic".to_string(),
            tick: 7,
            sim_hash: "0123456789abcdef".to_string(),
            build: "test".to_string(),
            epoch: Instant::now(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-render-hud-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    #[test]
    fn a_paced_run_reports_its_frames_and_writes_the_capture() {
        let dir = scratch("paced");
        let report = run_ui(request(&dir, 4, 30.0, true)).unwrap();
        assert_eq!(report.frames_presented, 4);
        assert!(report.paced);
        assert!(report.glyph_texels > 0);
        assert_eq!(report.minimap.markers_drawn, 1);
        // Wall-clock drift depends on machine load (parallel builds), so it is reported, not
        // asserted here; `refuse_drift` has its own deterministic tests.
        let capture = report.capture.expect("the capture was asked for");
        assert!(capture.image_path.is_file());
        assert!(capture.metadata_path.is_file());
        let text = std::fs::read_to_string(&capture.metadata_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.get("schema").and_then(|v| v.as_str()),
            Some(UI_CAPTURE_SCHEMA)
        );
        assert_eq!(
            value.pointer("/metrics/line_step").and_then(|v| v.as_u64()),
            Some(15)
        );
        assert_eq!(
            value
                .pointer("/minimap/markers_drawn")
                .and_then(|v| v.as_u64()),
            Some(1)
        );
        assert!(value
            .get("not_in_slice")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panel_is_drawn_into_the_frame_and_written_to_the_sidecar() {
        use crate::panel::{Panel, PanelRow, PANEL_PAD};
        let dir = scratch("panel");
        let mut req = request(&dir, 2, 30.0, true);
        let rows = (0..7)
            .map(|index| {
                PanelRow::new(format!("machine_{index}"), index.to_string(), "2 st  3 tr")
                    .with_unlabelled_fields(3)
            })
            .collect::<Vec<_>>();
        let panel = Panel::new("machines", rows).with_unlabelled_reason("the entry words are raw");
        // Room for two rows: the title, two rows and the footer at the synthetic 15 px step.
        req.panel = Some(PanelRequest {
            panel,
            rect: Rect::new(4, 20, 116, (2 * 15 + 2 * PANEL_PAD + 30) as u32),
            page: 1,
        });
        let report = run_ui(req).unwrap();
        let layout = report.panel.as_ref().expect("the frame drew a panel");
        assert_eq!(layout.page, 1);
        assert_eq!(layout.page_count, 4);
        assert_eq!((layout.first_row, layout.last_row), (2, 4));
        // Two rows of three raw fields each: what this page shows raw.
        assert_eq!(layout.unlabelled_fields, 6);
        assert_eq!(layout.step, 15);
        // Every row of this page sits one measured step apart, under the title.
        for (slot, line) in layout.rows.iter().enumerate() {
            assert_eq!(line.top, 20 + PANEL_PAD + 15 * (slot as i32 + 1));
            assert!(line.text.starts_with("machine_"));
        }
        let capture = report.capture.expect("the capture was asked for");
        let text = std::fs::read_to_string(&capture.metadata_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.pointer("/panel/page").and_then(|v| v.as_u64()),
            Some(1)
        );
        assert_eq!(
            value
                .pointer("/panel/unlabelled_fields")
                .and_then(|v| v.as_u64()),
            Some(6)
        );
        assert_eq!(
            value
                .pointer("/panel/unlabelled_reason")
                .and_then(|v| v.as_str()),
            Some("the entry words are raw")
        );
        // The minimap block is still written (this request draws the synthetic 8 x 8 raster).
        assert_eq!(
            value.pointer("/minimap/side").and_then(|v| v.as_u64()),
            Some(8)
        );
        // The control: the same frame without the panel draws no panel rows.
        let mut without = request(&dir, 2, 30.0, true);
        without.capture = None;
        assert!(run_ui(without).unwrap().panel.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_without_a_minimap_draws_the_hud_and_reports_the_empty_minimap() {
        let dir = scratch("nohudmap");
        let mut req = request(&dir, 1, 30.0, true);
        req.minimap = None;
        let report = run_ui(req).unwrap();
        assert_eq!(report.minimap.side, 0);
        assert_eq!(report.minimap.markers, 0);
        assert!(report.glyph_texels > 0, "the HUD text is still drawn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unpaced_run_is_short_and_the_tolerance_refuses_it() {
        // The teeth on the refusal: a run that presents its frames without waiting is behind the
        // cadence by the whole stream, and that is a named refusal - not a passing report.
        let dir = scratch("short");
        let report = run_ui(request(&dir, 5, 2.0, false)).unwrap();
        assert_eq!(report.frames_presented, 5);
        assert!(!report.paced);
        assert!(report.drift_seconds < -report.tolerance_seconds);
        let failure = refuse_drift(&report, report.tolerance_seconds).expect_err("short run");
        assert!(failure.to_string().contains("short"), "{failure}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_run_refuses_impossible_requests() {
        let dir = scratch("bad");
        assert!(run_ui(request(&dir, 0, 30.0, true)).is_err());
        assert!(run_ui(request(&dir, 2, 0.0, true)).is_err());
        assert!(run_ui(request(&dir, 2, f64::NAN, true)).is_err());
        let mut too_many = request(&dir, 2, 30.0, true);
        too_many.hud_lines = vec!["x".to_string(); MAX_HUD_LINES + 1];
        assert!(run_ui(too_many).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_brightened_pixel_stays_inside_its_alpha() {
        let mut surface = Surface::new(2, 1).unwrap();
        surface.fill([0, 0, 0, 0]);
        assert!(surface.blend_premultiplied(0, 0, [100, 20, 0, 120]));
        assert!(surface.blend_premultiplied(1, 0, [255, 255, 255, 255]));
        surface.brighten(10);
        // 10 % light (integer division), and no channel above its alpha: 110 stays 110, 20 -> 22,
        // 120 is the cap.
        assert_eq!(surface.pixel(0, 0), Some([110, 22, 0, 120]));
        assert_eq!(surface.pixel(1, 0), Some([255, 255, 255, 255]));
        // Clipped: the pixel outside the clip is untouched.
        surface.set_clip(Some(Rect::new(1, 0, 1, 1)));
        surface.brighten(50);
        assert_eq!(surface.pixel(0, 0), Some([110, 22, 0, 120]));
    }

    #[test]
    fn the_capture_surface_is_the_drawn_frame_not_a_blank_one() {
        let atlas = atlas(256, 6);
        let mut surface = Surface::new(64, 64).unwrap();
        surface.fill([16, 20, 24, 255]);
        let layout = hud_layout(atlas.table(), &lines(&["HUD"]), (4, 4));
        let painted = atlas.draw_text(&mut surface, 4, layout.lines[0].top, "HUD");
        assert!(painted > 0);
        let frame = surface.clone().into_frame();
        assert_eq!(frame.rgba8.len(), 64 * 64 * 4);
        // The negative control: an untouched surface has no white texel.
        let mut blank = Surface::new(64, 64).unwrap();
        blank.fill([16, 20, 24, 255]);
        let blank_frame = blank.into_frame();
        assert_ne!(frame, blank_frame);
    }

    /// perf23: a premultiplied row laid over by [`Surface::blend_premultiplied_span`] paints the
    /// pixels of one [`Surface::blend_premultiplied`] per texel - every alpha class, with and
    /// without a clip cutting the row's ends (`AlphaMask::paint` lays the masked cut-outs over
    /// this way).
    #[test]
    fn a_premultiplied_span_paints_the_same_pixels_as_per_texel_blends() {
        let texels: Vec<[u8; 4]> = (0..24)
            .map(|i| match i % 5 {
                0 => [0, 0, 0, 0],
                1 => [10, 20, 30, 255],
                2 => [200, 100, 50, 128],
                3 => [0, 255, 7, 1],
                _ => [90, 90, 90, 200],
            })
            .collect();
        for clip in [
            None,
            Some(Rect::new(4, 1, 9, 1)),
            Some(Rect::new(-3, 0, 8, 4)),
            Some(Rect::new(14, 1, 6, 1)),
        ] {
            let mut one = Surface::new(16, 3).unwrap();
            let mut row = Surface::new(16, 3).unwrap();
            one.fill([40, 60, 80, 255]);
            row.fill([40, 60, 80, 255]);
            one.set_clip(clip);
            row.set_clip(clip);
            let mut written_one = 0;
            for (i, texel) in texels.iter().enumerate() {
                if one.blend_premultiplied(2 + i as u32, 1, *texel) {
                    written_one += 1;
                }
            }
            let written_row = row.blend_premultiplied_span(1, 2, &texels);
            assert_eq!(one.rgba8(), row.rgba8(), "clip {clip:?}: the pixels");
            assert_eq!(
                written_one, written_row,
                "clip {clip:?}: the blended texels"
            );
        }
    }
}
