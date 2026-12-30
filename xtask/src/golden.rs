// SPDX-License-Identifier: GPL-3.0-or-later
//! Golden captures (`docs/PLAN.md` E.3 item 2, `docs/TESTING.md`): the scenario harness writes a
//! PNG per `capture` step; this module compares each with the approved reference of our own
//! build in `apps/openforce/scenarios/golden/<scenario>/<name>.png`.
//!
//! References are stored downscaled (width [`REF_WIDTH`], the window's aspect) on a four-bit
//! channel grid, so the whole set stays small. **The comparison is exact**: after the current
//! capture is brought to the same grid, every stored pixel must be identical. A capture that is
//! deterministic needs no tolerance at all; the fixed clock makes every in-game capture
//! byte-identical between runs (`cargo xtask scenarios --twice`).
//!
//! A capture that is *not* deterministic (the intro video decodes in wall time) opts out in its
//! sidecar with a `tolerant`, `local` or `ignore` region **and a `reason`**; an exact region takes
//! no tolerance fields. The default layout is the five HUD regions of the 1024x768 canvas plus the
//! 3-D view, all exact. Every pixel belongs to the first region that contains it, so the region
//! list also answers *where* a changed pixel is; there is no mask that can shrink.
//!
//! A capture's sidecar `<name>.json` may override the regions and mark the capture `pending`
//! (a known visible defect: not compared, reported, never approved).

#![allow(
    clippy::indexing_slicing,
    clippy::chunks_exact_to_as_chunks,
    clippy::needless_range_loop
)]

use std::path::{Path, PathBuf};

/// Width the references are stored at.
pub const REF_WIDTH: usize = 320;
/// Side of a tolerant-mode tile, in reference pixels.
pub const TILE: usize = 16;
/// The references of all scenarios together must stay under this many bytes (about 60 KB a
/// capture: room for some 660). The set grew from 16.7 MB at 70 scenarios to 24 MB, then 32 MB,
/// and to 33.7 MB with the round-35 scenarios (light_r35, world_r35, anim_r35, quick_spell_bar,
/// the new HUD and water views); 40 MB left headroom until round 68 (39.85 MB after the save
/// scenarios' own-save references, harness-r68); round 70's golden pass started references for the 88
/// scenarios that had none (they had never been approved), taking the set to 61.9 MB, so the budget
/// was 128 MB: the reviewed baseline of 0.2.1 (golden26) gives most captures a reference. Round 26's
/// triage (goldtriage72) filled it to 134.17 MB with 23 reviewed, correct references still left out
/// (relief, texture-swap and face scenarios), so the budget is 160 MB.
pub const BUDGET_BYTES: u64 = 160 * 1024 * 1024;

/// An 8-bit RGB picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Rgb {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }

    fn set(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        let i = (y * self.w + x) * 3;
        self.px[i..i + 3].copy_from_slice(&rgb);
    }
}

/// Decode a PNG to RGB (alpha is dropped).
pub fn load_png(path: &Path) -> Result<Rgb, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let data = &buf[..info.buffer_size().min(buf.len())];
    let mut px = Vec::with_capacity(w * h * 3);
    match info.color_type {
        png::ColorType::Rgb => px.extend_from_slice(data),
        png::ColorType::Rgba => {
            for c in data.chunks_exact(4) {
                px.extend_from_slice(&c[..3]);
            }
        }
        png::ColorType::Grayscale => {
            for g in data {
                px.extend_from_slice(&[*g, *g, *g]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for c in data.chunks_exact(2) {
                px.extend_from_slice(&[c[0], c[0], c[0]]);
            }
        }
        png::ColorType::Indexed => return Err(format!("{}: indexed PNG", path.display())),
    }
    if px.len() != w * h * 3 {
        return Err(format!("{}: short image data", path.display()));
    }
    Ok(Rgb { w, h, px })
}

/// Encode `img` as an RGB PNG.
pub fn save_png(path: &Path, img: &Rgb) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.w as u32, img.h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::High);
    enc.set_filter(png::Filter::Adaptive);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writer
        .write_image_data(&img.px)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Area-average `img` down (or up) to `w` x `h`.
