// SPDX-License-Identifier: GPL-3.0-or-later
//! Generated tangent-space normal maps for the HD texture tier (ours,
//! `RENDER-01-R26-visnorm31-2`).
//!
//! SF1 has no normal maps: its material image names none, its second texture stage is a detail
//! atlas (RENDER-01-R26-visnorm31-1). A modern look can still take a **generated** tangent-space
//! normal map from a colour texture: the picture's luminance becomes a height field, a box blur
//! removes the noise, a Sobel gradient becomes the slope, and the slope is folded into a
//! low-strength tangent-space normal (`x` into red, `y` into green, `z` rebuilt in the shader).
//! The result is written beside the HD textures as `<stem>_n.ktx2` (BC5), the tier the renderer
//! already reads (`Art::normal_texture`).
//!
//! **Which textures.** Only a **ground** (`landscape_island_*`, the terrain's own pictures) and a
//! **building** (`building_*`, without a decal) — never a figure, a face, a decal, a UI picture, an
//! effect or cut-out foliage: those either carry a painted face or a cut-out that a height field
//! would invent relief into. [`eligible`] is the name rule.
//!
//! **Painted lighting (ours).** A picture whose luminance varies strongly at a large scale has its
//! light and shade painted into the colour (a dark wall side, a bright roof); a normal map from it
//! would shade the same slope a second time. [`painted_lighting`] measures the low-pass luminance's
//! standard deviation and skips those pictures. A picture with no relief at all is skipped too.
//!
//! The threshold and the strength are **ours** — a look, not a rule of the game.

use sf_assets::bc_encode::encode_bc5;
use sf_assets::gamedata::source::Sources;
use sf_assets::GamedataDir;
use sf_core::error::{Error, ErrorKind, R};
use sf_image::ktx2::{AlphaClass, Ktx2Format, Ktx2Image};
use sf_image::{BlockImage, BlockSurface, PixelFormat};

/// The ZSTD level the converter writes its HD files with (`assets.convert`'s `ZSTD_LEVEL`).
pub const ZSTD_LEVEL: i32 = 3;

/// How strongly the slope bends the normal, baked into the map. Ours: **1.0**, the full relief, so
/// the renderer's levels (0.6 / 1.0 / 1.5, `devtweak::NormalMaps`) can scale it at draw time
/// without regenerating a map (owner decision 2026-12-06).
pub const DEFAULT_STRENGTH: f32 = 1.0;

/// A picture whose low-pass luminance spreads wider than this (in 0..=1) has its light painted
/// into it and is skipped. Ours, measured over Greyfell's grounds and buildings: the flats and
/// the detail maps stay under 0.06, a wall with a painted dark side reaches 0.15 and more.
pub const PAINTED_LOW_SD: f32 = 0.10;

/// A picture whose detail (the luminance minus its low pass) spreads less than this has no relief
/// to find; a normal map of it would only add the compression's noise (in 0..=1).
pub const FLAT_DETAIL_SD: f32 = 0.006;

/// The settings of one generation pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// [`DEFAULT_STRENGTH`].
    pub strength: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            strength: DEFAULT_STRENGTH,
        }
    }
}

/// Why a texture was left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Not a ground or a building ([`eligible`]).
    NotEligible,
    /// Painted lighting: the colour already carries the light.
    PaintedLighting,
    /// No relief to find.
    Flat,
    /// The HD tier has no colour file for the stem.
    NoColour,
    /// A file that is not a usable KTX2 colour map.
    Unreadable,
}

/// What one generation pass did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// `(stem, bytes written, width, height)` of every map written.
    pub written: Vec<(String, u64, u32, u32)>,
    /// The textures skipped, with the reason.
    pub skipped: Vec<(String, Skip)>,
}

impl Report {
    /// The count of skipped textures with `why`.
    pub fn skipped_count(&self, why: Skip) -> usize {
        self.skipped.iter().filter(|(_, s)| *s == why).count()
    }
}

