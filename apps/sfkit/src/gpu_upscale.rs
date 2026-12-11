// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPU backend of `assets.convert`'s `hd_upscale`: Real-ESRGAN (`realesrgan-ncnn-vulkan`, the
//! standalone tool `tools/upscale/upscale.py setup` places under `<gamedata>/tools/realesrgan`)
//! run as a child process, one launch per chunk of textures.
//!
//! The rules are those of `tools/upscale` (its README): the executable always runs at its native
//! `-s 4` (the x4 models misplace tiles at other scales) and the wanted factor is reached by a
//! Lanczos resample of the result. The class table is [`recipe_of`] (owner 2026-12-06, from the
//! `upscale31` measurement): `4xLSDIRCompact C3` for every class, a 50:50 blend of that model and
//! Lanczos for `equipment` (its dithered art keeps its grain without the pattern the model draws
//! in it), and no model for the UI-like classes. Font and UI atlases, cube maps, tiny sources
//! (< 32 px) and sources that would pass the 2048 px cap are not upscaled; terrain and water are
//! wrap-padded so they stay seamless; the colour under transparent texels is bled outward before
//! the pass; the 4 x 4 block grid of a compressed source is smoothed first (`deblock`) so the
//! sharpening model does not turn its quantisation steps into visible tiles; RGB and alpha go
//! through the model separately; normal maps (decided from the texels)
//! are renormalised, every other result has its colour brought back to the source
//! (`assets_convert::restore_source_colour`). A result that is not
//! registered to its source is refused. Without the tool, without the model, without a Vulkan
//! device, or with the CPU forced, the caller keeps its Lanczos path.

// The pixel loops index within sizes they validated first (`prepare` checks the buffer length;
// `combine` checks the tool's output size); an input never reaches a bare index unchecked.
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The executable's name under `<gamedata>/tools/realesrgan`.
const EXE_NAME: &str = "realesrgan-ncnn-vulkan.exe";
/// The scale the executable runs at.
const EXE_SCALE: u32 = 4;
/// Textures per launch of the tool.
const CHUNK: usize = 64;
/// Output cap in pixels on the longest side (tools/upscale `MAX_OUTPUT`).
const MAX_OUTPUT: u32 = 2048;
/// Sources under this longest side are utility textures (tools/upscale `MIN_SOURCE`).
const MIN_SOURCE: u32 = 32;
/// Wrap padding of a tiling texture, in source pixels.
const TILE_PAD: u32 = 16;
/// Bleed iterations of the colour under transparent texels.
const ALPHA_BLEED: u32 = 4;
/// Largest accepted mean difference of source and result at 64 x 64, over the visible texels.
const REGISTRATION_LIMIT: f32 = 16.0;
/// The model the setup upscales with (owner 2026-12-06, from the `upscale31` measurement): 4x LSDIR
/// Compact C3 (CC-BY-4.0, by Helaman). The setup downloads it (`openforce-setup`'s `tools.rs`);
/// this module finds it beside the executable and names it in the ids an HD entry records.
pub const MODEL: &str = "4xLSDIRCompactC3";
/// The upscaler id of an HD source the model made. It names the model: a folder upscaled with
/// another model is rebuilt once (the per-output staleness of `assets_convert::upscale_is_stale`).
pub const RECIPE_ID: &str = "realesrgan-4xlsdircompactc3";
/// The upscaler id of an HD source the 50:50 model/Lanczos blend made (the `equipment` class).
pub const RECIPE_ID_BLEND: &str = "realesrgan-4xlsdircompactc3-blend";
/// The id every Real-ESRGAN source before the model was named recorded (`realesrgan`, the old
/// x4plus/anime models): stale once when the model can run (owner 2026-12-06).
pub const LEGACY_ID: &str = "realesrgan";
/// The release of the upscaler the tool folder ships (xtask/src/package.rs pins the archive).
const TOOL_RELEASE: &str = "realesrgan-0.2.5.0";
/// The id an HD source records when the GPU pass was refused for it (the Lanczos result is what
/// was written): the pass is not attempted again until the tool changes, so a source the model
/// cannot register is not run through the GPU on every setup run.
pub const REFUSED: &str = "gpu-refused";

/// The located tool.
#[derive(Clone, Debug)]
pub struct Tool {
    pub exe: PathBuf,
    pub models: PathBuf,
}