pub fn resize(img: &Rgb, w: usize, h: usize) -> Rgb {
    if img.w == w && img.h == h {
        return img.clone();
    }
    // Horizontal pass into f32 rows, then vertical.
    let axis = |src_len: usize, dst_len: usize| -> Vec<Vec<(usize, f32)>> {
        let scale = src_len as f32 / dst_len as f32;
        (0..dst_len)
            .map(|d| {
                let (a, b) = (d as f32 * scale, (d + 1) as f32 * scale);
                let first = a.floor() as usize;
                let last = (b.ceil() as usize).min(src_len);
                let mut taps: Vec<(usize, f32)> = (first..last)
                    .map(|s| {
                        let lo = a.max(s as f32);
                        let hi = b.min((s + 1) as f32);
                        (s, (hi - lo).max(0.0))
                    })
                    .collect();
                let total: f32 = taps.iter().map(|t| t.1).sum();
                if total > 0.0 {
                    for t in &mut taps {
                        t.1 /= total;
                    }
                }
                taps
            })
            .collect()
    };
    let xs = axis(img.w, w);
    let ys = axis(img.h, h);
    let mut mid = vec![0f32; w * img.h * 3];
    for y in 0..img.h {
        for (x, taps) in xs.iter().enumerate() {
            for c in 0..3 {
                let mut acc = 0.0;
                for (sx, wt) in taps {
                    acc += f32::from(img.px[(y * img.w + sx) * 3 + c]) * wt;
                }
                mid[(y * w + x) * 3 + c] = acc;
            }
        }
    }
    let mut px = vec![0u8; w * h * 3];
    for (y, taps) in ys.iter().enumerate() {
        for x in 0..w {
            for c in 0..3 {
                let mut acc = 0.0;
                for (sy, wt) in taps {
                    acc += mid[(sy * w + x) * 3 + c] * wt;
                }
                px[(y * w + x) * 3 + c] = acc.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Rgb { w, h, px }
}

/// The stored size for a capture of `w` x `h`.
pub fn reference_size(w: usize, h: usize) -> (usize, usize) {
    let rw = REF_WIDTH.min(w.max(1));
    (
        rw,
        ((h * rw) as f32 / w.max(1) as f32).round().max(1.0) as usize,
    )
}

/// Snap every channel to the centre of its four-bit bucket: the reference's storage grid.
pub fn quantise(img: &mut Rgb) {
    for v in &mut img.px {
        *v = (*v & 0xF0) | 0x08;
    }
}

/// A capture as it is stored: downscaled, four bits a channel (the bucket centre; a smaller PNG,
/// and the exact comparison is on this grid).
pub fn to_reference(img: &Rgb) -> Rgb {
    let (w, h) = reference_size(img.w, img.h);
    let mut out = resize(img, w, h);
    quantise(&mut out);
    out
}

/// How a region is compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every stored pixel must be identical: the default.
    Exact,
    /// A pixel differs when its colour is outside what the reference had within `radius`
    /// pixels (widened by `pixel_tol`): the world shifted by a camera move or a figure further
    /// along passes, a drawn-over icon the reference did not have does not. Needs a steady
    /// camera (a scene that moves between runs flags its own terrain): a sidecar opts in with a
    /// reason.
    Local,
    /// A tile differs when the mean colour of its pixels differs by more than `tile_tol`; the
    /// share of differing tiles must stay under `max_frac`. A sidecar opts in with a reason.
    Tolerant,
    /// Not compared (a known non-deterministic capture). A sidecar opts in with a reason.
    Ignore,
}

/// A part of the frame with its own comparison. `rect` is in fractions of the frame
/// `[x0, y0, x1, y1]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub name: String,
    pub rect: [f32; 4],
    pub mode: Mode,
    /// `Local`: the largest per-channel difference that still counts as inside the
    /// neighbourhood.
    pub pixel_tol: u32,
    /// `Tolerant`: the largest mean-colour difference (sum over channels / 3) of a tile.
    pub tile_tol: u32,
    /// `Local`: how far (in reference pixels) the world may have moved.
    pub radius: usize,
    /// `Local` / `Tolerant`: the largest share of differing pixels (or tiles) that passes.
    pub max_frac: f32,
}

fn region(name: &str, rect: [f32; 4], mode: Mode) -> Region {
    let (pixel_tol, tile_tol, max_frac) = match mode {
        Mode::Exact => (0, 0, 0.0),
        Mode::Local => (36, 0, 0.004),
        Mode::Tolerant => (0, 48, 0.25),
        Mode::Ignore => (0, 0, 1.0),
    };
    Region {
        name: name.into(),
        rect,
        mode,
        pixel_tol,
        tile_tol,
        radius: 4,
        max_frac,
    }
}

/// The layout every capture is compared with unless its sidecar says otherwise: the five HUD
/// areas of the 1024x768 canvas (stretched over the window) and the 3-D view, **all exact**.
/// The region list is the HUD check: there is no mask, so no part of the HUD can be excluded.
pub fn default_regions() -> Vec<Region> {
    vec![
        // Fractions of the 1280x720 window; the 1024x768 canvas is stretched over it.
        region("resource-bar", [0.0, 0.0, 1.0, 0.055], Mode::Exact),
        region("avatar", [0.0, 0.0, 0.085, 0.125], Mode::Exact),
        region("portrait-panel", [0.0, 0.77, 0.18, 1.0], Mode::Exact),
        region("command-bar", [0.18, 0.915, 0.83, 1.0], Mode::Exact),
        region("minimap", [0.83, 0.77, 1.0, 1.0], Mode::Exact),
        region("view", [0.0, 0.0, 1.0, 1.0], Mode::Exact),
    ]
}

/// What a capture's sidecar says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sidecar {
    /// A known visible defect: the capture is not compared and is never approved.
    pub pending: Option<String>,
    /// Why this capture is not compared exactly (a `tolerant`, `local` or `ignore` region).
    pub reason: Option<String>,
    /// Replaces the default regions when present.
    pub regions: Option<Vec<Region>>,
}