/// Whether `stem` belongs to the ground or the building family a generated normal map is made
/// for. Never a figure, a face, a decal, a UI picture, an effect or cut-out foliage.
pub fn eligible(stem: &str) -> bool {
    let name = stem.to_ascii_lowercase();
    if name.ends_with("_n") {
        return false;
    }
    if name.starts_with("landscape_island_") {
        return true;
    }
    if name.starts_with("building_") {
        // A ground decal, a decal sheet and the build-plan icon are pictures laid flat or drawn
        // as UI; they are not a building surface.
        return !(name.contains("decal")
            || name.contains("buildplan")
            || name.contains("icon")
            || name.contains("frame"));
    }
    false
}

/// The luminance of `rgba` (sRGB, `0..=1` by the perceptual weights).
fn luminance(rgba: &[u8]) -> Vec<f32> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|t| {
            (0.2126 * f32::from(t[0]) + 0.7152 * f32::from(t[1]) + 0.0722 * f32::from(t[2])) / 255.0
        })
        .collect()
}

/// A separable box blur of `field` (`w × h`) with `radius` texels, clamped at the edges. A sliding
/// window per row and then per column: linear in the texels (a 2048² HD picture is the pass's
/// largest input, and the naive window walk cost seconds per texture).
fn blur(field: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return field.to_vec();
    }
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let base = y.saturating_mul(w);
        let hi = radius.min(w.saturating_sub(1));
        let mut sum: f32 = (0..=hi).filter_map(|x| field.get(base + x)).sum();
        let mut n = hi + 1;
        for x in 0..w {
            if let Some(slot) = tmp.get_mut(base + x) {
                *slot = if n == 0 { 0.0 } else { sum / n as f32 };
            }
            // Slide: add the new high texel, drop the one that left the window.
            let add = x + radius + 1;
            if add < w {
                sum += field.get(base + add).copied().unwrap_or(0.0);
                n += 1;
            }
            if x >= radius {
                sum -= field.get(base + x - radius).copied().unwrap_or(0.0);
                n = n.saturating_sub(1);
            }
        }
    }
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        let hi = radius.min(h.saturating_sub(1));
        let mut sum: f32 = (0..=hi)
            .filter_map(|y| tmp.get(y.saturating_mul(w) + x))
            .sum();
        let mut n = hi + 1;
        for y in 0..h {
            if let Some(slot) = out.get_mut(y.saturating_mul(w) + x) {
                *slot = if n == 0 { 0.0 } else { sum / n as f32 };
            }
            let add = y + radius + 1;
            if add < h {
                sum += tmp.get(add.saturating_mul(w) + x).copied().unwrap_or(0.0);
                n += 1;
            }
            if y >= radius {
                sum -= tmp
                    .get((y - radius).saturating_mul(w) + x)
                    .copied()
                    .unwrap_or(0.0);
                n = n.saturating_sub(1);
            }
        }
    }
    out
}

/// The blur radius a picture of `side` texels takes: a 1/512 of the side, at least one texel
/// (the compression noise, not the pattern's own shape: at a building's 2048 px a 1/128 blur
/// erased the planks and the effect vanished).
fn blur_radius(side: usize) -> usize {
    (side / 512).max(1)
}

/// The mean and the standard deviation of `field`.
fn mean_sd(field: &[f32]) -> (f32, f32) {
    if field.is_empty() {
        return (0.0, 0.0);
    }
    let n = field.len() as f32;
    let mean = field.iter().sum::<f32>() / n;
    let var = field.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
    (mean, var.max(0.0).sqrt())
}

/// Whether the picture's light is painted into its colour (see [`PAINTED_LOW_SD`]).
pub fn painted_lighting(rgba: &[u8], w: u32, h: u32) -> bool {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w.saturating_mul(h).saturating_mul(4) {
        return false;
    }
    let luma = luminance(rgba);
    // The low pass that carries the painted light: a sixteenth of the picture and up.
    let low = blur(&luma, w, h, (w.max(h) / 16).max(2));
    let (_, sd) = mean_sd(&low);
    sd > PAINTED_LOW_SD
}

/// Whether the picture has no relief to find (see [`FLAT_DETAIL_SD`]).
pub fn flat_texture(rgba: &[u8], w: u32, h: u32) -> bool {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w.saturating_mul(h).saturating_mul(4) {
        return true;
    }
    let luma = luminance(rgba);
    let low = blur(&luma, w, h, blur_radius(w.max(h)));
    let detail: Vec<f32> = luma.iter().zip(low.iter()).map(|(a, b)| a - b).collect();
    let (_, sd) = mean_sd(&detail);
    sd < FLAT_DETAIL_SD
}

