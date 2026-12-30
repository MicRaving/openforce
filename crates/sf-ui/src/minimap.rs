// SPDX-License-Identifier: GPL-3.0-or-later
//! The minimap of the in-game HUD (`CUiMinimap`, UI-01-33, FOG-01).
//!
//! # Exact (read from the executable)
//!
//! * The raster (`0x00B0A0C0`): per cell, the colour of the map's overview chunk (`0x35`, 16-bit
//!   5-5-5 pixels; where the map has none, or the pixel is 0, the colour is `(0, 0, 100)`), then
//!   water cells (cell flag `0x40`) get `r, g / 1.4` and `b = 150`, then a relief term is added
//!   to all three channels: `((h - h(x, y+1)) + (h - h(x-1, y))) / 4` clamped to +-128 (`h` the
//!   raw height, 0 outside the map), and the sums are clamped to 0..255.
//! * The window (`0x00A2FFB0`): the minimap shows the square that bounds the *playable* cells (a
//!   cell whose tile byte is non-zero, inside `1..side-1`), with `side / 20` cells of margin:
//!   `S = max(width, height) + side / 20` and the window is centred on the bounds.
//! * Orientation and pixel to cell (`0x00A2E690`): **y is flipped**. The pixel row counts from
//!   the control's bottom: `cell_y = (v0 + (bottom - py) / h * (v1 - v0)) * side`, so cell row 0
//!   is at the bottom and north is up; x is not flipped.
//! * Time of day (`0x00A2B9D0`): a veil of the colour `0xFF00000A` over the map with alpha
//!   `(1 - b) * 255`, where `b = clamp(1 - 2 |0.5 - day|, 0.4, 1)` and `day` the day fraction
//!   (0 = midnight).
//! * The fog: the map quad is drawn through the world's fog texture (`0x007B66A0`, the
//!   `CDrwUnexplored` planes of FOG-01). Unexplored cells are black.
//! * The view mark (`0x00A2F530`, `0x00A2B9D0`): two quads, drawn north-up whatever the camera's
//!   yaw; see [`MinimapView::view_mark`].
//! * The dots (`0x00A2CC60`, `0x00A2D000`, `0x00A2DAF0`, `0x00A2DD20`): see [`dot_colour`] and
//!   the palette constants below (read from the colour table at `0x00C0A0F8`).
//!
//! # Draft
//!
//! * Explored but unseen cells are drawn as lit as seen ones: the shader of `0x007B66A0` is not
//!   read, but the owner's start screenshot shows the script's revealed patches (explored, not
//!   in sight) at full colour, not at the 3-D view's `0x3F / 0xFF`.
//! * Maps without an overview chunk take the colour of the tile's ground texture (the caller
//!   passes them); the original's source for these is unread.
//! * The fog's three-cell soft rim is not modelled (FOG-01).
//! * The quads' opacities (0.7 outer, 0.8 inner) are the stray floats the draw call carries.

use sf_render::hud::{Rect, Surface};
use sf_view::{Cell, FogState, FogView};

/// The time-of-day veil's colour (`0xFF00000A`, `0x00A2FAC0`).
const VEIL: [u32; 3] = [0, 0, 10];

/// World units per map cell (`0x00A2E640` divides by 1.4).
pub const CELL_WORLD: f32 = 1.4;
/// How far the view mark reaches, in world units (`0x00A2B9D0` adds 18 to the camera's x).
pub const MARK_REACH_WORLD: f32 = 18.0;
/// The smallest size of the view mark, as a fraction of the map rectangle.
pub const MARK_MIN_SIZE: f32 = 0.05;
/// The far edge lies this many sizes ahead of the centre (`0x00A2F530`).
const MARK_FAR_STRETCH: f32 = 1.5;
/// The inner quad's size relative to the outer one.
const MARK_INNER: f32 = 0.8;
/// The outer and inner quad's opacity.
const MARK_OPACITY: [f32; 2] = [0.7, 0.8];
/// The vertex colours of a mark quad: the two near corners, the two far corners (RGBA).
const MARK_COLOURS: [[f32; 4]; 4] = [
    [1.0, 1.0, 1.0, 0.7],
    [1.0, 1.0, 1.0, 0.7],
    [0.5, 0.5, 0.5, 0.4],
    [0.5, 0.5, 0.5, 0.4],
];

// The colour table `0x00C0A0F8` (index `0x134..=0x13B`) and palette entries 0 and 2, as RGB.
/// Own avatar, hero and the other figure kinds 9 to 12 (`0x134`).
pub const DOT_OWN_HERO: [u8; 3] = [0x00, 0xFE, 0x20];
/// A hostile figure or building (`0x135`).
pub const DOT_HOSTILE: [u8; 3] = [0xFF, 0x53, 0x00];
/// A friendly or neutral figure or building (`0x136`).
pub const DOT_OTHER: [u8; 3] = [0x63, 0xC6, 0xFF];
/// A portal (`0x139`).
pub const DOT_PORTAL: [u8; 3] = [0xF7, 0xDD, 0x92];
/// A bindstone or monument (`0x13A`).
pub const DOT_MONUMENT: [u8; 3] = [0xFF, 0xC6, 0x00];
/// Everything when the viewer has no player (`0x13B`).
pub const DOT_NO_PLAYER: [u8; 3] = [0xCD, 0xCD, 0xD9];
/// The player's other figures and buildings: `(0, 0.6, 0)` in the draw call's floats.
pub const DOT_OWN: [u8; 3] = [0, 153, 0];
/// A figure with the main-quest dialog mark (flag `0x800000`, `IS_IMPORTANT_DIALOG`; the draw
/// call reads it at record +0x16): the draw call gets 255 for every channel.
pub const DOT_TALKING: [u8; 3] = [255, 255, 255];
/// A building of a side the player has no relation to (palette entry 0).
pub const DOT_UNRELATED: [u8; 3] = [255, 255, 255];
/// The outline under every dot (palette entry 2).
pub const DOT_OUTLINE: [u8; 3] = [0, 0, 0];

