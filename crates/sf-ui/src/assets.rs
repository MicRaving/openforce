// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the UI art comes from: a byte source, decoded textures and the texture-name probe.
//!
//! A screen never touches the file system. It asks an [`AssetLoader`] for a mesh or a texture
//! *stem* and the loader reads the bytes from an [`AssetSource`] (an unpacked tree in the tests
//! and tools, the mounted [`Vfs`] in the game) and caches the decoded pixels.
//!
//! # Texture names (`UI-01-03`)
//!
//! A skin mesh names a texture stem (`ui_mainmenu25`). The shipped file for a stem is rarely
//! `<stem>.dds`: the engine's loader probes `<stem>.tga`, `<stem>.dds`, then `<stem>_l12.tga`
//! down to `<stem>_l0.tga` and takes the first that exists (`sf_assets::texture`, the loader at
//! RVA `0x5D4D80`). [`texture_candidates`] is that order, and `.dds` twins of the `_l<n>` files
//! are tried after the `.tga` of the same level.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use sf_assets::MsbDocument;
use sf_io::vfs::Vfs;
use sf_render::{err, ErrorKind, R};

/// A read-only byte source addressed by a relative, `/`-separated path
/// (`mesh/ui_mainmenu_bg_sf1.msb`, `texture/ui_mainmenu0_l8.tga`).
pub trait AssetSource {
    /// The bytes of `path`, or `None` when this source does not hold it.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

/// An unpacked tree on disk (`SPELLFORCE_CORPUS`, or a loose install directory).
#[derive(Clone, Debug)]
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl AssetSource for DirSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let mut full = self.root.clone();
        for part in path.split('/').filter(|p| !p.is_empty() && *p != "..") {
            full.push(part);
        }
        std::fs::read(full).ok()
    }
}

/// A source that falls back to language folders for the files of one name family (ours, LANG-01):
/// the font sheets of a language depot live in `<install>\languages\<tag>\texture\` when the
/// install itself does not carry them. The primary source answers first; a path whose file name
/// does not start with `only` is never read from the folders.
pub struct OverlaySource<S> {
    primary: S,
    folders: Vec<PathBuf>,
    only: &'static str,
}

impl<S> OverlaySource<S> {
    /// `primary` first, then each of `folders` in order, for files named `only*`.
    pub fn new(primary: S, folders: Vec<PathBuf>, only: &'static str) -> Self {
        Self {
            primary,
            folders,
            only,
        }
    }
}

impl<S: AssetSource> AssetSource for OverlaySource<S> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.primary.read(path) {
            return Some(bytes);
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        if !name.starts_with(self.only) {
            return None;
        }
        self.folders
            .iter()
            .find_map(|folder| DirSource::new(folder).read(path))
    }
}

/// The game's mounted archives: the virtual path is the same relative path.
impl AssetSource for Vfs {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_virtual(path).ok()
    }
}

