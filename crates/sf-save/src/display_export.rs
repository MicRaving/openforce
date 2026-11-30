// SPDX-License-Identifier: GPL-3.0-or-later
//! The map save's `0x2F` **display export**: a 128 × 128 downsampled frame of the scene
//! that was on screen when the save was written.
//!
//! The block is 49,152 bytes = `128 × 128 × 3`, held at the end of the save-info chunk
//! (`docs/FORMATS.md` §5.2). This module types it as what the measurement says it is — a
//! picture, not a state grid:
//!
//! * The producer chain in the golden binary reads `DSP_Display::Export` (A8R8G8B8, copying
//!   source bytes 0/1/2 to destination bytes 0/1/2) and then `0x00597E10(0x80, 0x80)`, a box
//!   downsample to 128 × 128 (`[RW]` wave K; `evidence/wave-v-11-raster.md` §2).
//! * The bytes carry no map identity: over 67 retail map saves the block of two saves of the
//!   **same map** differs from either other by as much as the block of two **different**
//!   maps, and no lane correlates with that map's own heightmap above the wrong-map baseline
//!   (`evidence/wave-v-11-raster.md` §3).
//! * It renders as a coherent 3-D scene at 128 × 128 for all 67, with lane order Blue, Green,
//!   Red (`evidence/wave-v-11-raster.md` §4).
//!
//! # What it is **not**
//!
//! It is **not** simulation state. Nothing in this crate reconstructs a world, a terrain
//! height, a fog mask or a figure position from it, and no writer derives it from state: the
//! only thing a writer does with the block is copy it **verbatim**. Reading a `DisplayExport`
//! gives you colour bytes; treating them as a cell grid would be reading a screenshot as if
//! it were the world.
//!
//! The block may also be **absent**: three of the 70 retail map saves in the wave-V
//! population carry `gdX = gdY = 0` and no block at all, which an empty [`DisplayExport`]
//! represents. [`crate::MapInfo::parse`] accepts that encoding and
//! [`crate::SaveFile::gd_state_view`] is `None` for it — "no frame" is never
//! reported as a block of zeros (`docs/DECISIONS.md` D21b,
//! `evidence/wave-ai-05-savecontract.md` §1).

/// Bytes per pixel: one Blue, one Green and one Red lane, in that order.
pub const DISPLAY_EXPORT_LANES: usize = 3;

/// A borrowed view of a map save's `0x2F` display export.
///
/// The view never reinterprets or copies the pixels: [`bytes`](Self::bytes) is the exact
/// block from the save, in the save's own lane order. Every accessor is bounds-checked and
/// returns `None` outside the image; none panics (`AGENTS.md`, rule "No panics on input").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayExport<'a> {
    width: usize,
    height: usize,
    bgr: &'a [u8],
}

impl<'a> DisplayExport<'a> {
    /// A view over `width × height × 3` bytes, or `None` when the slice is not that size.
    ///
    /// The empty export (`0 × 0`, no bytes) is valid: a save that captured no frame stores
    /// no frame.
    pub fn new(width: usize, height: usize, bgr: &'a [u8]) -> Option<Self> {
        let expected = width
            .checked_mul(height)?
            .checked_mul(DISPLAY_EXPORT_LANES)?;
        if bgr.len() != expected {
            return None;
        }
        Some(Self { width, height, bgr })
    }

    /// A 0 × 0 export: the view a save carries when it stored no frame.
    pub const fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            bgr: &[],
        }
    }

    /// Pixel columns.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Pixel rows.
    pub fn height(&self) -> usize {
        self.height
    }

    /// The block exactly as stored: `width × height × 3` bytes, lanes B, G, R.
    pub fn bytes(&self) -> &'a [u8] {
        self.bgr
    }

    /// Whether the save stored no frame at all.
    pub fn is_empty(&self) -> bool {
        self.bgr.is_empty()
    }

    /// One pixel as `[red, green, blue]`, or `None` outside the image.
    ///
    /// The stored triple is `B, G, R`; this returns the conventional `R, G, B` order so a
    /// caller building an image does not have to know the lane order.
    pub fn pixel(&self, x: usize, y: usize) -> Option<[u8; DISPLAY_EXPORT_LANES]> {
        let at = self.offset(x, y)?;
        let triple = self.bgr.get(at..at.checked_add(DISPLAY_EXPORT_LANES)?)?;
        let [blue, green, red] = [*triple.first()?, *triple.get(1)?, *triple.get(2)?];
        Some([red, green, blue])
    }

    /// One lane of one pixel, `0 = Blue`, `1 = Green`, `2 = Red`, in **stored** order.
    pub fn lane(&self, x: usize, y: usize, lane: usize) -> Option<u8> {
        if lane >= DISPLAY_EXPORT_LANES {
            return None;
        }
        let at = self.offset(x, y)?.checked_add(lane)?;
        self.bgr.get(at).copied()
    }

    /// The Blue lane of one pixel.
    pub fn blue(&self, x: usize, y: usize) -> Option<u8> {
        self.lane(x, y, 0)
    }

    /// The Green lane of one pixel.
    pub fn green(&self, x: usize, y: usize) -> Option<u8> {
        self.lane(x, y, 1)
    }

    /// The Red lane of one pixel.
    pub fn red(&self, x: usize, y: usize) -> Option<u8> {
        self.lane(x, y, 2)
    }

    fn offset(&self, x: usize, y: usize) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        y.checked_mul(self.width)?
            .checked_add(x)?
            .checked_mul(DISPLAY_EXPORT_LANES)
    }
}