impl Tool {
    /// The tool's identity as a stamp: its release, the executable's length and every model
    /// file's name and length. A recorded refusal is retried only when this changes (a repacked
    /// tool, a different model set); the lengths move when the shipped download does.
    pub fn version(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Ok(meta) = std::fs::metadata(&self.exe) {
            parts.push(format!("{}:{}", EXE_NAME, meta.len()));
        }
        let mut models: Vec<(String, u64)> = std::fs::read_dir(&self.models)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        Some((name, e.metadata().ok()?.len()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        models.sort();
        for (name, len) in models {
            parts.push(format!("{name}:{len}"));
        }
        format!(
            "{TOOL_RELEASE}-{:016x}",
            sf_assets::bc_encode::fnv1a64(parts.join("|").as_bytes())
        )
    }
}

/// The backend one run uses.
#[derive(Clone, Debug)]
pub enum Backend {
    /// Real-ESRGAN on the GPU.
    Gpu(Tool),
    /// The Lanczos resampler, with the reason the GPU was not used.
    Lanczos(String),
}

impl Backend {
    /// One line for the log.
    pub fn describe(&self) -> String {
        self.machine().label
    }

    /// The backend as a progress line states it: whether the GPU did the work and the line for
    /// the setup's log.
    pub fn machine(&self) -> crate::jobs::Machine {
        match self {
            Backend::Gpu(tool) => crate::jobs::Machine {
                gpu: true,
                label: format!("Real-ESRGAN on the GPU ({})", tool.exe.display()),
            },
            Backend::Lanczos(why) => crate::jobs::Machine {
                gpu: false,
                label: format!("Lanczos on the CPU ({why})"),
            },
        }
    }
}

/// Where the tool lives for a gamedata folder, when it is complete: the executable and the model
/// the class table asks for. A folder that holds another model (an older download) is no tool for
/// this build, so the caller falls back to Lanczos and says why instead of failing every texture.
pub fn find_tool(gamedata: &Path) -> Option<Tool> {
    let dir = gamedata.join("tools").join("realesrgan");
    let exe = dir.join(EXE_NAME);
    let models = dir.join("models");
    let has_model = models.join(format!("{MODEL}.param")).is_file()
        && models.join(format!("{MODEL}.bin")).is_file();
    (exe.is_file() && has_model).then_some(Tool { exe, models })
}

/// The backend decision: the tool must exist with the model, the CPU must not be forced, and
/// `probe` (a Vulkan device answered) must say yes. `probe` runs only when the first two allow
/// the GPU.
pub fn choose_backend(
    tool: Option<Tool>,
    force_cpu: bool,
    probe: impl FnOnce(&Tool) -> bool,
) -> Backend {
    if force_cpu {
        return Backend::Lanczos("CPU forced".into());
    }
    let Some(tool) = tool else {
        return Backend::Lanczos(format!(
            "no Real-ESRGAN tool with the {MODEL} model under tools/realesrgan"
        ));
    };
    if probe(&tool) {
        Backend::Gpu(tool)
    } else {
        Backend::Lanczos("no Vulkan device answered".into())
    }
}

/// Run one tiny image through the tool; a Vulkan device answers, else it fails.
pub fn vulkan_probe(tool: &Tool, work: &Path) -> bool {
    let _ = std::fs::create_dir_all(work);
    let input = work.join("probe_in.png");
    let output = work.join("probe_out.png");
    let Ok(png) = encode_png_rgb(&[0u8; 16 * 16 * 3], 16, 16) else {
        return false;
    };
    if std::fs::write(&input, png).is_err() {
        return false;
    }
    let status = Command::new(&tool.exe)
        .arg("-i")
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .args(["-s", "2", "-n", MODEL, "-m"])
        .arg(&tool.models)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(status, Ok(s) if s.success()) && output.is_file()
}

/// Whether the texture of a `texture/...` key repeats across a surface (terrain, water): it is
/// wrap-padded for the model and its colour restoration wraps (ASSETS-02-CR1).
pub fn is_tiling_key(key: &str) -> bool {
    matches!(class_of(key), "terrain" | "water")
}

/// The texture class of a `texture/...` key's file name (tools/upscale `classify`).
fn class_of(key: &str) -> &'static str {
    let rel = key
        .strip_prefix("texture/")
        .unwrap_or(key)
        .to_ascii_lowercase();
    let name = rel.rsplit('/').next().unwrap_or(&rel);
    if name.starts_with("font_") {
        "font"
    } else if name.starts_with("ui_") {
        "ui"
    } else if format!("/{rel}").contains("/terrain/") || name.starts_with("landscape_") {
        "terrain"
    } else if format!("/{rel}").contains("/water/") || name.starts_with("wm_") {
        "water"
    } else if name.starts_with("equipment_") {
        "equipment"
    } else if name.starts_with("figure_") {
        "figure"
    } else if name.starts_with("effect_") {
        "effect"
    } else {
        "other"
    }
}

/// How a texture class is upscaled (owner 2026-12-06, from the `upscale31` measurement).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipe {
    /// The model at its native x4.
    Model(&'static str),
    /// The CPU Lanczos resampler, no model: the UI-like classes keep the rule they have (no ML;
    /// `skip_reason` keeps their atlases out of the pass as before).
    Lanczos,
    /// Half the model and half the Lanczos resize: the equipment's dithered art keeps its grain
    /// without the maze the model draws in the dither.
    Blend(&'static str),
}

/// The recipe of a class. The model everywhere (grounds, buildings, figures, effects, nature and
/// props), a 50:50 blend for equipment, no model for the UI atlases.
pub fn recipe_of(class: &str) -> Recipe {
    match class {
        "font" | "ui" => Recipe::Lanczos,
        // Figures too (owner 2026-12-06): the pure model speckles their cloth and edges.
        "equipment" | "figure" => Recipe::Blend(MODEL),
        _ => Recipe::Model(MODEL),
    }
}

/// The model a class runs through, when it runs one.
fn model_of(class: &str) -> Option<&'static str> {
    match recipe_of(class) {
        Recipe::Model(model) | Recipe::Blend(model) => Some(model),
        Recipe::Lanczos => None,
    }
}

/// The upscaler id an HD entry records for a source this pass made from `key`: the model alone or
/// the blend. `assets_convert` writes it into the entry's recipe.
pub fn upscale_id(key: &str) -> &'static str {
    match recipe_of(class_of(key)) {
        Recipe::Blend(_) => RECIPE_ID_BLEND,
        _ => RECIPE_ID,
    }
}

/// The factor of the HD source a run writes: the upscale over its halving (`4/2` writes x2).
/// This is what the output cap is judged by (`ASSETS-02-R33-hdpack33-1`).
pub fn output_factor(upscale: u32, downscale: u32) -> u32 {
    upscale / downscale.max(1)
}

/// Whether the key is a ground's picture: its alpha is the blend strip, so the colour under a zero
/// alpha is drawn and is neither bled over nor left out of the restoration (ASSETS-02-R33-hdpack33-2).
fn is_ground_key(key: &str) -> bool {
    sf_assets::curated_textures::is_ground_stem(&sf_assets::curated_textures::texture_stem(key))
}

/// Why a texture is not upscaled by the GPU pass (tools/upscale's skip rules), if it is not.
/// `factor` is the run's [`output_factor`]: the cap applies to the **result** (`longest * factor`),
/// not to a fixed x2 - a 1,024 px source is at the cap for x2 and over it for x4/x8 (owner 11-27).
pub fn skip_reason(key: &str, w: u32, h: u32, factor: u32) -> Option<&'static str> {
    let class = class_of(key);
    let name = key.rsplit('/').next().unwrap_or(key).to_ascii_lowercase();
    if class == "font" {
        return Some("font atlas");
    }
    if class == "ui" {
        return Some("UI atlas");
    }
    if name.contains("cube") {
        return Some("cube map");
    }
    let longest = w.max(h);
    if longest < MIN_SOURCE {
        return Some("tiny");
    }
    if longest.saturating_mul(factor.max(1)) > MAX_OUTPUT {
        return Some("already at the cap");
    }
    None
}

/// One texture for the GPU pass.
pub struct GpuItem {
    /// The install key (`texture/...`), which decides the class and the model.
    pub key: String,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// An upscaled RGBA8 image.
pub type Upscaled = (Vec<u8>, u32, u32);

/// The run's gentler-upscale settings (`hd_detail`, `hd_blend` of `assets.convert`): percents of
/// the model's result that are kept against the faithful Lanczos resize of the source. Zero is
/// the model's own result (the default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gentle {
    /// Variance-masked detail: the model's high frequencies are kept on textured art and
    /// attenuated on flat art (the mask of the source), so the model cannot invent grain where
    /// the original is smooth.
    pub detail: u32,
    /// A uniform blend with the resize: the model is diluted everywhere, flat or not.
    pub blend: u32,
}

impl Gentle {
    /// Whether the settings change anything.
    pub fn is_off(&self) -> bool {
        self.detail == 0 && self.blend == 0
    }
}

/// The percent of the model's detail a flat area keeps when the mask is 0 (`hd_detail`): the
/// shading is still the model's there, only its invented texture is damped.
pub const DETAIL_FLOOR: u32 = 15;

struct Prepared {
    id: String,
    pad: u32,
    has_alpha: bool,
    normal: bool,
    /// Half the model, half the Lanczos resize (`Recipe::Blend`).
    blend: bool,
}

/// Upscale `items` by `factor` with the tool. One result per item, in order; an `Err` is that
/// item's failure (the caller falls back to Lanczos for it). `work` is a scratch folder.
pub fn upscale_batch(
    tool: &Tool,
    items: &[GpuItem],
    factor: u32,
    work: &Path,
) -> Vec<Result<Upscaled, String>> {
    upscale_batch_with(tool, items, factor, work, |_, result| result)
}