impl Sidecar {
    /// A capture may only leave the exact comparison with a stated reason.
    fn validate(&self) -> Result<(), String> {
        if self.pending.is_some() {
            return Ok(());
        }
        let Some(regions) = &self.regions else {
            return Ok(());
        };
        let loose: Vec<&str> = regions
            .iter()
            .filter(|r| r.mode != Mode::Exact)
            .map(|r| r.name.as_str())
            .collect();
        if loose.is_empty() {
            return Ok(());
        }
        if self.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
            return Err(format!(
                "regions {} are not exact: the sidecar needs a \"reason\" saying why the capture \
                 is not deterministic",
                loose.join(", ")
            ));
        }
        Ok(())
    }
}

fn rect_of(v: &serde_json::Value) -> Option<[f32; 4]> {
    let a = v.as_array()?;
    let f = |i: usize| {
        a.get(i)
            .and_then(serde_json::Value::as_f64)
            .map(|x| x as f32)
    };
    Some([f(0)?, f(1)?, f(2)?, f(3)?])
}

/// Parse a sidecar. Region keys: `name`, `rect`, `mode` (`exact|local|tolerant|ignore`), and for
/// the non-exact modes the optional `pixel_tol`, `tile_tol`, `radius`, `max_frac`. `strict` is
/// accepted as the old name of `exact`; `hud` is refused (the mask is gone).
pub fn parse_sidecar(text: &str) -> Result<Sidecar, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let pending = v
        .get("pending")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let reason = v
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let regions = match v.get("regions").and_then(serde_json::Value::as_array) {
        None => None,
        Some(list) => {
            let mut out = Vec::new();
            for r in list {
                let name = r
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("region");
                let rect = r
                    .get("rect")
                    .and_then(rect_of)
                    .ok_or_else(|| format!("region {name}: rect needs four numbers"))?;
                let mode = match r.get("mode").and_then(serde_json::Value::as_str) {
                    Some("exact" | "strict") => Mode::Exact,
                    Some("local") => Mode::Local,
                    Some("tolerant") => Mode::Tolerant,
                    Some("ignore") => Mode::Ignore,
                    Some("hud") => {
                        return Err(format!(
                            "region {name}: the hud mask is gone; list the HUD area as an exact \
                             region"
                        ))
                    }
                    other => return Err(format!("region {name}: unknown mode {other:?}")),
                };
                let mut reg = region(name, rect, mode);
                let num = |key: &str| r.get(key).and_then(serde_json::Value::as_f64);
                if mode == Mode::Exact {
                    for key in ["pixel_tol", "tile_tol", "radius", "max_frac"] {
                        if num(key).is_some_and(|x| x != 0.0) {
                            return Err(format!(
                                "region {name}: an exact region takes no {key} (use a tolerant \
                                 mode with a reason)"
                            ));
                        }
                    }
                }
                if let Some(x) = num("pixel_tol") {
                    reg.pixel_tol = x as u32;
                }
                if let Some(x) = num("radius") {
                    reg.radius = x as usize;
                }
                if let Some(x) = num("tile_tol") {
                    reg.tile_tol = x as u32;
                }
                if let Some(x) = num("max_frac") {
                    reg.max_frac = x as f32;
                }
                out.push(reg);
            }
            Some(out)
        }
    };
    Ok(Sidecar {
        pending,
        reason,
        regions,
    })
}

/// One region's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionResult {
    pub name: String,
    /// Pixels (exact/local) or tiles (tolerant) that differ.
    pub bad: usize,
    /// Pixels or tiles that were compared.
    pub total: usize,
    /// The share of pixels (strict) or tiles (tolerant) that differ.
    pub frac: f32,
    pub limit: f32,
    pub failed: bool,
    pub mode: Mode,
}

impl RegionResult {
    /// A line for the run's summary: the count for an exact region, the share for a tolerant one.
    pub fn describe(&self) -> String {
        match self.mode {
            Mode::Exact => format!(
                "{} {} of {} pixel(s) differ",
                self.name, self.bad, self.total
            ),
            Mode::Local => format!(
                "{} {} of {} pixel(s) differ",
                self.name, self.bad, self.total
            ),
            Mode::Tolerant => format!(
                "{} {:.1}% > {:.1}%",
                self.name,
                self.frac * 100.0,
                self.limit * 100.0
            ),
            Mode::Ignore => format!("{} ignored", self.name),
        }
    }
}

/// The comparison of one capture.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub regions: Vec<RegionResult>,
    /// Per-pixel flag: this pixel is in a failing region's difference.
    pub marks: Vec<bool>,
}

impl Comparison {
    pub fn failed(&self) -> bool {
        self.regions.iter().any(|r| r.failed)
    }
}