/// The colour of a cell the overview does not colour.
pub const DEFAULT_COLOUR: [u8; 3] = [0, 0, 100];

/// What the raster is built from; every slice has `side * side` entries, row `y`, column `x`.
pub struct MinimapInputs<'a> {
    pub side: u16,
    /// The overview colour per cell, or `None` for the default.
    pub colour: Option<&'a [[u8; 3]]>,
    pub heights: &'a [u16],
    pub water: &'a [bool],
    /// A cell with a tile (non-zero tile byte).
    pub playable: &'a [bool],
}

/// The minimap's picture and window.
#[derive(Clone, Debug)]
pub struct MinimapView {
    side: u16,
    raster: Vec<[u8; 3]>,
    /// `(u0, v0, u1, v1)`: the shown part of the map as fractions of the side.
    window: (f32, f32, f32, f32),
    /// The map's portals, by cell (static dots).
    portals: Vec<(u16, u16)>,
}

/// The window of a map (`0x00A2FFB0`): `(u0, v0, u1, v1)`.
pub fn window_of(side: u16, playable: &[bool]) -> (f32, f32, f32, f32) {
    let s = i32::from(side);
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, 0i32, i32::MAX, 0i32);
    for y in 1..s - 1 {
        for x in 1..s - 1 {
            let on = playable
                .get(usize::try_from(y * s + x).unwrap_or(usize::MAX))
                .copied()
                .unwrap_or(false);
            if on {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x > max_x || min_y > max_y {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let margin = s / 20;
    let size = (margin - min_x + max_x).max(margin - min_y + max_y);
    let sum_x = min_x + max_x;
    let sum_y = min_y + max_y;
    let f = s as f32;
    (
        ((sum_x - size) / 2) as f32 / f,
        ((sum_y - size) / 2) as f32 / f,
        ((sum_x + size) / 2) as f32 / f,
        ((sum_y + size) / 2) as f32 / f,
    )
}

impl MinimapView {
    /// Build the raster and the window.
    pub fn build(inputs: &MinimapInputs<'_>) -> Option<Self> {
        let side = inputs.side;
        let n = usize::from(side);
        if n == 0 || inputs.heights.len() != n * n || inputs.water.len() != n * n {
            return None;
        }
        let height_at = |x: i64, y: i64| -> f32 {
            if x < 0 || y < 0 || x >= i64::from(side) || y >= i64::from(side) {
                return 0.0;
            }
            inputs
                .heights
                .get(usize::try_from(y).unwrap_or(0) * n + usize::try_from(x).unwrap_or(0))
                .copied()
                .map_or(0.0, f32::from)
        };
        let mut raster = Vec::with_capacity(n * n);
        for y in 0..n {
            for x in 0..n {
                let i = y * n + x;
                let mut c = inputs
                    .colour
                    .and_then(|c| c.get(i).copied())
                    .map(|c| [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])])
                    .unwrap_or([0.0, 0.0, 100.0]);
                if inputs.water.get(i).copied().unwrap_or(false) {
                    c = [c[0] / 1.4, c[1] / 1.4, 150.0];
                }
                let (xi, yi) = (x as i64, y as i64);
                let h = height_at(xi, yi);
                let relief = (((h - height_at(xi, yi + 1)) + (h - height_at(xi - 1, yi))) * 0.25)
                    .clamp(-128.0, 128.0);
                raster.push([
                    (c[0] + relief).clamp(0.0, 255.0) as u8,
                    (c[1] + relief).clamp(0.0, 255.0) as u8,
                    (c[2] + relief).clamp(0.0, 255.0) as u8,
                ]);
            }
        }
        Some(Self {
            side,
            raster,
            window: window_of(side, inputs.playable),
            portals: Vec::new(),
        })
    }

    /// Give the map its portals, which the minimap marks (`0x00A2DD20`).
    pub fn set_portals(&mut self, portals: Vec<(u16, u16)>) {
        self.portals = portals;
    }

    pub fn portals(&self) -> &[(u16, u16)] {
        &self.portals
    }

    pub fn side(&self) -> u16 {
        self.side
    }

    pub fn window(&self) -> (f32, f32, f32, f32) {
        self.window
    }

    /// The map position (in cells, fractional) under a point of a rectangle, `fx`/`fy` in 0..1
    /// from the rectangle's left and *top*. y is flipped (`0x00A2E690`).
    pub fn cell_at_fraction(&self, fx: f32, fy: f32) -> (f32, f32) {
        let (u0, v0, u1, v1) = self.window;
        let s = f32::from(self.side);
        ((u0 + fx * (u1 - u0)) * s, (v0 + (1.0 - fy) * (v1 - v0)) * s)
    }

    /// The cell under a pixel of `rect` (the minimap's rectangle in the same pixels), or `None`
    /// outside the rectangle or the map.
    pub fn cell_at(&self, rect: (i32, i32, u32, u32), px: i32, py: i32) -> Option<(u16, u16)> {
        let (x, y, w, h) = rect;
        if px < x || py < y || px >= x + w as i32 || py >= y + h as i32 {
            return None;
        }
        let fx = (px - x) as f32 / w as f32;
        let fy = (py - y) as f32 / h as f32;
        let (cx, cy) = self.cell_at_fraction(fx, fy);
        if cx < 0.0 || cy < 0.0 || cx >= f32::from(self.side) || cy >= f32::from(self.side) {
            return None;
        }
        Some((cx as u16, cy as u16))
    }

    /// The pixel of a cell centre in `rect` (inverse of [`Self::cell_at`]), fractional.
    pub fn pixel_of(&self, rect: (f32, f32, f32, f32), cx: f32, cy: f32) -> (f32, f32) {
        let (u0, v0, u1, v1) = self.window;
        let s = f32::from(self.side);
        let fx = ((cx + 0.5) / s - u0) / (u1 - u0);
        let fy = 1.0 - ((cy + 0.5) / s - v0) / (v1 - v0);
        (rect.0 + fx * rect.2, rect.1 + fy * rect.3)
    }

    /// Draw the map into `rect` (surface pixels). `fog` darkens what the player has not seen;
    /// `brightness` is the time-of-day factor ([`day_brightness`]).
    pub fn draw(
        &self,
        surface: &mut Surface,
        rect: Rect,
        fog: Option<&dyn FogView>,
        brightness: f32,
    ) {
        let n = usize::from(self.side);
        let veil = ((1.0 - brightness.clamp(0.0, 1.0)) * 255.0) as u32;
        // Only the part inside the surface's clip is worked out.
        let (rows, cols) = crate::skin::clipped_ranges(
            surface.draw_bounds(),
            (rect.x, rect.y),
            (
                i32::try_from(rect.w).unwrap_or(0),
                i32::try_from(rect.h).unwrap_or(0),
            ),
        );
        let side = f32::from(self.side);
        // The map position is separable: a column fixes the cell's x, a row its y. A cell's
        // colour is worked out once per row of cells and shared by the pixels over it.
        let cell_x: Vec<Option<usize>> = cols
            .clone()
            .map(|col| {
                let fx = (col as f32 + 0.5) / rect.w as f32;
                let cx = self.cell_at_fraction(fx, 0.0).0;
                (cx >= 0.0 && cx < side).then_some(cx as usize)
            })
            .collect();
        let colour_of = |x: usize, y: usize| {
            let mut rgb = self.raster.get(y * n + x).copied().unwrap_or([0; 3]);
            lit(
                &mut rgb,
                fog.map(|f| f.state(Cell::new(x as u16, y as u16))),
                veil,
            );
            rgb
        };
        let mut shown: (Option<Option<usize>>, Vec<[u8; 3]>) = (None, Vec::new());
        for row in rows {
            let row = u32::try_from(row).unwrap_or(0);
            let fy = (row as f32 + 0.5) / rect.h as f32;
            let cy = self.cell_at_fraction(0.0, fy).1;
            let cell_y = (cy >= 0.0 && cy < side).then_some(cy as usize);
            if shown.0 != Some(cell_y) {
                shown.1.clear();
                shown.1.extend(cell_x.iter().map(|x| match (x, cell_y) {
                    (Some(x), Some(y)) => colour_of(*x, y),
                    _ => [0u8; 3],
                }));
                shown.0 = Some(cell_y);
            }
            for (col, rgb) in cols.clone().zip(shown.1.iter()) {
                let col = u32::try_from(col).unwrap_or(0);
                let (Ok(px), Ok(py)) = (
                    u32::try_from(i64::from(rect.x) + i64::from(col)),
                    u32::try_from(i64::from(rect.y) + i64::from(row)),
                ) else {
                    continue;
                };
                surface.blend(px, py, [rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }
}

/// Where the camera looks and which way, as the minimap's view mark needs it. Whole numbers so
/// the HUD can tell when it changed (position in 1/16 cells, direction in 1/2048).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CameraMark {
    x: i32,
    y: i32,
    forward: [i16; 3],
}

impl CameraMark {
    /// The camera's target in (fractional) cells and its forward direction in game space
    /// (x east, y north, z up).
    pub fn new(cell: (f32, f32), forward: [f32; 3]) -> Self {
        let pos = |v: f32| (v * 16.0).round().clamp(-1.0e6, 1.0e6) as i32;
        let dir = |v: f32| (v * 2048.0).round().clamp(-2048.0, 2048.0) as i16;
        CameraMark {
            x: pos(cell.0),
            y: pos(cell.1),
            forward: forward.map(dir),
        }
    }

    /// A camera over `cell` looking north and down at 45 degrees.
    pub fn north_at(x: u16, y: u16) -> Self {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        CameraMark::new((f32::from(x), f32::from(y)), [0.0, h, -h])
    }

    pub fn cell(&self) -> (f32, f32) {
        (self.x as f32 / 16.0, self.y as f32 / 16.0)
    }

    pub fn forward(&self) -> [f32; 3] {
        self.forward.map(|v| f32::from(v) / 2048.0)
    }
}

/// One quad of the view mark, in fractions of the map rectangle (x from the left, y from the
/// top): the near corners, then the far corners, with their RGBA colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkQuad {
    pub corners: [(f32, f32); 4],
    pub colours: [[f32; 4]; 4],
    pub opacity: f32,
}

impl MarkQuad {
    /// The colour and alpha at a point (rectangle fractions), or `None` outside the quad. The
    /// quad is a trapezoid whose near and far edges are parallel; the colour runs linearly from
    /// the near edge to the far one. This is the reference arithmetic; a draw uses
    /// [`MarkQuad::geometry`], which is the same values taken once.
    pub fn sample(&self, fx: f32, fy: f32) -> Option<[f32; 4]> {
        let [n0, n1, f0, f1] = self.corners;
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let (near, far) = (mid(n0, n1), mid(f0, f1));
        let axis = (far.0 - near.0, far.1 - near.1);
        let len2 = axis.0 * axis.0 + axis.1 * axis.1;
        if len2 <= 0.0 {
            return None;
        }
        let rel = (fx - near.0, fy - near.1);
        let t = (rel.0 * axis.0 + rel.1 * axis.1) / len2;
        if !(0.0..=1.0).contains(&t) {
            return None;
        }
        // Half widths at the near and far edge, and the offset across the axis.
        let half =
            |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * 0.5;
        let width = half(n0, n1) + (half(f0, f1) - half(n0, n1)) * t;
        let across = (rel.0 * axis.1 - rel.1 * axis.0).abs() / len2.sqrt();
        if across > width {
            return None;
        }
        let [c0, c1, c2, c3] = self.colours;
        let mut out = [0.0; 4];
        for (o, ((a, b), (c, d))) in out.iter_mut().zip(c0.iter().zip(c1).zip(c2.iter().zip(c3))) {
            let (near_c, far_c) = ((a + b) * 0.5, (c + d) * 0.5);
            *o = near_c + (far_c - near_c) * t;
        }
        Some(out)
    }

    /// The quad's constants for a whole draw ([`MarkQuad::sample`] works them out per point):
    /// the view mark is rasterised over the minimap's quad every frame, so the near and far
    /// midpoints, the axis, its length and the edge widths are taken once (PERF-01). `None` for
    /// a degenerate quad, which has no inside.
    fn geometry(&self) -> Option<MarkGeometry> {
        let [n0, n1, f0, f1] = self.corners;
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let (near, far) = (mid(n0, n1), mid(f0, f1));
        let axis = (far.0 - near.0, far.1 - near.1);
        let len2 = axis.0 * axis.0 + axis.1 * axis.1;
        if len2 <= 0.0 {
            return None;
        }
        // Half widths at the near and far edge, and the offset across the axis.
        let half =
            |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * 0.5;
        let [c0, c1, c2, c3] = self.colours;
        let channel = |i: usize| {
            let at = |c: [f32; 4]| c.get(i).copied().unwrap_or(0.0);
            ((at(c0) + at(c1)) * 0.5, (at(c2) + at(c3)) * 0.5)
        };
        let colour = std::array::from_fn(channel);
        Some(MarkGeometry {
            near,
            axis,
            len2,
            root: len2.sqrt(),
            half_near: half(n0, n1),
            half_far: half(f0, f1),
            colour,
        })
    }
}

/// A [`MarkQuad`]'s constants, worked out once for a draw (see [`MarkQuad::geometry`]).
struct MarkGeometry {
    near: (f32, f32),
    axis: (f32, f32),
    len2: f32,
    root: f32,
    half_near: f32,
    half_far: f32,
    /// Each channel's colour at the near and at the far edge.
    colour: [(f32, f32); 4],
}

impl MarkGeometry {
    /// [`MarkQuad::sample`] with the quad's constants already worked out: the same values in the
    /// same order, so the same colour at every point.
    fn sample(&self, fx: f32, fy: f32) -> Option<[f32; 4]> {
        let rel = (fx - self.near.0, fy - self.near.1);
        let t = (rel.0 * self.axis.0 + rel.1 * self.axis.1) / self.len2;
        if !(0.0..=1.0).contains(&t) {
            return None;
        }
        let width = self.half_near + (self.half_far - self.half_near) * t;
        let across = (rel.0 * self.axis.1 - rel.1 * self.axis.0).abs() / self.root;
        if across > width {
            return None;
        }
        let mut out = [0.0; 4];
        for (o, (near_c, far_c)) in out.iter_mut().zip(self.colour.iter()) {
            *o = near_c + (far_c - near_c) * t;
        }
        Some(out)
    }
}

impl MinimapView {
    /// The size of the view mark as a fraction of the rectangle: the camera's reach (18 world
    /// units) over the window's width in cells, at least [`MARK_MIN_SIZE`] (`0x00A2B9D0`).
    pub fn mark_size(&self) -> f32 {
        let (u0, _, u1, _) = self.window;
        let cells = ((u1 - u0) * f32::from(self.side)).max(1.0);
        (MARK_REACH_WORLD / CELL_WORLD / cells).max(MARK_MIN_SIZE)
    }

    /// The point of a map position (fractional cells) in fractions of the rectangle, no half
    /// cell added (the engine's dot and mark transform `0x00A2E500`).
    pub fn fraction_of(&self, cx: f32, cy: f32) -> (f32, f32) {
        let (u0, v0, u1, v1) = self.window;
        let s = f32::from(self.side);
        ((cx / s - u0) / (u1 - u0), 1.0 - (cy / s - v0) / (v1 - v0))
    }

    /// The camera's view mark (`0x00A2F530`): an outer quad and an inner one at 0.8 the size,
    /// both centred on the camera's target and turned to its heading (north is up on the map
    /// and the mark turns with the camera). The near edge lies `size * (1 - p)` behind the
    /// target and the far edge `1.5 * size * (1 + p)` ahead, with half widths of the same two
    /// factors, where `p = 1 - |forward z|`: a camera looking more steeply down gives a
    /// squarer mark. `None` when the camera looks straight down (no heading).
    pub fn view_mark(&self, mark: CameraMark) -> Option<[MarkQuad; 2]> {
        let (cx, cy) = mark.cell();
        let [fx, fy, fz] = mark.forward();
        let len = (fx * fx + fy * fy).sqrt();
        if len <= 1.0e-4 {
            return None;
        }
        // The heading on the screen: y grows downwards, north is up.
        let f = (fx / len, -fy / len);
        let perp = (-f.1, f.0);
        let c = self.fraction_of(cx, cy);
        let steep = 1.0 - fz.abs().min(1.0);
        let base = self.mark_size();
        let quad = |k: f32, opacity: f32| {
            let size = base * k;
            let near = size * (1.0 - steep);
            let far = size * (1.0 + steep);
            let at = |side: f32, w: f32, ahead: f32| {
                (
                    c.0 + w * side * perp.0 + ahead * f.0,
                    c.1 + w * side * perp.1 + ahead * f.1,
                )
            };
            MarkQuad {
                corners: [
                    at(1.0, near, -near),
                    at(-1.0, near, -near),
                    at(1.0, far, MARK_FAR_STRETCH * far),
                    at(-1.0, far, MARK_FAR_STRETCH * far),
                ],
                colours: MARK_COLOURS,
                opacity,
            }
        };
        Some([
            quad(1.0, MARK_OPACITY[0]),
            quad(MARK_INNER, MARK_OPACITY[1]),
        ])
    }

    /// The box both quads of the view mark cover inside `rect`, their two boxes' union
    /// ([`MinimapView::mark_box`]). `rect` is the rectangle the mark is drawn in
    /// ([`MinimapView::draw_mark_quad`]); a zone repaint that only moves the view mark is clipped
    /// to this box's old and new union (perf-r48), so it must be measured in the drawing
    /// rectangle, not in the (grown) zone a repaint is clipped to.
    pub fn view_mark_box(&self, rect: Rect, mark: CameraMark) -> Option<Rect> {
        let quads = self.view_mark(mark)?;
        let mut out = self.mark_box(rect, &quads[0])?;
        if let Some(inner) = self.mark_box(rect, &quads[1]) {
            let x0 = out.x.min(inner.x);
            let y0 = out.y.min(inner.y);
            let x1 = (out.x + i32::try_from(out.w).unwrap_or(i32::MAX))
                .max(inner.x + i32::try_from(inner.w).unwrap_or(i32::MAX));
            let y1 = (out.y + i32::try_from(out.h).unwrap_or(i32::MAX))
                .max(inner.y + i32::try_from(inner.h).unwrap_or(i32::MAX));
            out = Rect::new(
                x0,
                y0,
                u32::try_from(x1 - x0).unwrap_or(0),
                u32::try_from(y1 - y0).unwrap_or(0),
            );
        }
        Some(out)
    }

    /// The pixels [`MinimapView::draw_mark_quad`] touches inside `rect`: the quad's corners'
    /// bounding box, floored/ceiled and cut to the rectangle exactly as the draw does (perf-r48:
    /// a zone repaint that only moves the view mark is clipped to this box's old and new union).
    pub fn mark_box(&self, rect: Rect, quad: &MarkQuad) -> Option<Rect> {
        let (w, h) = (rect.w as f32, rect.h as f32);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let (mut x0, mut x1) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
        for c in &quad.corners {
            x0 = x0.min(c.0);
            x1 = x1.max(c.0);
            y0 = y0.min(c.1);
            y1 = y1.max(c.1);
        }
        if !(x0.is_finite() && x1.is_finite() && y0.is_finite() && y1.is_finite()) {
            return None;
        }
        let (col_lo, col_hi) = ((x0 * w).floor() as i32, (x1 * w).ceil() as i32);
        let (row_lo, row_hi) = ((y0 * h).floor() as i32, (y1 * h).ceil() as i32);
        let (rw, rh) = (rect.w as i32, rect.h as i32);
        let (col_lo, col_hi) = (col_lo.clamp(0, rw), col_hi.clamp(0, rw));
        let (row_lo, row_hi) = (row_lo.clamp(0, rh), row_hi.clamp(0, rh));
        if col_hi <= col_lo || row_hi <= row_lo {
            return None;
        }
        Some(Rect::new(
            rect.x + col_lo,
            rect.y + row_lo,
            (col_hi - col_lo) as u32,
            (row_hi - row_lo) as u32,
        ))
    }

    /// Draw one quad of the view mark into `rect` (blended, clipped to the rectangle and the
    /// surface's clip).
    pub fn draw_mark_quad(&self, surface: &mut Surface, rect: Rect, quad: &MarkQuad) {
        // The quad's constants once per draw, not per pixel (PERF-01: the mark is rasterised
        // over the minimap's quad every frame).
        let Some(geometry) = quad.geometry() else {
            return;
        };
        let (rows, cols) = crate::skin::clipped_ranges(
            surface.draw_bounds(),
            (rect.x, rect.y),
            (
                i32::try_from(rect.w).unwrap_or(0),
                i32::try_from(rect.h).unwrap_or(0),
            ),
        );
        // Only the pixels in the quad's bounding box are tested.
        let (mut x0, mut x1) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
        for c in &quad.corners {
            x0 = x0.min(c.0);
            x1 = x1.max(c.0);
            y0 = y0.min(c.1);
            y1 = y1.max(c.1);
        }
        let (w, h) = (rect.w as f32, rect.h as f32);
        let col_lo = ((x0 * w).floor() as i32).max(cols.start);
        let col_hi = ((x1 * w).ceil() as i32).min(cols.end);
        let row_lo = ((y0 * h).floor() as i32).max(rows.start);
        let row_hi = ((y1 * h).ceil() as i32).min(rows.end);
        for row in row_lo..row_hi {
            for col in col_lo..col_hi {
                let fx = (col as f32 + 0.5) / w;
                let fy = (row as f32 + 0.5) / h;
                let Some(c) = geometry.sample(fx, fy) else {
                    continue;
                };
                let (Ok(px), Ok(py)) = (
                    u32::try_from(i64::from(rect.x) + i64::from(col)),
                    u32::try_from(i64::from(rect.y) + i64::from(row)),
                ) else {
                    continue;
                };
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                surface.blend(
                    px,
                    py,
                    [
                        byte(c[0]),
                        byte(c[1]),
                        byte(c[2]),
                        byte(c[3] * quad.opacity),
                    ],
                );
            }
        }
    }
}

/// The colour of a figure's or building's dot (`0x00A2D000`, `0x00A2CC60`).
///
/// `own` is the player's; `standing` how the player regards it; `hero_kind` a figure of kind 9 to
/// 12 (the avatar, a hero or an ordinary unit-table figure) and `talking` the main-quest dialog
/// mark `0x800000` (`IS_IMPORTANT_DIALOG`; the engine reads no other bit here).
/// The player's own figures are dark green except the kinds 9 to 12; a hostile one is
/// orange-red, a friendly or neutral one light blue (white with the main-quest mark).
pub fn dot_colour(
    own: bool,
    standing: sf_view::Standing,
    hero_kind: bool,
    talking: bool,
) -> [u8; 3] {
    use sf_view::Standing;
    if own {
        return if hero_kind { DOT_OWN_HERO } else { DOT_OWN };
    }
    match standing {
        Standing::Hostile => DOT_HOSTILE,
        _ if talking => DOT_TALKING,
        _ => DOT_OTHER,
    }
}

/// Light a cell's colour by its fog state, then lay the time-of-day veil over it.
fn lit(rgb: &mut [u8; 3], state: Option<FogState>, veil: u32) {
    let (num, den) = match state {
        Some(FogState::Unexplored) => (0, 1),
        _ => (1, 1),
    };
    for (channel, v) in rgb.iter_mut().zip(VEIL) {
        let lit = u32::from(*channel) * num / den;
        *channel = ((lit * (255 - veil) + v * veil) / 255) as u8;
    }
}

/// The time-of-day brightness of the minimap (`0x00A2B9D0`): 1 at noon, 0.4 at night.
/// `day` is the day fraction in 0..1 (0 = midnight).
pub fn day_brightness(day: f32) -> f32 {
    (1.0 - 2.0 * (0.5 - day).abs()).clamp(0.4, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(side: u16) -> MinimapView {
        let n = usize::from(side);
        MinimapView::build(&MinimapInputs {
            side,
            colour: None,
            heights: &vec![0; n * n],
            water: &vec![false; n * n],
            playable: &vec![true; n * n],
        })
        .unwrap()
    }

    #[test]
    fn the_window_bounds_the_playable_cells_with_a_margin() {
        let side = 100u16;
        let n = usize::from(side);
        let mut playable = vec![false; n * n];
        for y in 20..60 {
            for x in 30..50 {
                playable[y * n + x] = true;
            }
        }
        // bounds x 30..49, y 20..59: size = max(20 - 30 + 49, 5 - 20 + 59) = 44.
        let (u0, v0, u1, v1) = window_of(side, &playable);
        assert!((u1 - u0 - 0.44).abs() < 0.011);
        assert!((v1 - v0 - 0.44).abs() < 0.011);
        assert!(((u0 + u1) / 2.0 - 0.395).abs() < 0.011);
    }

    #[test]
    fn pixel_to_cell_flips_y_and_round_trips() {
        let m = flat(64);
        let rect = (100, 200, 160, 160);
        // The bottom row of pixels is cell row 0, the top row is the highest.
        let (_, bottom) = m.cell_at(rect, 180, 359).unwrap();
        let (_, top) = m.cell_at(rect, 180, 200).unwrap();
        assert!(bottom < 3 && top > 60, "bottom {bottom}, top {top}");
        let (left, _) = m.cell_at(rect, 100, 280).unwrap();
        let (right, _) = m.cell_at(rect, 259, 280).unwrap();
        assert!(left < right, "x is not flipped");
        let (px, py) = m.pixel_of((100.0, 200.0, 160.0, 160.0), 20.0, 30.0);
        let (cx, cy) = m.cell_at(rect, px as i32, py as i32).unwrap();
        assert_eq!((cx, cy), (20, 30));
    }

    #[test]
    fn water_is_blue_and_slopes_shade() {
        let side = 8u16;
        let n = 64;
        let mut water = vec![false; n];
        water[3 * 8 + 3] = true;
        let mut heights = vec![0u16; n];
        heights[5 * 8 + 5] = 200;
        let m = MinimapView::build(&MinimapInputs {
            side,
            colour: Some(&vec![[100, 100, 100]; n]),
            heights: &heights,
            water: &water,
            playable: &vec![true; n],
        })
        .unwrap();
        assert_eq!(m.raster[3 * 8 + 3], [71, 71, 150]);
        // A raised cell is brighter than the flat ground beside it.
        assert!(m.raster[5 * 8 + 5][0] > 100);
    }

    #[test]
    fn daylight_peaks_at_noon() {
        assert_eq!(day_brightness(0.5), 1.0);
        assert_eq!(day_brightness(0.0), 0.4);
        assert!((day_brightness(0.375) - 0.75).abs() < 1e-6);
    }

    /// [`MinimapView::view_mark_box`] covers every pixel [`MinimapView::draw_mark_quad`] blends
    /// for the same rectangle (perf-r48). The repaint clip is built from this box, so a box that
    /// misses the drawn mark leaves the old mark on the minimap; the box is measured in the
    /// rectangle the mark is drawn in, not in a grown zone.
    #[test]
    fn the_view_mark_box_covers_the_drawn_quad() {
        let view = flat(128);
        let rect = Rect::new(7, 5, 167, 166);
        for (x, y) in [(64u16, 64u16), (2, 2), (125, 125), (64, 2), (2, 125)] {
            let mark = CameraMark::north_at(x, y);
            let Some(box_) = view.view_mark_box(rect, mark) else {
                continue;
            };
            let quads = view.view_mark(mark).unwrap();
            let mut surface = Surface::new(rect.w + 40, rect.h + 40).unwrap();
            surface.clear_rect(Rect::new(0, 0, rect.w + 40, rect.h + 40));
            for q in &quads {
                view.draw_mark_quad(&mut surface, rect, q);
            }
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for y in 0..surface.height() as i32 {
                for x in 0..surface.width() as i32 {
                    let p = surface.pixel(x as u32, y as u32).unwrap();
                    if p[0] | p[1] | p[2] | p[3] != 0 {
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x);
                        y1 = y1.max(y);
                    }
                }
            }
            assert!(x0 != i32::MAX, "the mark at {x},{y} drew nothing");
            let bx1 = box_.x + i32::try_from(box_.w).unwrap();
            let by1 = box_.y + i32::try_from(box_.h).unwrap();
            assert!(
                box_.x <= x0 && box_.y <= y0 && x1 < bx1 && y1 < by1,
                "the mark at {x},{y} draws {x0}..{x1} x {y0}..{y1}, box {box_:?} does not cover it"
            );
        }
    }

    /// The map as it was drawn before the cells' colours were shared between pixels.
    fn draw_reference(
        view: &MinimapView,
        surface: &mut Surface,
        rect: Rect,
        fog: Option<&dyn FogView>,
        brightness: f32,
    ) {
        let n = usize::from(view.side);
        let veil = ((1.0 - brightness.clamp(0.0, 1.0)) * 255.0) as u32;
        for row in 0..rect.h {
            let fy = (row as f32 + 0.5) / rect.h as f32;
            for col in 0..rect.w {
                let fx = (col as f32 + 0.5) / rect.w as f32;
                let (cx, cy) = view.cell_at_fraction(fx, fy);
                let mut rgb = [0u8; 3];
                if cx >= 0.0 && cy >= 0.0 && cx < f32::from(view.side) && cy < f32::from(view.side)
                {
                    let (x, y) = (cx as usize, cy as usize);
                    rgb = view.raster.get(y * n + x).copied().unwrap_or([0; 3]);
                    lit(
                        &mut rgb,
                        fog.map(|f| f.state(Cell::new(x as u16, y as u16))),
                        veil,
                    );
                }
                surface.blend(
                    (rect.x + col as i32) as u32,
                    (rect.y + row as i32) as u32,
                    [rgb[0], rgb[1], rgb[2], 255],
                );
            }
        }
    }

    #[test]
    fn the_shared_cell_colours_draw_the_reference_map() {
        let side = 40u16;
        let n = usize::from(side);
        let heights: Vec<u16> = (0..n * n).map(|i| ((i * 7) % 50) as u16).collect();
        let water: Vec<bool> = (0..n * n).map(|i| i % 11 == 0).collect();
        let playable: Vec<bool> = (0..n * n).map(|i| (i / n) % 30 > 3).collect();
        let view = MinimapView::build(&MinimapInputs {
            side,
            colour: None,
            heights: &heights,
            water: &water,
            playable: &playable,
        })
        .unwrap();
        let mut fog = sf_game::fog::FogOfWar::new(side);
        let unexplored = sf_game::fog::FogOfWar::new(side);
        fog.reveal_all();
        for (w, h) in [(169, 163), (634, 460), (97, 211)] {
            let rect = Rect::new(7, 5, w, h);
            let fogs: [Option<&dyn FogView>; 3] = [None, Some(&fog), Some(&unexplored)];
            for fog in fogs {
                let mut a = Surface::new(w + 20, h + 20).unwrap();
                let mut b = a.clone();
                view.draw(&mut a, rect, fog, 0.7);
                draw_reference(&view, &mut b, rect, fog, 0.7);
                assert_eq!(a, b, "{w}x{h}");
                // A clipped draw keeps to the clip and agrees inside it.
                let clip = Rect::new(30, 20, 50, 40);
                let mut c = Surface::new(w + 20, h + 20).unwrap();
                c.set_clip(Some(clip));
                view.draw(&mut c, rect, fog, 0.7);
                for y in 0..h + 20 {
                    for x in 0..w + 20 {
                        if clip.contains(x, y) {
                            assert_eq!(c.pixel(x, y), b.pixel(x, y), "({x}, {y})");
                        } else {
                            assert_eq!(c.pixel(x, y), Some([0, 0, 0, 0]));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unexplored_cells_are_black_and_the_veil_tints_the_rest() {
        let mut rgb = [200, 100, 50];
        lit(&mut rgb, Some(FogState::Unexplored), 0);
        assert_eq!(rgb, [0, 0, 0]);
        let mut rgb = [255, 200, 100];
        lit(&mut rgb, Some(FogState::Explored), 0);
        assert_eq!(rgb, [255, 200, 100]);
        let mut rgb = [200, 100, 50];
        lit(&mut rgb, Some(FogState::Visible), 0);
        assert_eq!(rgb, [200, 100, 50]);
        // A full veil leaves its own colour, 0xFF00000A.
        let mut rgb = [200, 100, 50];
        lit(&mut rgb, None, 255);
        assert_eq!(rgb, [0, 0, 10]);
    }

    #[test]
    fn the_map_fills_its_rectangle() {
        // A mod UI's minimap element is any size: the map is mapped across the whole rectangle
        // (what makes the original's minimap look black is the fog, not a corner-sized map).
        let m = flat(64);
        let mut surface = Surface::new(300, 300).unwrap();
        surface.fill([0, 0, 0, 255]);
        let rect = Rect::new(50, 60, 120, 120);
        m.draw(&mut surface, rect, None, 1.0);
        for (x, y) in [
            (rect.x as u32 + rect.w - 1, rect.y as u32 + rect.h - 1),
            (rect.x as u32, rect.y as u32),
            (rect.x as u32 + rect.w / 2, rect.y as u32 + rect.h / 2),
        ] {
            let px = surface.pixel(x, y).unwrap();
            assert!(px[0] > 0 || px[1] > 0 || px[2] > 0, "({x}, {y}) is {px:?}");
        }
        let outside = surface.pixel(rect.x as u32 - 1, rect.y as u32 - 1).unwrap();
        assert_eq!(outside, [0, 0, 0, 255], "nothing outside the rectangle");
    }

    #[test]
    fn the_mark_is_at_least_five_percent_and_grows_on_small_maps() {
        // A 512-cell map shows about 500 cells: 18 / 1.4 / 500 is under the minimum.
        assert_eq!(flat(512).mark_size(), MARK_MIN_SIZE);
        // 64 cells: 12.86 / 64 = 0.2.
        let size = flat(64).mark_size();
        assert!((size - 18.0 / 1.4 / 64.0).abs() < 0.01, "{size}");
    }

    #[test]
    fn the_mark_is_a_trapezoid_ahead_of_the_camera_and_turns_with_it() {
        let m = flat(512);
        let north = m.view_mark(CameraMark::north_at(256, 256)).unwrap();
        let c = m.fraction_of(256.0, 256.0);
        let [n0, n1, f0, f1] = north[0].corners;
        // North is up: the far corners are above the centre, the near ones below it.
        assert!(f0.1 < c.1 && f1.1 < c.1 && n0.1 > c.1 && n1.1 > c.1);
        // Wider at the far edge, symmetric about the centre column.
        let (near_w, far_w) = ((n0.0 - n1.0).abs(), (f0.0 - f1.0).abs());
        assert!(far_w > near_w);
        assert!(((n0.0 + n1.0) / 2.0 - c.0).abs() < 1e-3);
        // The factors: p = 1 - sin 45 deg; half widths size (1 -+ p).
        let p = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            (near_w - 2.0 * MARK_MIN_SIZE * (1.0 - p)).abs() < 2e-3,
            "{near_w}"
        );
        assert!(
            (far_w - 2.0 * MARK_MIN_SIZE * (1.0 + p)).abs() < 2e-3,
            "{far_w}"
        );
        // The inner quad is 0.8 the size.
        let inner_w = (north[1].corners[2].0 - north[1].corners[3].0).abs();
        assert!((inner_w / far_w - 0.8).abs() < 1e-2);
        // A camera turned to the east puts the far edge to the right of the centre.
        let east = m
            .view_mark(CameraMark::new((256.0, 256.0), [0.7, 0.0, -0.7]))
            .unwrap();
        assert!(east[0].corners[2].0 > c.0 && (east[0].corners[2].1 - c.1).abs() < 0.2);
        // Straight down has no heading.
        assert!(m
            .view_mark(CameraMark::new((256.0, 256.0), [0.0, 0.0, -1.0]))
            .is_none());
    }

    #[test]
    fn a_mark_quad_is_lighter_at_the_near_edge_and_nothing_outside() {
        let m = flat(512);
        let quad = m.view_mark(CameraMark::north_at(256, 256)).unwrap()[0];
        let c = m.fraction_of(256.0, 256.0);
        let near = quad.sample(c.0, c.1 + 0.02).unwrap();
        let far = quad.sample(c.0, c.1 - 0.08).unwrap();
        assert!(near[3] > far[3] && near[0] > far[0]);
        assert!(quad.sample(c.0 + 0.2, c.1).is_none());
        assert!(quad.sample(c.0, c.1 - 0.5).is_none());
        // Drawn, it lights pixels of the rectangle and none outside it.
        let rect = Rect::new(10, 10, 160, 160);
        let mut surface = Surface::new(200, 200).unwrap();
        m.draw_mark_quad(&mut surface, rect, &quad);
        let lit_px = (0..200)
            .flat_map(|y| (0..200).map(move |x| (x, y)))
            .filter(|&(x, y)| surface.pixel(x, y).is_some_and(|p| p[3] > 0))
            .collect::<Vec<_>>();
        assert!(lit_px.len() > 200);
        assert!(lit_px
            .iter()
            .all(|&(x, y)| (10..170).contains(&x) && (10..170).contains(&y)));
    }

    /// The constants a draw works out once per quad (PERF-01: the mark used to project and take
    /// two square roots at every pixel) sample exactly like the reference [`MarkQuad::sample`].
    #[test]
    fn the_mark_geometry_samples_like_the_quad() {
        let m = flat(512);
        for (cell, dir) in [
            ((256.0, 256.0), [0.0, 0.7, -0.7]),
            ((12.0, 400.0), [0.7, 0.0, -0.7]),
            ((500.0, 3.0), [-0.2, -0.5, -0.8]),
            ((256.0, 256.0), [0.0, 0.99, -0.14]),
        ] {
            let Some(quads) = m.view_mark(CameraMark::new(cell, dir)) else {
                continue;
            };
            for quad in &quads {
                let Some(geometry) = quad.geometry() else {
                    continue;
                };
                let mut inside = 0;
                for i in 0..=80 {
                    for j in 0..=80 {
                        let (fx, fy) = (i as f32 / 80.0, j as f32 / 80.0);
                        let want = quad.sample(fx, fy);
                        assert_eq!(geometry.sample(fx, fy), want, "at {fx}, {fy}");
                        inside += usize::from(want.is_some());
                    }
                }
                assert!(inside > 0, "{cell:?} {dir:?}: the mark covers nothing");
            }
        }
    }

    #[test]
    fn dots_take_the_colour_of_their_side() {
        use sf_view::Standing;
        assert_eq!(
            dot_colour(true, Standing::Friendly, true, false),
            DOT_OWN_HERO
        );
        assert_eq!(dot_colour(true, Standing::Friendly, false, false), DOT_OWN);
        assert_eq!(
            dot_colour(false, Standing::Hostile, false, false),
            DOT_HOSTILE
        );
        assert_eq!(
            dot_colour(false, Standing::Neutral, false, false),
            DOT_OTHER
        );
        assert_eq!(
            dot_colour(false, Standing::Friendly, false, true),
            DOT_TALKING
        );
    }
}