/// [`upscale_batch`] with the caller's own last step: `finish(index, result)` runs once per item,
/// on every core and while the tool already works on the next chunk, so the GPU does not wait for
/// the CPU (colour restoration, blend, resample, write). Its values come back in item order, and a
/// native-size picture lives only until `finish` has taken it.
pub fn upscale_batch_with<T: Send>(
    tool: &Tool,
    items: &[GpuItem],
    factor: u32,
    work: &Path,
    finish: impl Fn(usize, Result<Upscaled, String>) -> T + Sync,
) -> Vec<T> {
    upscale_batch_gentle(tool, items, factor, Gentle::default(), work, finish)
}

/// [`upscale_batch_with`] with the run's [`Gentle`] settings: the class blend is skipped when
/// they are set (they are the treatment of every model class instead), and each result is blended
/// against the Lanczos resize of its source before `finish` sees it.
pub fn upscale_batch_gentle<T: Send>(
    tool: &Tool,
    items: &[GpuItem],
    factor: u32,
    gentle: Gentle,
    work: &Path,
    finish: impl Fn(usize, Result<Upscaled, String>) -> T + Sync,
) -> Vec<T> {
    // Group by model: one launch handles one model.
    let chunks: Vec<(&'static str, Vec<usize>)> = [MODEL]
        .into_iter()
        .flat_map(|model| {
            let idx: Vec<usize> = items
                .iter()
                .enumerate()
                .filter(|(_, it)| model_of(class_of(&it.key)) == Some(model))
                .map(|(i, _)| i)
                .collect();
            idx.chunks(CHUNK)
                .map(|c| (model, c.to_vec()))
                .collect::<Vec<_>>()
        })
        .collect();
    let done: Vec<(usize, T)> = overlapped(
        chunks,
        |n, (model, chunk)| run_tool(tool, items, &chunk, model, &work.join(format!("c{n}"))),
        |ran: Ran| {
            let out: Vec<(usize, T)> = ran
                .items
                .into_par_iter()
                .map(|(i, prepared)| {
                    let result = prepared.and_then(|p| match (&ran.tool_error, items.get(i)) {
                        (_, None) => Err("item vanished".to_string()),
                        (Some(e), _)
                            if !ran.dir_out.join(format!("{}_rgb.png", p.id)).is_file() =>
                        {
                            Err(format!("tool failed: {e}"))
                        }
                        (_, Some(item)) => combine(item, &p, &ran.dir_out, factor, gentle),
                    });
                    (i, finish(i, result))
                })
                .collect();
            let _ = std::fs::remove_dir_all(&ran.dir);
            out
        },
    );
    let mut results: Vec<Option<T>> = items.iter().map(|_| None).collect();
    for (i, value) in done {
        if let Some(slot) = results.get_mut(i) {
            *slot = Some(value);
        }
    }
    results
        .into_iter()
        .enumerate()
        .map(|(i, r)| r.unwrap_or_else(|| finish(i, Err("not processed".into()))))
        .collect()
}

/// Run `first` over the jobs on its own thread and `second` over what it made on this one, so
/// job `n + 1` is in `first` while job `n` is in `second`. At most one finished job waits between
/// them. The results keep the job order.
fn overlapped<J: Send, M: Send, T>(
    jobs: Vec<J>,
    first: impl Fn(usize, J) -> M + Send,
    mut second: impl FnMut(M) -> Vec<T>,
) -> Vec<T> {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<M>(1);
        scope.spawn(move || {
            for (n, job) in jobs.into_iter().enumerate() {
                if tx.send(first(n, job)).is_err() {
                    break;
                }
            }
        });
        rx.into_iter().flat_map(&mut second).collect()
    })
}

/// One chunk after the tool: what was prepared (or why not), where it wrote, and its failure.
struct Ran {
    items: Vec<(usize, Result<Prepared, String>)>,
    dir: PathBuf,
    dir_out: PathBuf,
    tool_error: Option<String>,
}