/// The normal of one texel from a height field: the Sobel slope at `(x, y)`, scaled by
/// `strength`, into the map's `x`/`y` convention (`x` along `+u`, `y` along `+v`, rising height
/// tilts the normal against the slope).
fn texel_normal(field: &[f32], w: usize, h: usize, x: usize, y: usize, strength: f32) -> [f32; 2] {
    let at = |dx: isize, dy: isize| -> f32 {
        let xx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
        let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
        field.get(yy.saturating_mul(w) + xx).copied().unwrap_or(0.0)
    };
    let gx = (at(1, -1) + 2.0 * at(1, 0) + at(1, 1)) - (at(-1, -1) + 2.0 * at(-1, 0) + at(-1, 1));
    let gy = (at(-1, 1) + 2.0 * at(0, 1) + at(1, 1)) - (at(-1, -1) + 2.0 * at(0, -1) + at(1, -1));
    // A Sobel over eight weights: a quarter keeps the slope in 0..~1 of the height's range.
    [-gx * 0.25 * strength, -gy * 0.25 * strength]
}

/// The normal map of one RGBA8 level: `x` into red, `y` into green (`128` = no tilt), blue 0 and
/// alpha opaque (the shader rebuilds `z`).
pub fn normal_rgba(rgba: &[u8], w: u32, h: u32, settings: Settings) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(w.saturating_mul(h).saturating_mul(4));
    if w == 0 || h == 0 {
        return out;
    }
    let luma = luminance(rgba);
    let height = blur(&luma, w, h, blur_radius(w.max(h)));
    let encode = |v: f32| -> u8 { ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0).round() as u8 };
    for y in 0..h {
        for x in 0..w {
            let [nx, ny] = texel_normal(&height, w, h, x, y, settings.strength);
            out.extend_from_slice(&[encode(nx), encode(ny), 0, 255]);
        }
    }
    out
}

/// `rgba` halved (a box of 2×2), for the next mip level; an odd side keeps its last row/column.
fn halve(rgba: &[u8], w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (w as usize, h as usize);
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Vec::with_capacity(nw.saturating_mul(nh).saturating_mul(4));
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let sx = (x * 2 + dx).min(w.saturating_sub(1));
                    let sy = (y * 2 + dy).min(h.saturating_sub(1));
                    let at = (sy.saturating_mul(w) + sx).saturating_mul(4);
                    if let Some(t) = rgba.get(at..at + 4) {
                        for (s, v) in sum.iter_mut().zip(t.iter()) {
                            *s += u32::from(*v);
                        }
                        n += 1;
                    }
                }
            }
            let n = n.max(1);
            for s in sum {
                out.push((s / n).min(255) as u8);
            }
        }
    }
    (out, nw as u32, nh as u32)
}

/// The normal map of a full RGBA8 picture as a BC5 KTX2 file with its mip chain: every level is
/// generated from its own blurred height, so no normal is filtered across blocks.
pub fn normal_ktx2(rgba: &[u8], w: u32, h: u32, settings: Settings) -> R<Vec<u8>> {
    if w < 4 || h < 4 || !w.is_multiple_of(4) || !h.is_multiple_of(4) {
        return Err(Error::new(ErrorKind::Unsupported)
            .context("normal map")
            .context(format!("{w}x{h} is not whole 4x4 blocks")));
    }
    let mut levels = Vec::new();
    let (mut level, mut lw, mut lh) = (rgba.to_vec(), w, h);
    loop {
        let normal = normal_rgba(&level, lw, lh, settings);
        levels.push(BlockSurface {
            width: lw,
            height: lh,
            data: encode_bc5(&normal, lw, lh),
        });
        if lw < 8 || lh < 8 {
            break;
        }
        let (next, nw, nh) = halve(&level, lw, lh);
        if nw == lw && nh == lh {
            break;
        }
        (level, lw, lh) = (next, nw, nh);
    }
    let image = Ktx2Image {
        format: Ktx2Format::Bc5,
        width: w,
        height: h,
        levels: levels.into_iter().map(|l| l.data).collect(),
        alpha: AlphaClass::Opaque,
        verdicts: None,
    };
    image.write(ZSTD_LEVEL)
}