/// Compare `current` with `reference`; both must have the reference's size (`check_capture`
/// resizes and quantises the capture first).
pub fn compare(reference: &Rgb, current: &Rgb, regions: &[Region]) -> Result<Comparison, String> {
    if reference.w != current.w || reference.h != current.h {
        return Err(format!(
            "size mismatch: reference {}x{}, capture {}x{}",
            reference.w, reference.h, current.w, current.h
        ));
    }
    let (w, h) = (reference.w, reference.h);
    // The region each pixel belongs to: the first that contains it.
    let owner = |x: usize, y: usize| -> Option<usize> {
        let (fx, fy) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
        regions
            .iter()
            .position(|r| fx >= r.rect[0] && fx < r.rect[2] && fy >= r.rect[1] && fy < r.rect[3])
    };
    let mut marks = vec![false; w * h];
    let mut results = Vec::new();
    let owners: Vec<Option<usize>> = (0..w * h).map(|i| owner(i % w, i / w)).collect();
    // A sidecar that leaves a strip out of every region would silently stop checking it.
    let uncovered = owners.iter().filter(|o| o.is_none()).count();
    if uncovered > 0 {
        return Err(format!(
            "{uncovered} of {} pixel(s) are in no region: list an exact region for the whole \
             frame (or an `ignore` region with a reason)",
            w * h
        ));
    }
    for (ri, reg) in regions.iter().enumerate() {
        if reg.mode == Mode::Ignore {
            continue;
        }
        let mut total = 0usize;
        let mut bad = 0usize;
        match reg.mode {
            Mode::Exact => {
                for y in 0..h {
                    for x in 0..w {
                        if owners[y * w + x] != Some(ri) {
                            continue;
                        }
                        total += 1;
                        if reference.at(x, y) != current.at(x, y) {
                            bad += 1;
                            marks[y * w + x] = true;
                        }
                    }
                }
            }
            Mode::Local => {
                let r = reg.radius;
                let tol = reg.pixel_tol as i32;
                for y in 0..h {
                    for x in 0..w {
                        if owners[y * w + x] != Some(ri) {
                            continue;
                        }
                        total += 1;
                        let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
                        let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
                        let cur = current.at(x, y);
                        let mut outside = false;
                        for c in 0..3 {
                            let (mut lo, mut hi) = (255i32, 0i32);
                            for yy in y0..=y1 {
                                for xx in x0..=x1 {
                                    let v = i32::from(reference.at(xx, yy)[c]);
                                    lo = lo.min(v);
                                    hi = hi.max(v);
                                }
                            }
                            let v = i32::from(cur[c]);
                            if v < lo - tol || v > hi + tol {
                                outside = true;
                            }
                        }
                        if outside {
                            bad += 1;
                            marks[y * w + x] = true;
                        }
                    }
                }
            }
            Mode::Tolerant => {
                let (tx, ty) = (w.div_ceil(TILE), h.div_ceil(TILE));
                for j in 0..ty {
                    for i in 0..tx {
                        let mut n = 0u32;
                        let (mut ra, mut ca) = ([0u32; 3], [0u32; 3]);
                        let mut cells = Vec::new();
                        for y in (j * TILE)..((j + 1) * TILE).min(h) {
                            for x in (i * TILE)..((i + 1) * TILE).min(w) {
                                if owners[y * w + x] != Some(ri) {
                                    continue;
                                }
                                n += 1;
                                cells.push(y * w + x);
                                for c in 0..3 {
                                    ra[c] += u32::from(reference.at(x, y)[c]);
                                    ca[c] += u32::from(current.at(x, y)[c]);
                                }
                            }
                        }
                        // A sliver of a tile at a region's edge says little.
                        if n < (TILE * TILE / 4) as u32 {
                            continue;
                        }
                        total += 1;
                        let d: u32 =
                            (0..3).map(|c| (ra[c] / n).abs_diff(ca[c] / n)).sum::<u32>() / 3;
                        if d > reg.tile_tol {
                            bad += 1;
                            for k in cells {
                                marks[k] = true;
                            }
                        }
                    }
                }
            }
            Mode::Ignore => {}
        }
        let frac = if total == 0 {
            0.0
        } else {
            bad as f32 / total as f32
        };
        results.push(RegionResult {
            name: reg.name.clone(),
            bad,
            total,
            frac,
            limit: reg.max_frac,
            failed: bad > 0 && (reg.mode == Mode::Exact || frac > reg.max_frac),
            mode: reg.mode,
        });
    }
    Ok(Comparison {
        regions: results,
        marks,
    })
}

/// The picture written for a failing capture: reference | current | current with the differing
/// pixels and tiles in red.
pub fn diff_image(reference: &Rgb, current: &Rgb, cmp: &Comparison) -> Rgb {
    let (w, h) = (reference.w, reference.h);
    let mut px = vec![0u8; w * 3 * h * 3];
    for y in 0..h {
        for x in 0..w {
            let marked = cmp.marks[y * w + x];
            let cur = current.at(x, y);
            let overlay = if marked {
                [255, cur[1] / 4, 0]
            } else {
                [cur[0] / 2, cur[1] / 2, cur[2] / 2]
            };
            for (panel, rgb) in [reference.at(x, y), cur, overlay].into_iter().enumerate() {
                let o = (y * w * 3 + panel * w + x) * 3;
                px[o..o + 3].copy_from_slice(&rgb);
            }
        }
    }
    Rgb { w: w * 3, h, px }
}