fn run_tool(
    tool: &Tool,
    items: &[GpuItem],
    chunk: &[usize],
    model: &'static str,
    dir: &Path,
) -> Ran {
    let dir_in = dir.join("in");
    let dir_out = dir.join("out");
    let _ = std::fs::remove_dir_all(dir);
    let mut ran = Ran {
        items: Vec::new(),
        dir: dir.to_path_buf(),
        dir_out: dir_out.clone(),
        tool_error: None,
    };
    if std::fs::create_dir_all(&dir_in).is_err() || std::fs::create_dir_all(&dir_out).is_err() {
        ran.items = chunk
            .iter()
            .map(|&i| (i, Err("scratch folder not writable".into())))
            .collect();
        return ran;
    }
    ran.items = chunk
        .par_iter()
        .filter_map(|&i| items.get(i).map(|item| (i, prepare(item, i, &dir_in))))
        .collect();
    if ran.items.iter().all(|(_, p)| p.is_err()) {
        return ran;
    }
    let output = Command::new(&tool.exe)
        .arg("-i")
        .arg(&dir_in)
        .arg("-o")
        .arg(&dir_out)
        .args(["-s", &EXE_SCALE.to_string(), "-n", model, "-m"])
        .arg(&tool.models)
        // load : GPU : save threads; the save threads encode the x4 PNGs.
        .args(["-j", "2:2:4"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    ran.tool_error = match output {
        Ok(o) if o.status.success() => None,
        Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Some(e.to_string()),
    };
    ran
}

fn prepare(item: &GpuItem, index: usize, dir_in: &Path) -> Result<Prepared, String> {
    let class = class_of(&item.key);
    let (w, h) = (item.width as usize, item.height as usize);
    if item.rgba.len() < w * h * 4 || w == 0 || h == 0 {
        return Err("bad image".into());
    }
    let alpha: Vec<u8> = item.rgba.chunks_exact(4).map(|p| p[3]).collect();
    let has_alpha = alpha.iter().any(|&a| a != 255);
    let mut rgb: Vec<u8> = item
        .rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    // The 4 x 4 block grid of the compressed source is smoothed before the model sees it
    // (texclean51): a sharpening upscaler turns its quantisation steps into visible tiles.
    // On by default; `OPENFORCE_UPSCALE_NO_DEBLOCK=1` turns it off for a comparison build.
    if std::env::var_os("OPENFORCE_UPSCALE_NO_DEBLOCK").is_none_or(|v| v == "0") {
        deblock(&mut rgb, w, h);
    }
    if has_alpha && !is_ground_key(&item.key) {
        bleed(&mut rgb, &alpha, w, h, ALPHA_BLEED);
    }
    let pad = if matches!(class, "terrain" | "water") {
        TILE_PAD
    } else {
        0
    };
    let id = format!("t{index:05}");
    let padded = wrap_pad(&rgb, w, h, pad as usize);
    let (pw, ph) = (w + 2 * pad as usize, h + 2 * pad as usize);
    write_rgb(
        &dir_in.join(format!("{id}_rgb.png")),
        &padded,
        pw as u32,
        ph as u32,
    )?;
    if has_alpha {
        let a3: Vec<u8> = alpha.iter().flat_map(|&a| [a, a, a]).collect();
        let padded = wrap_pad(&a3, w, h, pad as usize);
        write_rgb(
            &dir_in.join(format!("{id}_a.png")),
            &padded,
            pw as u32,
            ph as u32,
        )?;
    }
    Ok(Prepared {
        id,
        pad,
        has_alpha,
        blend: matches!(recipe_of(class), Recipe::Blend(_)),
        // From the texels, never the name: `figure_animal_buffalo_normal` is a colour map
        // (ASSETS-02-CR2).
        normal: crate::assets_convert::is_normal_map(&item.rgba),
    })
}

fn combine(
    item: &GpuItem,
    p: &Prepared,
    dir_out: &Path,
    factor: u32,
    gentle: Gentle,
) -> Result<Upscaled, String> {
    let (w, h) = (item.width, item.height);
    let native = (w * EXE_SCALE, h * EXE_SCALE);
    let read = |name: String| -> Result<Vec<u8>, String> {
        let bytes = std::fs::read(dir_out.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        let img = decode_png(&bytes).map_err(|e| format!("{name}: {e}"))?;
        let want = ((w + 2 * p.pad) * EXE_SCALE, (h + 2 * p.pad) * EXE_SCALE);
        if (img.width, img.height) != want {
            return Err(format!(
                "{name}: tool wrote {}x{}, wanted {}x{}",
                img.width, img.height, want.0, want.1
            ));
        }
        // Crop the tile pad.
        let crop = (p.pad * EXE_SCALE) as usize;
        let iw = img.width as usize;
        let mut out = Vec::with_capacity((native.0 * native.1 * 4) as usize);
        for y in crop..crop + native.1 as usize {
            let row = y * iw * 4;
            out.extend_from_slice(
                img.pixels
                    .get(row + crop * 4..row + (crop + native.0 as usize) * 4)
                    .ok_or("short image")?,
            );
        }
        Ok(out)
    };
    let mut rgba = read(format!("{}_rgb.png", p.id))?;
    if p.has_alpha {
        let a = read(format!("{}_a.png", p.id))?;
        for (px, ap) in rgba.chunks_exact_mut(4).zip(a.chunks_exact(4)) {
            px[3] = ap[0];
        }
    } else {
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    // The model's colour shift is taken out before the check (ASSETS-02-CR1); a normal map keeps
    // its vectors and is renormalised below.
    if !p.normal {
        crate::assets_convert::restore_source_colour(
            &mut rgba,
            native.0,
            native.1,
            &item.rgba,
            w,
            h,
            p.pad > 0,
            is_ground_key(&item.key),
        );
    }
    // The registration check against the source (64 x 64 box means, visible texels only).
    let diff = registration_diff(
        &item.rgba,
        w as usize,
        h as usize,
        &rgba,
        native.0 as usize,
        native.1 as usize,
    );
    if diff > REGISTRATION_LIMIT {
        return Err(format!(
            "result not registered to its source (mean diff {diff:.1})"
        ));
    }
    // The equipment's blend: half the model, half the Lanczos resize of the source, at the model's
    // native size. The model's detail stays, its invented dither pattern is diluted (upscale31).
    // A run with its own gentle settings applies those to every class instead.
    if p.blend && gentle.is_off() {
        blend_with_lanczos(&mut rgba, &item.rgba, w, h)?;
    }
    if !gentle.is_off() {
        blend_gentle(&mut rgba, &item.rgba, w, h, gentle)?;
    }
    if p.normal {
        renormalize(&mut rgba);
    }
    let (nw, nh) = (w * factor, h * factor);
    if (nw, nh) == native {
        Ok((rgba, nw, nh))
    } else {
        crate::assets_convert::resample_rgba_channel_separated(&rgba, native.0, native.1, nw, nh)
            .ok_or_else(|| "the resample refused the image".to_string())
    }
}

/// A PNG the tool wrote, as RGBA8 (the tool's files can be 16-bit or palette; `sf-image` only
/// reads the common 8-bit forms).
struct Png {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn decode_png(bytes: &[u8]) -> Result<Png, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or("png too large")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(info.buffer_size());
    let pixels = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err("indexed png".into()),
    };
    Ok(Png {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// Mean difference of a result and its source over a 64 x 64 grid of boxes, counted on the
/// **visible** texels only: a source texel with alpha 0 contributes nothing and the box's weight
/// is the sum of its alpha.
///
/// The colour under a fully transparent texel is not the source's. The pass replaces it on
/// purpose (`prepare` bleeds the visible colour into the transparent texels, as the reference
/// does), so an all-texel comparison measures that bleed: the owner's run refused 17 **registered**
/// textures whose alpha cutouts cover 42-96 % of the picture (trees, rocks, a fishing net, a
/// figure's `_id3` texture), and the refusals' mean diffs (16.1-74.2) are the bleed's own
/// difference (measured on the sources: nature_crushable_rock_id3 37.3 vs the logged 37.4). What
/// the check is for - a result that is not this source's picture, a mispaired or mis-scaled
/// output - still shows on the visible texels; a fully transparent source has nothing to check.
fn registration_diff(
    source: &[u8],
    sw: usize,
    sh: usize,
    result: &[u8],
    rw: usize,
    rh: usize,
) -> f32 {
    let (a, wa) = box_visible(source, sw, sh);
    let (b, _) = box_visible(result, rw, rh);
    let mut sum = 0f32;
    let mut weight = 0f32;
    for i in 0..64 * 64 {
        let Some(w) = wa.get(i).copied() else {
            continue;
        };
        if w <= 0.0 {
            continue;
        }
        for c in 0..3 {
            let (Some(x), Some(y)) = (a.get(i * 3 + c), b.get(i * 3 + c)) else {
                continue;
            };
            sum += (x - y).abs() * w;
        }
        weight += w * 3.0;
    }
    if weight <= 0.0 {
        0.0
    } else {
        sum / weight
    }
}

/// Mean RGB of a 64 x 64 grid of boxes, weighted by the texels' alpha, and each box's weight (the
/// sum of its alpha). A box without a visible texel has weight 0 and mean 0.
fn box_visible(rgba: &[u8], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let mut out = vec![0f32; 64 * 64 * 3];
    let mut weights = vec![0f32; 64 * 64];
    if w == 0 || h == 0 {
        return (out, weights);
    }
    for gy in 0..64 {
        for gx in 0..64 {
            let (x0, x1) = (gx * w / 64, ((gx + 1) * w / 64).max(gx * w / 64 + 1).min(w));
            let (y0, y1) = (gy * h / 64, ((gy + 1) * h / 64).max(gy * h / 64 + 1).min(h));
            let mut sum = [0f32; 3];
            let mut n = 0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = y * w + x;
                    let Some(px) = rgba.get(i * 4..i * 4 + 4) else {
                        continue;
                    };
                    let a = f32::from(px[3]) / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    for (s, &v) in sum.iter_mut().zip(px) {
                        *s += f32::from(v) * a;
                    }
                    n += a;
                }
            }
            let o = gy * 64 + gx;
            weights[o] = n;
            if n > 0.0 {
                for (c, s) in sum.iter().enumerate() {
                    out[o * 3 + c] = s / n;
                }
            }
        }
    }
    (out, weights)
}

/// Smooth the 4 x 4 block grid of a decoded texture before the model sees it. A block-compressed
/// source carries a step at every 4 x 4 block boundary that is quantisation, not art, and the
/// sharpening upscaler turns those steps into visible tiles (the `texclean51` diagnosis: the pack
/// amplifies the grid, a deblocked source does not). Both texels of a boundary are pulled together
/// when the step across it is small - below a fixed limit, or small against the variation just
/// inside the two blocks - so a real edge keeps its step. Two passes, each over the horizontal and
/// the vertical boundaries, on RGB only (the alpha plane is the cut-out's shape and is untouched).
/// Integer arithmetic: the same input always gives the same output, and a flat picture is unchanged.
fn deblock(rgb: &mut [u8], w: usize, h: usize) {
    /// A step across a block boundary below this many levels is quantisation.
    const LIMIT: i32 = 12;
    if w < 5 || h < 5 {
        return;
    }
    for _ in 0..2 {
        for b in (4..w).step_by(4) {
            for y in 0..h {
                let at = |x: usize| (y * w + x) * 3;
                deblock_pair(rgb, [at(b - 2), at(b - 1), at(b), at(b + 1)], LIMIT);
            }
        }
        for b in (4..h).step_by(4) {
            for x in 0..w {
                let at = |y: usize| (y * w + x) * 3;
                deblock_pair(rgb, [at(b - 2), at(b - 1), at(b), at(b + 1)], LIMIT);
            }
        }
    }
}

/// One pair of texels either side of a block boundary (`at` = the next texel into the left block,
/// the left texel, the right texel, the next texel into the right block) plus the two texels in a
/// row. Moves each by two fifths of the step when the step is quantisation: below `limit`, or
/// below nine tenths of the variation inside the two blocks.
fn deblock_pair(rgb: &mut [u8], at: [usize; 4], limit: i32) {
    let [a2, a, c, c2] = at;
    let mut step = 0i32;
    let mut inside = 0i32;
    for k in 0..3 {
        let (va2, va, vc, vc2) = (
            i32::from(rgb[a2 + k]),
            i32::from(rgb[a + k]),
            i32::from(rgb[c + k]),
            i32::from(rgb[c2 + k]),
        );
        step = step.max((va - vc).abs());
        inside = inside.max((va - va2).abs() + (vc - vc2).abs());
    }
    if step == 0 || !(step < limit || step * 10 < inside * 9) {
        return;
    }
    for k in 0..3 {
        let (va, vc) = (i32::from(rgb[a + k]), i32::from(rgb[c + k]));
        let d = (vc - va) * 2 / 5;
        rgb[a + k] = u8::try_from(va + d).unwrap_or(rgb[a + k]);
        rgb[c + k] = u8::try_from(vc - d).unwrap_or(rgb[c + k]);
    }
}

/// Push opaque colour into the transparent texels (4-neighbour dilation).
fn bleed(rgb: &mut [u8], alpha: &[u8], w: usize, h: usize, iterations: u32) {
    let mut known: Vec<bool> = alpha.iter().map(|&a| a > 0).collect();
    for _ in 0..iterations {
        if known.iter().all(|&k| k) {
            break;
        }
        let mut next = known.clone();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if known[i] {
                    continue;
                }
                // Left, right, up, down neighbours (wrapping, as the reference's roll).
                let nb = [
                    y * w + (x + w - 1) % w,
                    y * w + (x + 1) % w,
                    ((y + h - 1) % h) * w + x,
                    ((y + 1) % h) * w + x,
                ];
                if let Some(&j) = nb.iter().find(|&&j| known[j]) {
                    for c in 0..3 {
                        rgb[i * 3 + c] = rgb[j * 3 + c];
                    }
                    next[i] = true;
                }
            }
        }
        known = next;
    }
}

/// Wrap-pad a `w x h` RGB image by `pad` pixels on every side.
fn wrap_pad(rgb: &[u8], w: usize, h: usize, pad: usize) -> Vec<u8> {
    if pad == 0 {
        return rgb.to_vec();
    }
    let (pw, ph) = (w + 2 * pad, h + 2 * pad);
    let mut out = Vec::with_capacity(pw * ph * 3);
    for y in 0..ph {
        let sy = (y + h * 4 - pad) % h;
        for x in 0..pw {
            let sx = (x + w * 4 - pad) % w;
            out.extend_from_slice(
                rgb.get((sy * w + sx) * 3..(sy * w + sx) * 3 + 3)
                    .unwrap_or(&[0, 0, 0]),
            );
        }
    }
    out
}

/// Mix a model result with the Lanczos resize of its source at the model's native size (the
/// `equipment` class's 50:50, owner 2026-12-06): the model's crisp edges stay, its invented dither
/// pattern is half diluted by the faithful resize. RGB only; the alpha stays the model's (its
/// cut-out edge is the cleaner of the two, `upscale31` section 3.3).
fn blend_with_lanczos(rgba: &mut [u8], source: &[u8], w: u32, h: u32) -> Result<(), String> {
    let (lanczos, lw, lh) =
        crate::assets_convert::upscale_rgba_channel_separated(source, w, h, EXE_SCALE)
            .ok_or_else(|| "the Lanczos blend refused the image".to_string())?;
    if (lw, lh) != (w * EXE_SCALE, h * EXE_SCALE) || lanczos.len() != rgba.len() {
        return Err("the Lanczos blend wrote another size".to_string());
    }
    for (px, lp) in rgba.chunks_exact_mut(4).zip(lanczos.chunks_exact(4)) {
        for c in 0..3 {
            px[c] = (u16::from(px[c]) + u16::from(lp[c])).div_ceil(2) as u8;
        }
    }
    Ok(())
}

/// The run's [`Gentle`] treatment at the model's native size: the model's difference from the
/// Lanczos resize of the source is kept by `blend` percent everywhere, and by `detail` percent
/// scaled by the source's texture mask (only [`DETAIL_FLOOR`] percent on flat art). Integer
/// percents: the same input always gives the same output, and the alpha stays the model's.
fn blend_gentle(
    rgba: &mut [u8],
    source: &[u8],
    w: u32,
    h: u32,
    gentle: Gentle,
) -> Result<(), String> {
    let (lanczos, lw, lh) =
        crate::assets_convert::upscale_rgba_channel_separated(source, w, h, EXE_SCALE)
            .ok_or_else(|| "the Lanczos blend refused the image".to_string())?;
    if (lw, lh) != (w * EXE_SCALE, h * EXE_SCALE) || lanczos.len() != rgba.len() {
        return Err("the Lanczos blend wrote another size".to_string());
    }
    let (sw, sh) = (w as usize, h as usize);
    let k = EXE_SCALE as usize;
    let mask = variance_mask(source, sw, sh);
    for (i, (px, lp)) in rgba
        .chunks_exact_mut(4)
        .zip(lanczos.chunks_exact(4))
        .enumerate()
    {
        let (x, y) = (i % (sw * k), i / (sw * k));
        let m = u32::from(mask.get((y / k) * sw + x / k).copied().unwrap_or(0));
        let masked = DETAIL_FLOOR + (100 - DETAIL_FLOOR) * m / 100;
        let keep = (gentle.blend + gentle.detail * masked / 100).min(100) as i32;
        for c in 0..3 {
            let low = i32::from(lp[c]);
            let high = i32::from(px[c]) - low;
            px[c] = (low + high * keep / 100).clamp(0, 255) as u8;
        }
    }
    Ok(())
}

/// The texture mask of a source, per texel, 0..=100: 0 where a 5 x 5 box around it is flat (luma
/// standard deviation under 2 levels), 100 where the deviation reaches 8, linear between. Integer
/// luma, edges clamped.
fn variance_mask(source: &[u8], w: usize, h: usize) -> Vec<u8> {
    if w == 0 || h == 0 || source.len() < w * h * 4 {
        return Vec::new();
    }
    let luma: Vec<i64> = source
        .chunks_exact(4)
        .map(|p| (i64::from(p[0]) * 299 + i64::from(p[1]) * 587 + i64::from(p[2]) * 114) / 1000)
        .collect();
    const R: usize = 2;
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let (mut s, mut s2, mut n) = (0i64, 0i64, 0i64);
            for dy in 0..2 * R + 1 {
                let yy = (y + dy).saturating_sub(R).min(h - 1);
                for dx in 0..2 * R + 1 {
                    let xx = (x + dx).saturating_sub(R).min(w - 1);
                    let v = luma[yy * w + xx];
                    s += v;
                    s2 += v * v;
                    n += 1;
                }
            }
            let var = (n * s2 - s * s) as f64 / (n * n) as f64;
            let m = ((var.sqrt() - 2.0) / 6.0).clamp(0.0, 1.0);
            out[y * w + x] = (m * 100.0).round() as u8;
        }
    }
    out
}