/// The stem the normal map is written under: the colour's stem with a trailing `_l<level>` (the
/// terrain's chart-level copy, `landscape_island_002_grass_l8`) dropped, so a ground's map sits
/// beside the name the renderer asks for (`landscape_island_002_grass_n`).
pub fn output_stem(stem: &str) -> String {
    if let Some((base, level)) = stem.rsplit_once("_l") {
        if !level.is_empty() && level.chars().all(|c| c.is_ascii_digit()) {
            return base.to_string();
        }
    }
    stem.to_string()
}

/// Every ground and building the HD tier holds a colour file for, with its generated normal map
/// written beside it (`textures_hd/<stem>_n.ktx2`). `only` filters the stems further (a pilot's
/// substring); `force` writes a map that already exists again.
pub fn generate_for_folder(
    dir: &GamedataDir,
    only: &str,
    settings: Settings,
    force: bool,
) -> R<Report> {
    let sources = Sources::for_dir(dir);
    let out_dir = dir.textures_hd_dir();
    let mut report = Report::default();
    let mut names: Vec<String> = sources
        .names_under("textures_hd/")
        .into_iter()
        .filter_map(|n| {
            let stem = n
                .strip_prefix("textures_hd/")?
                .strip_suffix(".ktx2")?
                .to_ascii_lowercase();
            Some(stem)
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    // A ground ships several chart levels; the map is one file, made from the highest of them.
    let mut by_target: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for stem in names {
        if !eligible(&stem) || (!only.is_empty() && !stem.contains(only)) {
            continue;
        }
        let target = output_stem(&stem);
        let current = by_target.get(&target);
        if current.is_none_or(|c| stem.len() > c.len()) {
            by_target.insert(target, stem);
        }
    }
    for (target_stem, stem) in by_target {
        let target = out_dir.join(format!("{target_stem}_n.ktx2"));
        if !force && target.is_file() {
            if let Ok(bytes) = std::fs::read(&target) {
                if let Ok(shape) = sf_image::probe_shape(&bytes) {
                    report
                        .written
                        .push((target_stem, bytes.len() as u64, shape.1, shape.2));
                    continue;
                }
            }
        }
        let Some(bytes) = sources.read(&format!("textures_hd/{stem}.ktx2")) else {
            report.skipped.push((target_stem, Skip::NoColour));
            continue;
        };
        let image = sf_image::ktx2::Ktx2Image::parse_mip0(&bytes)
            .and_then(|k| k.into_block_image().decode_mip0());
        let image = match image {
            Ok(image) => image,
            Err(_) => {
                report.skipped.push((target_stem, Skip::Unreadable));
                continue;
            }
        };
        let (w, h) = (image.width, image.height);
        if painted_lighting(&image.pixels, w, h) {
            report.skipped.push((target_stem, Skip::PaintedLighting));
            continue;
        }
        if flat_texture(&image.pixels, w, h) {
            report.skipped.push((target_stem, Skip::Flat));
            continue;
        }
        let normal = normal_ktx2(&image.pixels, w, h, settings)?;
        std::fs::create_dir_all(&out_dir).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context("normal map")
                .context(format!("create {}: {e}", out_dir.display()))
        })?;
        std::fs::write(&target, &normal).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context("normal map")
                .context(format!("write {}: {e}", target.display()))
        })?;
        report
            .written
            .push((target_stem, normal.len() as u64, w, h));
    }
    Ok(report)
}

/// The block form a generated map is written in (the HD tier's two-channel format).
pub const FORMAT: PixelFormat = PixelFormat::Bc5;