/// Three seeded pictures for the self-test: a reference with a HUD frame and a glyph, the same
/// with **one** pixel of the glyph changed, and the same with a figure moved in the 3-D view.
pub fn seeded_pictures() -> (Rgb, Rgb, Rgb) {
    let mut reference = Rgb {
        w: 320,
        h: 180,
        px: (0..320 * 180).flat_map(|_| [90, 120, 60]).collect(),
    };
    let paint = |img: &mut Rgb, rect: [f32; 4], rgb: [u8; 3]| {
        for y in 0..img.h {
            for x in 0..img.w {
                let (fx, fy) = (x as f32 / img.w as f32, y as f32 / img.h as f32);
                if fx >= rect[0] && fx < rect[2] && fy >= rect[1] && fy < rect[3] {
                    img.set(x, y, rgb);
                }
            }
        }
    };
    // The HUD frame at the bottom, and a small bright glyph inside the command bar.
    paint(&mut reference, [0.0, 0.8, 1.0, 1.0], [40, 30, 20]);
    paint(&mut reference, [0.5, 0.94, 0.52, 0.97], [250, 250, 250]);
    let mut one_pixel = reference.clone();
    one_pixel.set(161, 171, [40, 30, 20]);
    let mut moved = reference.clone();
    paint(&mut moved, [0.4, 0.3, 0.45, 0.45], [20, 20, 20]);
    (reference, one_pixel, moved)
}

// ---- the scenario runs ------------------------------------------------------------------

/// Where the references live.
pub fn golden_dir(rust_root: &Path) -> PathBuf {
    rust_root
        .join("apps")
        .join("openforce")
        .join("scenarios")
        .join("golden")
}

/// The captures of one run: `(key, path)`, the key being the name with the `NN_` order prefix
/// dropped (a repeated name gets `#2`, `#3`), in step order. `final` and `failure` closing
/// captures are not part of the golden set.
pub fn run_captures(run_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(run_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("png"))
        .filter(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit))
        })
        .collect();
    files.sort();
    let stems: Vec<String> = files
        .iter()
        .map(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    let keys = capture_keys(&stems.iter().map(String::as_str).collect::<Vec<_>>());
    files
        .into_iter()
        .zip(keys)
        .filter_map(|(p, k)| k.map(|k| (k, p)))
        .collect()
}

/// The golden key of each capture file (name or stem, in step order): the name with the `NN_`
/// order prefix dropped, a repeated name getting `#2`, `#3`; `None` for the closing `final` and
/// `failure` captures, which are not part of the golden set.
pub fn capture_keys(files: &[&str]) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = Vec::with_capacity(files.len());
    for f in files {
        let stem = f.trim_end_matches(".png");
        let name = stem.split_once('_').map_or(stem, |(_, n)| n);
        if name == "final" || name == "failure" {
            out.push(None);
            continue;
        }
        let seen = out
            .iter()
            .flatten()
            .filter(|k| k.as_str() == name || k.starts_with(&format!("{name}#")))
            .count();
        out.push(Some(if seen == 0 {
            name.to_string()
        } else {
            format!("{name}#{}", seen + 1)
        }));
    }
    out
}

fn sidecar_path(golden: &Path, scenario: &str, key: &str) -> PathBuf {
    golden.join(scenario).join(format!("{key}.json"))
}

fn reference_path(golden: &Path, scenario: &str, key: &str) -> PathBuf {
    golden.join(scenario).join(format!("{key}.png"))
}