/// One decoded texture: RGBA8, row 0 on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Texture {
    /// A texture from decoded RGBA8; `None` when the buffer is not `width * height * 4`.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let want = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))?;
        (want == rgba.len() && width > 0 && height > 0).then_some(Self {
            width,
            height,
            rgba,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The decoded RGBA8 bytes, row 0 on top.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The texel at integer coordinates (clamped to the edge).
    pub fn texel(&self, x: u32, y: u32) -> [u8; 4] {
        let x = x.min(self.width.saturating_sub(1)) as usize;
        let y = y.min(self.height.saturating_sub(1)) as usize;
        let at = (y * self.width as usize + x) * 4;
        match self.rgba.get(at..at + 4) {
            Some([r, g, b, a]) => [*r, *g, *b, *a],
            _ => [0, 0, 0, 0],
        }
    }

    /// Nearest sample at UV coordinates. `v` is measured from the **bottom** of the picture
    /// (`UI-01-03`), `u` from the left; both clamp to the edge.
    pub fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let x = (u * self.width as f32).floor().max(0.0) as u32;
        let y = ((1.0 - v) * self.height as f32).floor().max(0.0) as u32;
        self.texel(x, y)
    }

    /// Bilinear sample at the same UV convention as [`Texture::sample`], blending
    /// premultiplied colour so transparent texels do not bleed their (black) colour in.
    /// Used when a skin is magnified (widescreen layouts stretch the 1024x768 art).
    ///
    /// Implemented over [`Texture::sample_row`] and [`Texture::sample_row_linear`]: the row
    /// state (everything about `v`) is shared by every `u` on the row, so a row-spanning draw
    /// prepares it once and samples each column from it, and the two paths stay identical by
    /// construction.
    pub fn sample_linear(&self, u: f32, v: f32) -> [u8; 4] {
        self.sample_row_linear(&self.sample_row(v), u)
    }

    /// The average of four bilinear taps half a texel around `(u, v)` — one filtering step
    /// further than [`Texture::sample_linear`]. The original draws its UI meshes through a
    /// filter that homogenises the block-compressed alpha dithers of the container fills (the
    /// top bar's slots are black at alpha 238/255 in `ui_cnt16`, dithered at a one-texel pitch;
    /// the owner's round-47 finding: the original shows a homogeneous translucent black there,
    /// ours showed the dot grid a single bilinear tap keeps). Used when a skin is resampled.
    pub fn sample_area(&self, u: f32, v: f32) -> [u8; 4] {
        self.sample_area_taps(&self.area_column(u), &self.area_row(v))
    }

    /// The column half of an area sample at `u` ([`Texture::sample_area`]): the bilinear
    /// column state of its two taps, half a texel left and right. Everything about `u` that
    /// does not depend on `v`, so a grid prepares it once per column (perf-r68).
    pub fn area_column(&self, u: f32) -> AreaAxis {
        let dx = 0.5 / self.width as f32;
        [self.column_tap(u + -dx), self.column_tap(u + dx)]
    }

    /// The row half of an area sample at `v`: the bilinear row state of its two taps, half a
    /// texel below and above ([`Texture::area_column`]).
    pub fn area_row(&self, v: f32) -> AreaAxis {
        let dy = 0.5 / self.height as f32;
        let tap = |v: f32| {
            let row = self.sample_row(v);
            AxisTap {
                lo: row.y0,
                hi: row.y1,
                t: row.ty,
            }
        };
        [tap(v + -dy), tap(v + dy)]
    }

    /// [`Texture::sample_area`] from its prepared column and row states: the same four taps in
    /// the same order, so the texel is the same.
    pub fn sample_area_taps(&self, columns: &AreaAxis, rows: &AreaAxis) -> [u8; 4] {
        let [left, right] = *columns;
        let [low, high] = *rows;
        let mut acc = [0.0f32; 4];
        for (column, row) in [(left, low), (right, low), (left, high), (right, high)] {
            let px = self.bilinear(column, row);
            let a = unit_alpha(px[3]);
            acc[0] += f32::from(px[0]) * a;
            acc[1] += f32::from(px[1]) * a;
            acc[2] += f32::from(px[2]) * a;
            acc[3] += a;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0 / 4.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// The row state of a bilinear sample: the two source rows and the fraction between them.
    /// Everything about `v` that does not depend on `u`.
    pub fn sample_row(&self, v: f32) -> SampleRow {
        let fy = (1.0 - v) * self.height as f32 - 0.5;
        let y0 = fy.floor();
        let ty = fy - y0;
        SampleRow {
            y0: (y0 as u32).min(self.height.saturating_sub(1)),
            y1: ((y0 + 1.0) as u32).min(self.height.saturating_sub(1)),
            ty,
        }
    }

    /// The bilinear texel at `u` on a row prepared by [`Texture::sample_row`] — the same result
    /// as [`Texture::sample_linear`] at the same `(u, v)`.
    pub fn sample_row_linear(&self, row: &SampleRow, u: f32) -> [u8; 4] {
        self.bilinear(
            self.column_tap(u),
            AxisTap {
                lo: row.y0,
                hi: row.y1,
                t: row.ty,
            },
        )
    }

    /// The column state of a bilinear sample at `u`: the two clamped source columns and the
    /// fraction between them.
    fn column_tap(&self, u: f32) -> AxisTap {
        let fx = u * self.width as f32 - 0.5;
        let x0 = fx.floor();
        let last = self.width.saturating_sub(1);
        AxisTap {
            lo: ((x0 + 0.0).max(0.0) as u32).min(last),
            hi: ((x0 + 1.0).max(0.0) as u32).min(last),
            t: fx - x0,
        }
    }

    /// The bilinear texel between the prepared column and row states, blending premultiplied
    /// colour ([`Texture::sample_linear`]).
    fn bilinear(&self, column: AxisTap, row: AxisTap) -> [u8; 4] {
        let (tx, ty) = (column.t, row.t);
        let corners = [
            (self.texel(column.lo, row.lo), (1.0 - tx) * (1.0 - ty)),
            (self.texel(column.hi, row.lo), tx * (1.0 - ty)),
            (self.texel(column.lo, row.hi), (1.0 - tx) * ty),
            (self.texel(column.hi, row.hi), tx * ty),
        ];
        let mut acc = [0.0f32; 4];
        for (px, w) in corners {
            let a = unit_alpha(px[3]);
            acc[0] += f32::from(px[0]) * a * w;
            acc[1] += f32::from(px[1]) * a * w;
            acc[2] += f32::from(px[2]) * a * w;
            acc[3] += a * w;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        ]
    }
}

/// The row state of a bilinear sample: the two clamped source rows and the fraction between
/// them. Prepared once per row of a draw; the columns of that row sample from it.
#[derive(Clone, Copy, Debug)]
pub struct SampleRow {
    /// The upper source row (clamped to the texture's height).
    pub y0: u32,
    /// The lower source row (clamped to the texture's height).
    pub y1: u32,
    /// The fraction from the upper to the lower row.
    pub ty: f32,
}

/// One axis of a bilinear tap: the two clamped source texels on that axis (columns or rows)
/// and the fraction from the first to the second.
#[derive(Clone, Copy, Debug)]
pub struct AxisTap {
    lo: u32,
    hi: u32,
    t: f32,
}

/// The two taps of an area sample on one axis, half a texel before and after
/// ([`Texture::area_column`], [`Texture::area_row`]).
pub type AreaAxis = [AxisTap; 2];

/// `alpha / 255` as the samplers compute it, read from a table: the same `f32` values (each entry
/// is that division), without a division per corner of every tap (perf-r68).
#[inline]
fn unit_alpha(alpha: u8) -> f32 {
    // A const block cannot iterate: the index runs over 0..256, the table's own length.
    #[allow(clippy::indexing_slicing)]
    const TABLE: [f32; 256] = {
        let mut table = [0.0f32; 256];
        let mut i = 0;
        while i < 256 {
            table[i] = i as f32 / 255.0;
            i += 1;
        }
        table
    };
    TABLE.get(usize::from(alpha)).copied().unwrap_or(1.0)
}

/// The paths a texture stem is probed at, in the engine's order.
pub fn texture_candidates(stem: &str) -> Vec<String> {
    let mut out = vec![format!("texture/{stem}.tga"), format!("texture/{stem}.dds")];
    for level in (0..=12u32).rev() {
        out.push(format!("texture/{stem}_l{level}.tga"));
        out.push(format!("texture/{stem}_l{level}.dds"));
    }
    out
}

/// Reads and caches the UI's meshes and textures.
pub struct AssetLoader {
    source: Box<dyn AssetSource>,
    textures: HashMap<String, Option<Arc<Texture>>>,
}

impl AssetLoader {
    pub fn new(source: impl AssetSource + 'static) -> Self {
        Self {
            source: Box::new(source),
            textures: HashMap::new(),
        }
    }

    /// The raw bytes of a relative path.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.source.read(path)
    }

    /// A `.msb` mesh by name (`ui_mainmenu_bg_sf1`, with or without the extension).
    pub fn mesh(&self, name: &str) -> R<MsbDocument> {
        let file = if name.to_ascii_lowercase().ends_with(".msb") {
            name.to_string()
        } else {
            format!("{name}.msb")
        };
        let bytes = self
            .source
            .read(&format!("mesh/{file}"))
            .ok_or_else(|| err(ErrorKind::Io, format!("ui mesh not found: mesh/{file}")))?;
        MsbDocument::parse(&bytes)
    }

    /// A texture by stem, decoded once. `None` when no probe path exists or the bytes do not
    /// decode.
    pub fn texture(&mut self, stem: &str) -> Option<Arc<Texture>> {
        if let Some(hit) = self.textures.get(stem) {
            return hit.clone();
        }
        let found = texture_candidates(stem)
            .iter()
            .find_map(|path| {
                self.source
                    .read(path)
                    .map(|bytes| (path.ends_with(".dds"), bytes))
            })
            .and_then(|(dds, bytes)| {
                let image = sf_image::decode(&bytes).ok()?;
                let pixels = if dds {
                    flip_rows(&image.pixels, image.width, image.height)
                } else {
                    image.pixels
                };
                Texture::from_rgba(image.width, image.height, pixels)
            })
            .map(Arc::new);
        self.textures.insert(stem.to_string(), found.clone());
        found
    }
}

/// The rows of an RGBA8 image in reverse order.
///
/// The UI's `.dds` textures are authored bottom-up like its `.tga` files (`UI-01-03`), but the
/// DDS decoder returns the file's rows as stored while the TGA decoder returns display order.
/// Flipping the DDS rows puts both in display order, and [`Texture::sample`]'s `v` from the
/// bottom then holds for every skin. Measured on the HUD buttons: the monument button's mesh
/// UVs point at rows that are empty unless the DDS rows are read bottom-up.
fn flip_rows(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = (width as usize).saturating_mul(4);
    if row == 0 || pixels.len() != row.saturating_mul(height as usize) {
        return pixels.to_vec();
    }
    pixels.chunks_exact(row).rev().flatten().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The area sample as it was written before perf-r68 (four bilinear taps, each preparing
    /// its own row and column and dividing every alpha): the prepared taps must equal it.
    fn area_reference(tex: &Texture, u: f32, v: f32) -> [u8; 4] {
        let linear = |u: f32, v: f32| {
            let fy = (1.0 - v) * tex.height as f32 - 0.5;
            let y0 = fy.floor();
            let ty = fy - y0;
            let (ya, yb) = (
                (y0 as u32).min(tex.height - 1),
                ((y0 + 1.0) as u32).min(tex.height - 1),
            );
            let fx = u * tex.width as f32 - 0.5;
            let x0 = fx.floor();
            let tx = fx - x0;
            let at = |dx: f32, y: u32| tex.texel((x0 + dx).max(0.0) as u32, y);
            let corners = [
                (at(0.0, ya), (1.0 - tx) * (1.0 - ty)),
                (at(1.0, ya), tx * (1.0 - ty)),
                (at(0.0, yb), (1.0 - tx) * ty),
                (at(1.0, yb), tx * ty),
            ];
            let mut acc = [0.0f32; 4];
            for (px, w) in corners {
                let a = f32::from(px[3]) / 255.0;
                acc[0] += f32::from(px[0]) * a * w;
                acc[1] += f32::from(px[1]) * a * w;
                acc[2] += f32::from(px[2]) * a * w;
                acc[3] += a * w;
            }
            if acc[3] <= 0.0 {
                return [0u8; 4];
            }
            let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
            [
                q(acc[0]),
                q(acc[1]),
                q(acc[2]),
                (acc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
            ]
        };
        let (dx, dy) = (0.5 / tex.width as f32, 0.5 / tex.height as f32);
        let mut acc = [0.0f32; 4];
        for (ou, ov) in [(-dx, -dy), (dx, -dy), (-dx, dy), (dx, dy)] {
            let px = linear(u + ou, v + ov);
            let a = f32::from(px[3]) / 255.0;
            acc[0] += f32::from(px[0]) * a;
            acc[1] += f32::from(px[1]) * a;
            acc[2] += f32::from(px[2]) * a;
            acc[3] += a;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0 / 4.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    #[test]
    fn the_prepared_area_taps_equal_the_per_pixel_area_sample() {
        // A 7x5 texture of pseudo-random texels with every kind of alpha (0, partial, 255).
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let rgba: Vec<u8> = (0..7 * 5 * 4)
            .map(|i| {
                let r = next() as u8;
                if i % 4 == 3 && r < 60 {
                    0
                } else if i % 4 == 3 && r > 200 {
                    255
                } else {
                    r
                }
            })
            .collect();
        let tex = Texture::from_rgba(7, 5, rgba).unwrap();
        // A magnified grid's u and v, the edges past both ends included.
        for row in 0..37 {
            let v = -0.05 + 1.1 * ((row as f32 + 0.5) / 37.0);
            let taps = tex.area_row(v);
            for col in 0..53 {
                let u = -0.05 + 1.1 * ((col as f32 + 0.5) / 53.0);
                let want = area_reference(&tex, u, v);
                assert_eq!(tex.sample_area(u, v), want, "u {u} v {v}");
                assert_eq!(tex.sample_area_taps(&tex.area_column(u), &taps), want);
            }
        }
    }

    #[test]
    fn the_probe_order_is_tga_dds_then_the_levels_from_the_top() {
        let c = texture_candidates("x");
        assert_eq!(c.first().map(String::as_str), Some("texture/x.tga"));
        assert_eq!(c.get(1).map(String::as_str), Some("texture/x.dds"));
        assert_eq!(c.get(2).map(String::as_str), Some("texture/x_l12.tga"));
        assert_eq!(c.last().map(String::as_str), Some("texture/x_l0.dds"));
    }

    #[test]
    fn flipping_reverses_whole_rows() {
        let px = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        // One pixel wide, three rows high: the rows reverse.
        assert_eq!(
            flip_rows(&px, 1, 3),
            vec![9, 10, 11, 12, 5, 6, 7, 8, 1, 2, 3, 4]
        );
        assert_eq!(flip_rows(&px, 3, 1), px.to_vec(), "one row is its own flip");
        assert_eq!(
            flip_rows(&px, 5, 5),
            px.to_vec(),
            "a size mismatch is left alone"
        );
    }

    #[test]
    fn sampling_measures_v_from_the_bottom() {
        // 1x2 texture: top texel red, bottom texel blue.
        let t = Texture::from_rgba(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        assert_eq!(t.sample(0.5, 0.99), [255, 0, 0, 255]);
        assert_eq!(t.sample(0.5, 0.01), [0, 0, 255, 255]);
        assert!(Texture::from_rgba(2, 2, vec![0; 3]).is_none());
    }
}