/// Renormalise tangent-space normals to unit length.
fn renormalize(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let v: [f32; 3] = [0, 1, 2].map(|c| f32::from(px[c]) / 255.0 * 2.0 - 1.0);
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let len = if len == 0.0 { 1.0 } else { len };
        for c in 0..3 {
            px[c] = ((v[c] / len * 0.5 + 0.5) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

fn write_rgb(path: &Path, rgb: &[u8], w: u32, h: u32) -> Result<(), String> {
    let png = encode_png_rgb(rgb, w, h)?;
    std::fs::write(path, png).map_err(|e| e.to_string())
}

fn encode_png_rgb(rgb: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut enc = png::Encoder::new(&mut buf, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgb).map_err(|e| e.to_string())?;
    drop(writer);
    Ok(buf)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn tool() -> Tool {
        Tool {
            exe: "x.exe".into(),
            models: "m".into(),
        }
    }

    /// The second step of job 0 is still running when the first step of job 1 runs (the GPU does
    /// not wait for the CPU), and the results keep the job order.
    #[test]
    fn the_next_chunk_runs_while_the_last_one_is_finished() {
        let (started, seen) = std::sync::mpsc::channel::<usize>();
        let mut overlapped_with_next = false;
        let out = overlapped(
            vec![10usize, 20, 30],
            move |n, job| {
                let _ = started.send(n);
                job
            },
            |job| {
                if job == 10 {
                    overlapped_with_next = std::iter::from_fn(|| {
                        seen.recv_timeout(std::time::Duration::from_secs(30)).ok()
                    })
                    .any(|n| n == 1);
                }
                vec![job, job + 1]
            },
        );
        assert!(overlapped_with_next);
        assert_eq!(out, vec![10, 11, 20, 21, 30, 31]);
    }

    /// The model sees a ground's own colour under its blend strip; a cut-out's holes are bled.
    #[test]
    fn a_ground_keeps_the_colour_under_its_blend_strip() {
        let dir = std::env::temp_dir().join(format!("of-ground-bleed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 32 x 32 (the smallest upscaled source): opaque red on the left, zero-alpha blue right.
        let rgba: Vec<u8> = (0..32 * 32)
            .flat_map(|i| {
                if i % 32 < 16 {
                    [255u8, 0, 0, 255]
                } else {
                    [0, 0, 255, 0]
                }
            })
            .collect();
        // The model's input at the first texel right of the edge.
        let under = |key: &str, index: usize| -> Vec<u8> {
            let item = GpuItem {
                key: key.into(),
                rgba: rgba.clone(),
                width: 32,
                height: 32,
            };
            let p = prepare(&item, index, &dir).unwrap();
            let png = std::fs::read(dir.join(format!("{}_rgb.png", p.id))).unwrap();
            let img = decode_png(&png).unwrap();
            let at = (p.pad as usize * img.width as usize + p.pad as usize + 16) * 4;
            img.pixels[at..at + 3].to_vec()
        };
        // The ground's own file and a level of it.
        assert_eq!(
            under("texture/landscape_island_002_grassd.dds", 0),
            [0, 0, 255]
        );
        assert_eq!(
            under("texture/terrain/landscape_island_002_grassd_l8.tga", 1),
            [0, 0, 255]
        );
        assert_eq!(under("texture/nature_bush.dds", 2), [255, 0, 0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backend_is_gpu_only_with_tool_and_device() {
        assert!(matches!(
            choose_backend(Some(tool()), false, |_| true),
            Backend::Gpu(_)
        ));
        // No device: the probe says no.
        assert!(matches!(
            choose_backend(Some(tool()), false, |_| false),
            Backend::Lanczos(_)
        ));
        // No tool, or forced CPU: the probe never runs.
        let probed = std::cell::Cell::new(false);
        assert!(matches!(
            choose_backend(None, false, |_| {
                probed.set(true);
                true
            }),
            Backend::Lanczos(_)
        ));
        assert!(matches!(
            choose_backend(Some(tool()), true, |_| {
                probed.set(true);
                true
            }),
            Backend::Lanczos(_)
        ));
        assert!(!probed.get());
    }

    #[test]
    fn skip_rules_follow_tools_upscale() {
        assert_eq!(
            skip_reason("texture/font_big.dds", 256, 256, 2),
            Some("font atlas")
        );
        assert_eq!(
            skip_reason("texture/ui_main.tga", 256, 256, 2),
            Some("UI atlas")
        );
        assert_eq!(
            skip_reason("texture/sky_cube.dds", 256, 256, 2),
            Some("cube map")
        );
        assert_eq!(skip_reason("texture/figure_a.dds", 16, 16, 2), Some("tiny"));
        assert_eq!(
            skip_reason("texture/figure_a.dds", 2048, 2048, 2),
            Some("already at the cap")
        );
        // The cap follows the factor, not a fixed x2: 512 px is fine at x4 (2,048) and over it
        // at x8; 1,024 px is already over it at x4 (owner 11-27).
        assert_eq!(skip_reason("texture/figure_a.dds", 512, 512, 4), None);
        assert_eq!(
            skip_reason("texture/figure_a.dds", 512, 512, 8),
            Some("already at the cap")
        );
        assert_eq!(
            skip_reason("texture/figure_a.dds", 1024, 1024, 4),
            Some("already at the cap")
        );
        assert_eq!(skip_reason("texture/figure_a.dds", 256, 256, 4), None);
        // x4 then halved writes x2: a 1,024 px source ends at the cap, not over it.
        assert_eq!(
            skip_reason("texture/figure_a.dds", 1024, 1024, output_factor(4, 2)),
            None
        );
        assert_eq!(
            skip_reason("texture/figure_a.dds", 1024, 1024, output_factor(8, 2)),
            Some("already at the cap")
        );
    }

    #[test]
    fn the_class_table_picks_the_model_the_blend_and_the_lanczos_classes() {
        // Owner 2026-12-06 (upscale31): the model everywhere, a 50:50 blend for equipment and (owner,
        // the same day, after the before/after sheet) figures, no ML
        // for the UI atlases.
        for class in ["terrain", "water", "effect", "other"] {
            assert_eq!(recipe_of(class), Recipe::Model(MODEL), "{class}");
        }
        assert_eq!(recipe_of("equipment"), Recipe::Blend(MODEL));
        assert_eq!(recipe_of("figure"), Recipe::Blend(MODEL));
        assert_eq!(recipe_of("ui"), Recipe::Lanczos);
        assert_eq!(recipe_of("font"), Recipe::Lanczos);
        assert_eq!(
            upscale_id("texture/equipment_weapon_dwarf_workingaxe.dds"),
            RECIPE_ID_BLEND
        );
        assert_eq!(
            upscale_id("texture/building_elf_forester_decal.dds"),
            RECIPE_ID
        );
        assert_eq!(
            upscale_id("texture/figure_dwarf_militia_warm2_id1.dds"),
            RECIPE_ID_BLEND
        );
        // The old model names are gone; nothing asks for them any more.
        assert!(model_of(class_of("texture/figure_x.dds")).is_some_and(|m| m == MODEL));
        assert_eq!(model_of("ui"), None);
        assert_eq!(class_of("texture/terrain/grass_l8.dds"), "terrain");
    }

    /// A folder that holds the executable and the old models is no tool for this build: the run
    /// falls back to Lanczos with the reason instead of asking the tool for a model it lacks.
    #[test]
    fn a_tool_folder_without_the_model_is_no_tool() {
        let root = std::env::temp_dir().join(format!("gpu-upscale-find-{}", std::process::id()));
        let dir = root.join("tools").join("realesrgan");
        let models = dir.join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(dir.join(EXE_NAME), b"exe").unwrap();
        std::fs::write(models.join("realesrgan-x4plus.param"), b"old").unwrap();
        std::fs::write(models.join("realesrgan-x4plus.bin"), b"old").unwrap();
        assert!(find_tool(&root).is_none());
        std::fs::write(models.join(format!("{MODEL}.param")), b"graph").unwrap();
        std::fs::write(models.join(format!("{MODEL}.bin")), b"weights").unwrap();
        assert!(find_tool(&root).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The blend is half the model and half the faithful resize, and it keeps the model's alpha.
    #[test]
    fn the_equipment_blend_halves_the_model_against_lanczos() {
        let (w, h) = (4u32, 4u32);
        let source: Vec<u8> = vec![[0u8, 0, 0, 255]; (w * h) as usize]
            .into_iter()
            .flatten()
            .collect();
        let mut model: Vec<u8> = vec![[200u8, 100, 0, 128]; (w * EXE_SCALE).pow(2) as usize]
            .into_iter()
            .flatten()
            .collect();
        blend_with_lanczos(&mut model, &source, w, h).unwrap();
        for px in model.chunks_exact(4) {
            assert_eq!(
                &px[..3],
                &[100, 50, 0],
                "half of the model over a black resize"
            );
            assert_eq!(px[3], 128, "the model's alpha stays");
        }
    }

    /// A flat source and a checkerboard model: `hd_detail` keeps only the floor of the model's
    /// contrast on art that has no texture, and `hd_blend` keeps the given share everywhere.
    #[test]
    fn the_gentle_blend_damps_the_model_where_the_source_is_flat() {
        let (w, h) = (8u32, 8u32);
        let flat: Vec<u8> = vec![[100u8, 120, 140, 255]; (w * h) as usize]
            .into_iter()
            .flatten()
            .collect();
        let checker: Vec<u8> = (0..(w * EXE_SCALE * h * EXE_SCALE) as usize)
            .flat_map(|i| {
                let (x, y) = (i % (w * EXE_SCALE) as usize, i / (w * EXE_SCALE) as usize);
                let v = if (x + y).is_multiple_of(2) { 40u8 } else { 200 };
                [v, v, v, 255]
            })
            .collect();
        let spread = |img: &[u8]| -> u8 {
            let v: Vec<u8> = img.chunks_exact(4).map(|p| p[0]).collect();
            v.iter().max().unwrap() - v.iter().min().unwrap()
        };
        let mean = |img: &[u8], c: usize| -> f32 {
            let v: Vec<u8> = img.chunks_exact(4).map(|p| p[c]).collect();
            v.iter().map(|&x| f32::from(x)).sum::<f32>() / v.len() as f32
        };
        let mut off = checker.clone();
        blend_gentle(&mut off, &flat, w, h, Gentle::default()).unwrap();
        assert_eq!(spread(&off), 0, "no share of the model kept");
        assert_eq!(
            off.chunks_exact(4).next(),
            Some(&[100u8, 120, 140, 255][..]),
            "the source's colour"
        );
        let mut on = checker.clone();
        blend_gentle(
            &mut on,
            &flat,
            w,
            h,
            Gentle {
                detail: 100,
                blend: 0,
            },
        )
        .unwrap();
        assert!(
            spread(&on) <= 26,
            "flat art keeps only {DETAIL_FLOOR} % of the model's contrast: {}",
            spread(&on)
        );
        assert!(spread(&on) < spread(&checker) / 4);
        // The model's own colour shift (+20 levels) is damped to the floor, not kept.
        assert!(
            (mean(&on, 0) - 100.0).abs() <= 4.0,
            "colours held: {}",
            mean(&on, 0)
        );
        let mut half = checker.clone();
        blend_gentle(
            &mut half,
            &flat,
            w,
            h,
            Gentle {
                detail: 0,
                blend: 50,
            },
        )
        .unwrap();
        assert_eq!(spread(&half), 80, "half of the checker's 160");
        assert_eq!(mean(&half, 0), 110.0, "half of the model's shift");
    }

    /// On textured art the mask is full, so `hd_detail` 100 keeps the model exactly: the blend
    /// only removes what the source does not support.
    #[test]
    fn the_gentle_blend_keeps_the_model_on_textured_art() {
        let (w, h) = (8u32, 8u32);
        let stripes: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|i| {
                let v = if (i % w as usize).is_multiple_of(2) {
                    0u8
                } else {
                    255
                };
                [v, v, v, 255]
            })
            .collect();
        let model: Vec<u8> = (0..(w * EXE_SCALE * h * EXE_SCALE) as usize)
            .flat_map(|i| {
                let x = i % (w * EXE_SCALE) as usize;
                let v = if (x / EXE_SCALE as usize).is_multiple_of(2) {
                    30u8
                } else {
                    225
                };
                [v, v, v, 255]
            })
            .collect();
        let mut out = model.clone();
        blend_gentle(
            &mut out,
            &stripes,
            w,
            h,
            Gentle {
                detail: 100,
                blend: 0,
            },
        )
        .unwrap();
        assert_eq!(out, model, "textured art keeps the model");
    }

    /// The same source and model give the same bytes every run.
    #[test]
    fn the_gentle_blend_is_deterministic() {
        let (w, h) = (16u32, 16u32);
        let mut seed = 12345u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        let source: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|_| [next(), next(), next(), 255])
            .collect();
        let model: Vec<u8> = (0..(w * EXE_SCALE * h * EXE_SCALE) as usize)
            .flat_map(|_| [next(), next(), next(), 255])
            .collect();
        let run = || {
            let mut m = model.clone();
            blend_gentle(
                &mut m,
                &source,
                w,
                h,
                Gentle {
                    detail: 60,
                    blend: 25,
                },
            )
            .unwrap();
            m
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn wrap_pad_copies_the_opposite_edge() {
        // 2 x 1 image: pixels A B; pad 1 -> B A B A in the middle row.
        let rgb = [1, 1, 1, 2, 2, 2];
        let out = wrap_pad(&rgb, 2, 1, 1);
        let mid: Vec<u8> = out
            .get(4 * 3..8 * 3)
            .unwrap_or_default()
            .iter()
            .step_by(3)
            .copied()
            .collect();
        assert_eq!(mid, vec![2, 1, 2, 1]);
    }

    /// The deblock of texclean51: the small steps of a compressed source's block grid shrink, a
    /// real edge keeps its step, a flat picture is unchanged, and the result is deterministic.
    #[test]
    fn the_deblock_smooths_the_block_grid_and_keeps_a_real_edge() {
        // 8 x 8, four 4 x 4 blocks with small quantisation steps between them.
        let mut blocks = vec![0u8; 8 * 8 * 3];
        for y in 0..8 {
            for x in 0..8 {
                let v = match (x < 4, y < 4) {
                    (true, true) => 100u8,
                    (false, true) => 106,
                    (true, false) => 94,
                    (false, false) => 100,
                };
                for c in 0..3 {
                    blocks[(y * 8 + x) * 3 + c] = v;
                }
            }
        }
        let step = |img: &[u8], x0: usize, x1: usize, y: usize| -> i32 {
            (i32::from(img[(y * 8 + x0) * 3]) - i32::from(img[(y * 8 + x1) * 3])).abs()
        };
        let mut smoothed = blocks.clone();
        deblock(&mut smoothed, 8, 8);
        assert!(
            step(&smoothed, 3, 4, 1) < step(&blocks, 3, 4, 1),
            "the block step shrank"
        );
        assert!(
            step(&smoothed, 3, 4, 6) < step(&blocks, 3, 4, 6),
            "the other block step shrank"
        );
        // A real edge is not smoothed: 20 against 220.
        let mut edge = vec![0u8; 8 * 8 * 3];
        for y in 0..8 {
            for x in 0..8 {
                for c in 0..3 {
                    edge[(y * 8 + x) * 3 + c] = if x < 4 { 20 } else { 220 };
                }
            }
        }
        let mut kept = edge.clone();
        deblock(&mut kept, 8, 8);
        assert_eq!(kept, edge, "a real edge keeps its step");
        // A flat picture is unchanged, and the pass is deterministic.
        let flat = vec![77u8; 8 * 8 * 3];
        let mut unchanged = flat.clone();
        deblock(&mut unchanged, 8, 8);
        assert_eq!(unchanged, flat);
        let mut again = blocks.clone();
        deblock(&mut again, 8, 8);
        assert_eq!(again, smoothed);
    }

    /// A 16 x 16 source: the left half visible (a gradient), the right half transparent with the
    /// colour the bleed replaces. The upscale `k x k` repeats the source.
    fn cutout_source_and_result(k: u32, bled: u8, shift: i32) -> (Vec<u8>, Vec<u8>, u32, u32) {
        let (w, h) = (16usize, 16usize);
        let mut src = Vec::new();
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let visible = x < w / 2;
                let v = u8::try_from((x * 12 + y * 3) % 200).unwrap_or(0);
                src.extend_from_slice(&[v, v, v, if visible { 255 } else { 0 }]);
            }
        }
        for y in 0..h * k as usize {
            for x in 0..w * k as usize {
                let sx = x / k as usize;
                let sy = y / k as usize;
                let visible = sx < w / 2;
                let v = u8::try_from((sx * 12 + sy * 3) % 200).unwrap_or(0);
                let a = if visible {
                    u8::try_from((i32::from(v) + shift).clamp(0, 255)).unwrap_or(0)
                } else {
                    bled
                };
                out.extend_from_slice(&[a, a, a, if visible { 255 } else { 0 }]);
            }
        }
        (src, out, w as u32, h as u32)
    }

    /// The owner's refused textures (2026-11-24): the colour under a transparent texel is the
    /// bleed's, not the source's, so the check must not look at it - otherwise every alpha cutout
    /// is refused however well the model registered it.
    #[test]
    fn a_transparent_area_does_not_make_a_registered_result_stale() {
        let (src, out, sw, sh) = cutout_source_and_result(4, 220, 0);
        // Registered: the visible texels are the source's own.
        let diff = registration_diff(
            &src,
            sw as usize,
            sh as usize,
            &out,
            sw as usize * 4,
            sh as usize * 4,
        );
        assert!(diff <= 1.0, "registered result measured {diff}");
        // The all-texel mean over the same pair is the bleed's difference, well over the limit
        // (the old check: alpha treated as opaque everywhere).
        let opaque = |img: &[u8]| -> Vec<u8> {
            img.chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect()
        };
        let (a, _) = box_visible(&opaque(&src), sw as usize, sh as usize);
        let (b, _) = box_visible(&opaque(&out), sw as usize * 4, sh as usize * 4);
        let all: f32 = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
        assert!(
            all > REGISTRATION_LIMIT,
            "the cutout would refuse it: {all}"
        );
        // A result that is not this source's picture still fails on the visible half.
        let (_, wrong, _, _) = cutout_source_and_result(4, 0, 120);
        let diff = registration_diff(
            &src,
            sw as usize,
            sh as usize,
            &wrong,
            sw as usize * 4,
            sh as usize * 4,
        );
        assert!(
            diff > REGISTRATION_LIMIT,
            "a misregistered result measured {diff}"
        );
        // A source with nothing visible has no registration to check.
        let blank: Vec<u8> = vec![0; 16 * 16 * 4];
        assert_eq!(registration_diff(&blank, 16, 16, &blank, 64, 64), 0.0);
    }

    /// The refusal stamp names the tool, so a later tool retries it and this one does not.
    #[test]
    fn the_version_stamp_follows_the_tools_files() {
        let dir = std::env::temp_dir().join(format!("gpu-upscale-version-{}", std::process::id()));
        let models = dir.join("models");
        std::fs::create_dir_all(&models).unwrap();
        let exe = dir.join(EXE_NAME);
        std::fs::write(&exe, b"exe").unwrap();
        std::fs::write(models.join("a.param"), b"param").unwrap();
        std::fs::write(models.join("a.bin"), b"bin").unwrap();
        let tool = Tool {
            exe: exe.clone(),
            models: models.clone(),
        };
        let first = tool.version();
        assert!(first.starts_with(TOOL_RELEASE), "{first}");
        assert_eq!(first, tool.version(), "the stamp is stable");
        // A replaced model changes the stamp; a new file does, too.
        std::fs::write(models.join("a.bin"), b"another model").unwrap();
        let second = tool.version();
        assert_ne!(first, second);
        std::fs::write(exe, b"a longer executable").unwrap();
        assert_ne!(second, tool.version());
        let refusal = format!("{REFUSED}-{second}");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refusal.starts_with("gpu-refused-"));
    }
}