/// A [`BlockImage`] of a generated map's mip 0, for a caller that wants the blocks without the
/// container (a probe).
pub fn block_image(rgba: &[u8], w: u32, h: u32, settings: Settings) -> R<BlockImage> {
    let normal = normal_rgba(rgba, w, h, settings);
    Ok(BlockImage {
        format: FORMAT,
        width: w,
        height: h,
        levels: vec![BlockSurface {
            width: w,
            height: h,
            data: encode_bc5(&normal, w, h),
        }],
        alpha: sf_image::AlphaCoverage {
            holes: false,
            opaque: true,
            partial: false,
        },
    })
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn rgba(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&f(x, y));
            }
        }
        out
    }

    /// A picture with fine noise (a plausible detail texture, not painted light).
    fn noisy(w: u32, h: u32) -> Vec<u8> {
        rgba(w, h, |x, y| {
            let v = 90u8.wrapping_add(((x * 37 + y * 71) % 23) as u8);
            [v, v.saturating_sub(4), v / 2, 255]
        })
    }

    #[test]
    fn only_grounds_and_buildings_are_eligible() {
        assert!(eligible("landscape_island_002_grass"));
        assert!(eligible("landscape_island_002_grassD"));
        assert!(eligible("building_human_house_id1"));
        assert!(!eligible("building_human_house_decal"));
        assert!(!eligible("building_human_house_frame"));
        assert!(!eligible("figure_orc_worker_id1"));
        assert!(!eligible("ui_mainmenu41"));
        assert!(!eligible("effect_flame"));
        assert!(!eligible("nature_prop_bush1"));
        assert!(!eligible("landscape_island_002_grass_n"));
        assert!(!eligible("face_human_male1"));
    }

    #[test]
    fn a_flat_picture_has_no_relief_and_a_smooth_ramp_is_painted_light() {
        let flat = rgba(64, 64, |_, _| [120, 130, 90, 255]);
        assert!(flat_texture(&flat, 64, 64));
        // A left-to-right light ramp: the low-frequency spread is wide, so it is painted light.
        let ramp = rgba(64, 64, |x, _| {
            let v = (x * 4) as u8;
            [v, v, v, 255]
        });
        assert!(painted_lighting(&ramp, 64, 64));
        // Fine noise: detail, not painted light, and not flat.
        let detail = noisy(64, 64);
        assert!(!painted_lighting(&detail, 64, 64));
        assert!(!flat_texture(&detail, 64, 64));
    }

    #[test]
    fn a_height_rising_along_plus_u_tilts_the_normal_against_the_slope() {
        // A flat height: the neutral map, (128, 128, 0, 255) everywhere (a rounding of the blur's
        // edge window may move one channel by a level, which is a 0.004 tilt).
        let flat = rgba(32, 32, |_, _| [128, 128, 128, 255]);
        let map = normal_rgba(&flat, 32, 32, Settings::default());
        assert!(
            map.as_chunks::<4>()
                .0
                .iter()
                .all(|t| t[0].abs_diff(128) <= 1
                    && t[1].abs_diff(128) <= 1
                    && t[2] == 0
                    && t[3] == 255),
            "a flat picture is not the neutral map"
        );
        // A height that rises with x: the normal leans against +u (red below 128), y neutral.
        let rising = rgba(32, 32, |x, _| {
            let v = (x * 8) as u8;
            [v, v, v, 255]
        });
        let map = normal_rgba(&rising, 32, 32, Settings::default());
        let mid = ((16 * 32 + 16) * 4) as usize;
        assert!(
            map[mid] < 128,
            "x is not against the rising u: {}",
            map[mid]
        );
        assert_eq!(map[mid + 1], 128, "the flat v axis stays neutral");
        assert_eq!(map[mid + 3], 255);
    }

    #[test]
    fn the_container_is_a_bc5_ktx2_with_its_whole_chain() {
        let picture = noisy(64, 64);
        let bytes = normal_ktx2(&picture, 64, 64, Settings::default()).unwrap();
        let image = sf_image::ktx2::Ktx2Image::parse(&bytes).unwrap();
        assert_eq!(image.format, Ktx2Format::Bc5);
        assert_eq!((image.width, image.height), (64, 64));
        assert_eq!(image.levels.len(), 5);
        let blocks = image.into_block_image();
        assert_eq!(blocks.format, PixelFormat::Bc5);
        assert_eq!((blocks.levels[0].width, blocks.levels[0].height), (64, 64));
        assert_eq!((blocks.levels[4].width, blocks.levels[4].height), (4, 4));
    }

    #[test]
    fn a_map_not_whole_blocks_is_refused() {
        assert!(normal_ktx2(&noisy(10, 8), 10, 8, Settings::default()).is_err());
    }
}