fn read_sidecar(golden: &Path, scenario: &str, key: &str) -> Result<Sidecar, String> {
    let read = |p: PathBuf| -> Result<Option<Sidecar>, String> {
        if !p.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        parse_sidecar(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let mut own = read(sidecar_path(golden, scenario, key))?.unwrap_or_default();
    // `_default.json` in the scenario's folder gives every capture of it its regions and reason.
    if own.regions.is_none() || own.reason.is_none() {
        if let Some(default) = read(golden.join(scenario).join("_default.json"))? {
            if own.regions.is_none() {
                own.regions = default.regions;
            }
            if own.reason.is_none() {
                own.reason = default.reason;
            }
        }
    }
    own.validate()
        .map_err(|e| format!("{}: {e}", sidecar_path(golden, scenario, key).display()))?;
    Ok(own)
}

/// The outcome of one capture.
#[derive(Debug)]
pub enum CaptureVerdict {
    Ok,
    /// Marked pending in the sidecar: not compared.
    Pending(String),
    /// A capture whose sidecar chooses `ignore`: reported with its reason, not compared.
    Ignored(String),
    Differs(Vec<RegionResult>, Option<PathBuf>),
    /// No approved reference.
    Unapproved,
    Error(String),
}

/// Compare one capture with its reference; a failing one writes `diff_<key>.png` into `run_dir`.
pub fn check_capture(
    golden: &Path,
    scenario: &str,
    key: &str,
    capture: &Path,
    run_dir: &Path,
) -> CaptureVerdict {
    check_capture_with(golden, scenario, key, capture, run_dir, &default_regions())
}

/// The whole frame exact: the editor draws no HUD, so a capture of it is one region.
pub fn editor_regions() -> Vec<Region> {
    vec![region("frame", [0.0, 0.0, 1.0, 1.0], Mode::Exact)]
}

/// `check_capture` with the regions a sidecar does not name: the game's HUD areas by default, the
/// whole editor frame for `cargo xtask editor-scenarios`.
pub fn check_capture_with(
    golden: &Path,
    scenario: &str,
    key: &str,
    capture: &Path,
    run_dir: &Path,
    fallback: &[Region],
) -> CaptureVerdict {
    let sidecar = match read_sidecar(golden, scenario, key) {
        Ok(s) => s,
        Err(e) => return CaptureVerdict::Error(e),
    };
    if let Some(why) = sidecar.pending {
        return CaptureVerdict::Pending(why);
    }
    let ref_path = reference_path(golden, scenario, key);
    if !ref_path.is_file() {
        return CaptureVerdict::Unapproved;
    }
    let (reference, current) = match (load_png(&ref_path), load_png(capture)) {
        (Ok(r), Ok(c)) => (r, c),
        (Err(e), _) | (_, Err(e)) => return CaptureVerdict::Error(e),
    };
    let mut current = resize(&current, reference.w, reference.h);
    quantise(&mut current);
    let regions = sidecar.regions.unwrap_or_else(|| fallback.to_vec());
    let cmp = match compare(&reference, &current, &regions) {
        Ok(c) => c,
        Err(e) => return CaptureVerdict::Error(e),
    };
    if !cmp.failed() {
        if regions.iter().all(|r| r.mode == Mode::Ignore) {
            return CaptureVerdict::Ignored(
                sidecar
                    .reason
                    .unwrap_or_else(|| "every region is ignored".into()),
            );
        }
        return CaptureVerdict::Ok;
    }
    let diff = run_dir.join(format!("diff_{key}.png"));
    let written = save_png(&diff, &diff_image(&reference, &current, &cmp))
        .ok()
        .map(|()| diff);
    CaptureVerdict::Differs(
        cmp.regions.into_iter().filter(|r| r.failed).collect(),
        written,
    )
}

/// Approve the captures of `run_dir` as `scenario`'s references. Pending captures are skipped.
/// Returns the keys written and the keys skipped as pending.
pub fn approve(
    golden: &Path,
    scenario: &str,
    run_dir: &Path,
) -> Result<(Vec<String>, Vec<String>), String> {
    let captures = run_captures(run_dir);
    if captures.is_empty() {
        return Err(format!("no captures in {}", run_dir.display()));
    }
    let dir = golden.join(scenario);
    // Start from the captures of this run: a reference no capture matches any more goes.
    let keep: Vec<&str> = captures.iter().map(|(k, _)| k.as_str()).collect();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if p.extension().and_then(|x| x.to_str()) == Some("png") && !keep.contains(&stem) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let (mut written, mut pending) = (Vec::new(), Vec::new());
    for (key, path) in &captures {
        if read_sidecar(golden, scenario, key)?.pending.is_some() {
            // A pending capture has no approved picture.
            let _ = std::fs::remove_file(reference_path(golden, scenario, key));
            pending.push(key.clone());
            continue;
        }
        let img = load_png(path)?;
        save_png(&reference_path(golden, scenario, key), &to_reference(&img))?;
        written.push(key.clone());
    }
    Ok((written, pending))
}

/// Approve only the captures named by `keys` of `run_dir` as `scenario`'s references: the listed
/// ones are written (their stored picture replaced), every other reference stays as it is, and
/// a listed capture's `pending` mark is dropped (the decision to approve it is the list's).
/// Returns the keys written and the keys the run has no capture for.
pub fn approve_listed(
    golden: &Path,
    scenario: &str,
    run_dir: &Path,
    keys: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    let captures = run_captures(run_dir);
    let (mut written, mut missing) = (Vec::new(), Vec::new());
    for key in keys {
        let Some((_, path)) = captures.iter().find(|(k, _)| k == key) else {
            missing.push(key.clone());
            continue;
        };
        let img = load_png(path)?;
        save_png(&reference_path(golden, scenario, key), &to_reference(&img))?;
        drop_pending(&sidecar_path(golden, scenario, key))?;
        written.push(key.clone());
    }
    Ok((written, missing))
}

/// Remove the `pending` entry of a sidecar; a sidecar left empty is deleted.
fn drop_pending(path: &Path) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(object) = value.as_object_mut() else {
        return Ok(());
    };
    if object.remove("pending").is_none() {
        return Ok(());
    }
    if object.is_empty() {
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        std::fs::write(path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The captures a `--list` file names, by scenario: lines `scenario,capture` (a header line
/// `scenario,capture,...` and further columns are allowed, blank lines are skipped).
pub fn parse_approve_list(text: &str) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for line in text.lines() {
        let mut cols = line.split(',').map(|c| c.trim().trim_matches('"'));
        let (Some(scenario), Some(key)) = (cols.next(), cols.next()) else {
            continue;
        };
        if scenario.is_empty() || key.is_empty() || (scenario == "scenario" && key == "capture") {
            continue;
        }
        out.entry(scenario.to_string())
            .or_default()
            .push(key.to_string());
    }
    out
}

/// The bytes of all references under `golden`.
pub fn total_bytes(golden: &Path) -> u64 {
    fn walk(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let p = e.path();
                if p.is_dir() {
                    walk(&p)
                } else {
                    e.metadata().map_or(0, |m| m.len())
                }
            })
            .sum()
    }
    walk(golden)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, rgb: [u8; 3]) -> Rgb {
        Rgb {
            w,
            h,
            px: (0..w * h).flat_map(|_| rgb).collect(),
        }
    }

    fn fill(img: &mut Rgb, rect: [f32; 4], rgb: [u8; 3]) {
        for y in 0..img.h {
            for x in 0..img.w {
                let (fx, fy) = (x as f32 / img.w as f32, y as f32 / img.h as f32);
                if fx >= rect[0] && fx < rect[2] && fy >= rect[1] && fy < rect[3] {
                    img.set(x, y, rgb);
                }
            }
        }
    }

    #[test]
    fn an_identical_capture_passes() {
        let a = flat(320, 180, [90, 120, 60]);
        assert!(!compare(&a, &a, &default_regions()).unwrap().failed());
    }

    #[test]
    fn a_single_changed_hud_pixel_fails() {
        let (reference, one_pixel, _) = seeded_pictures();
        let cmp = compare(&reference, &one_pixel, &default_regions()).unwrap();
        assert!(cmp.failed());
        let r = cmp
            .regions
            .iter()
            .find(|r| r.name == "command-bar")
            .expect("the planted pixel is in the command bar");
        assert_eq!(r.bad, 1);
        assert!(r.describe().contains("1 of"));
    }

    #[test]
    fn a_single_changed_view_pixel_fails() {
        let a = flat(320, 180, [90, 120, 60]);
        let mut b = a.clone();
        b.set(10, 60, [0, 0, 0]);
        let cmp = compare(&a, &b, &default_regions()).unwrap();
        let r = cmp
            .regions
            .iter()
            .find(|r| r.name == "view")
            .expect("the planted pixel is in the view");
        assert!(r.failed);
        assert_eq!(r.bad, 1);
    }

    #[test]
    fn a_moved_figure_fails_the_exact_view() {
        let (reference, _, moved) = seeded_pictures();
        let cmp = compare(&reference, &moved, &default_regions()).unwrap();
        assert!(cmp.regions.iter().any(|r| r.failed && r.name == "view"));
    }

    #[test]
    fn a_tolerant_opt_in_still_passes_a_moved_figure() {
        let a = flat(320, 180, [90, 120, 60]);
        let mut moved = a.clone();
        fill(&mut moved, [0.4, 0.3, 0.45, 0.45], [20, 20, 20]);
        let regions = vec![region("view", [0.0, 0.0, 1.0, 1.0], Mode::Tolerant)];
        assert!(!compare(&a, &moved, &regions).unwrap().failed());
        let mut dark = a.clone();
        fill(&mut dark, [0.0, 0.1, 1.0, 0.7], [0, 0, 0]);
        assert!(compare(&a, &dark, &regions).unwrap().failed());
    }

    #[test]
    fn ignore_regions_are_not_compared() {
        let a = flat(160, 90, [0, 0, 0]);
        let mut b = a.clone();
        fill(&mut b, [0.0, 0.0, 0.5, 0.5], [255, 255, 255]);
        let regions = vec![
            region("clock", [0.0, 0.0, 0.5, 0.5], Mode::Ignore),
            region("rest", [0.0, 0.0, 1.0, 1.0], Mode::Exact),
        ];
        assert!(!compare(&a, &b, &regions).unwrap().failed());
    }

    #[test]
    fn regions_must_cover_the_whole_frame() {
        let a = flat(160, 90, [0, 0, 0]);
        let half = vec![region("left", [0.0, 0.0, 0.5, 1.0], Mode::Exact)];
        assert!(compare(&a, &a, &half).is_err());
        let all = vec![region("screen", [0.0, 0.0, 1.0, 1.0], Mode::Exact)];
        assert!(compare(&a, &a, &all).is_ok());
    }

    #[test]
    fn the_sidecar_parses_pending_and_regions() {
        let s = parse_sidecar(
            r#"{"pending":"extra indicators","regions":[{"name":"a","rect":[0,0,1,1],"mode":"exact"}]}"#,
        )
        .unwrap();
        assert_eq!(s.pending.as_deref(), Some("extra indicators"));
        let r = s.regions.unwrap();
        assert_eq!(r[0].mode, Mode::Exact);
        assert!(parse_sidecar(r#"{"regions":[{"rect":[0,0,1],"mode":"exact"}]}"#).is_err());
    }

    #[test]
    fn a_tolerant_sidecar_needs_a_reason() {
        let loose =
            parse_sidecar(r#"{"regions":[{"name":"view","rect":[0,0,1,1],"mode":"tolerant"}]}"#)
                .unwrap();
        assert!(loose.validate().is_err());
        let explained = parse_sidecar(
            r#"{"reason":"the intro video decodes in wall time","regions":[{"name":"screen","rect":[0,0,1,1],"mode":"ignore"}]}"#,
        )
        .unwrap();
        assert!(explained.validate().is_ok());
    }

    #[test]
    fn an_exact_region_takes_no_tolerance() {
        assert!(parse_sidecar(
            r#"{"regions":[{"name":"a","rect":[0,0,1,1],"mode":"exact","pixel_tol":48}]}"#
        )
        .is_err());
        assert!(parse_sidecar(
            r#"{"regions":[{"name":"a","rect":[0,0,1,1],"mode":"strict","max_frac":0.01}]}"#
        )
        .is_err());
    }

    #[test]
    fn the_hud_mode_is_refused() {
        assert!(
            parse_sidecar(r#"{"regions":[{"name":"a","rect":[0,0,1,1],"mode":"hud"}]}"#).is_err()
        );
    }

    #[test]
    fn resizing_averages_and_keeps_flat_colours() {
        let a = flat(1024, 768, [10, 200, 30]);
        let (w, h) = reference_size(a.w, a.h);
        assert_eq!((w, h), (320, 240));
        let r = resize(&a, w, h);
        assert_eq!(r.at(5, 5), [10, 200, 30]);
    }

    #[test]
    fn a_reference_is_stored_on_the_four_bit_grid() {
        let a = flat(8, 8, [10, 200, 30]);
        let r = to_reference(&a);
        assert!(r.px.iter().all(|v| v & 0x0F == 0x08));
        assert_eq!(r.at(0, 0), [0x08, 0xC8, 0x18]);
    }

    #[test]
    fn capture_keys_drop_the_order_prefix() {
        let dir = std::env::temp_dir().join(format!("golden-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["01_menu.png", "02_menu.png", "03_final.png", "log.json"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let keys: Vec<String> = run_captures(&dir).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, vec!["menu".to_string(), "menu#2".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_listed_approval_writes_only_the_listed_captures() {
        let dir = std::env::temp_dir().join(format!("golden-list-{}", std::process::id()));
        let (run, gold) = (dir.join("run"), dir.join("gold"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(gold.join("s")).unwrap();
        for (f, c) in [("01_a.png", 10u8), ("02_b.png", 200), ("03_c.png", 90)] {
            save_png(&run.join(f), &flat(8, 8, [c, c, c])).unwrap();
        }
        // `b` keeps its old reference; `c` is pending with a second field; `a` is pending alone.
        let old = to_reference(&flat(8, 8, [250, 0, 0]));
        save_png(&gold.join("s").join("b.png"), &old).unwrap();
        std::fs::write(gold.join("s").join("a.json"), r#"{"pending": "why"}"#).unwrap();
        std::fs::write(
            gold.join("s").join("c.json"),
            r#"{"pending": "why", "reason": "kept"}"#,
        )
        .unwrap();
        let keys = vec!["a".to_string(), "c".to_string(), "zz".to_string()];
        let (written, missing) = approve_listed(&gold, "s", &run, &keys).unwrap();
        assert_eq!(written, vec!["a".to_string(), "c".to_string()]);
        assert_eq!(missing, vec!["zz".to_string()]);
        assert_eq!(load_png(&gold.join("s").join("b.png")).unwrap(), old);
        assert!(gold.join("s").join("a.png").is_file());
        assert!(!gold.join("s").join("a.json").exists());
        let c = std::fs::read_to_string(gold.join("s").join("c.json")).unwrap();
        assert!(c.contains("kept") && !c.contains("pending"), "{c}");
        let list = parse_approve_list("scenario,capture,verdict\ns,a,ok\n\"s\",\"b#2\"\nt,x\n");
        assert_eq!(list["s"], vec!["a".to_string(), "b#2".to_string()]);
        assert_eq!(list["t"], vec!["x".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repeated_capture_name_keeps_its_suffix() {
        let keys = capture_keys(&["01_menu.png", "02_menu.png", "03_final.png", "04_menu.png"]);
        assert_eq!(
            keys,
            vec![
                Some("menu".to_string()),
                Some("menu#2".to_string()),
                None,
                Some("menu#3".to_string())
            ]
        );
    }
}
