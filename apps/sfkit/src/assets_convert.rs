// SPDX-License-Identifier: GPL-3.0-or-later
//! `assets.convert` (ASSETS-02-CURATED): every texture of the install into the curated game
//! folder as KTX2 (BC7 colour, BC5 normals, BC4 single channel, full mips, zstd), and the
//! upscaled `textures_hd/*.png` into `textures_hd/*.ktx2`.
//!
//! One-time and resumable: `textures/manifest.json` keeps, per source, the FNV-1a hash of the
//! source bytes and the tool version that converted it; a run skips every entry whose hash and
//! version are unchanged and whose output file exists, and saves the manifest after every
//! batch, so an interrupted run continues where it stopped.
//!
//! What the file holds is what the renderer would have uploaded: the cut-out bleed and the
//! alpha-weighted mip chain of `sf_render::texprep` are applied before encoding, so a converted
//! cut-out needs no CPU work at load. Textures whose mip 0 is not a multiple of the 4x4 block
//! stay with the original (recorded, not retried).

/// Lanczos-kernel weight (`a = 3`): `sinc(t) * sinc(t/3)` within the lobe, 0 outside.
fn lanczos3(t: f32) -> f32 {
    let t = t.abs();
    if t >= 3.0 {
        return 0.0;
    }
    if t < 1.0e-5 {
        return 1.0;
    }
    let pi = std::f32::consts::PI;
    let s = pi * t;
    (s.sin() / s) * ((s / 3.0).sin() / (s / 3.0))
}

/// One resampling pass over `plane` (`w x h` f32) along x or y to `nout` samples. Weights are
/// normalised over the samples that land inside the source (the edges clamp), so nothing
/// outside contributes.
///
/// Every output line is independent, so the pass spreads the lines over the process's rayon pool
/// (the setup's `assets.convert` runs it inside the stage's `threads`-bounded pool): one large
/// texture uses every thread, and no more than one texture is in flight at a time. A sample still
/// sums its taps in ascending source order, so the bytes are those of the serial pass whatever the
/// thread count (upscale17; the kernel itself is regress17's, unchanged).
#[allow(clippy::indexing_slicing)] // the windows are clamped to the plane
fn resample_plane(
    plane: &[f32],
    stride: usize,
    lines: usize,
    line_len: usize,
    nout: usize,
    out_stride: usize,
    along_x: bool,
) -> Vec<f32> {
    let scale = nout as f32 / line_len as f32;
    // The kernel is stretched only when the image shrinks (it must then cover several source
    // texels per output texel); an upscale reads it at its natural width of three source texels
    // each side. Scaling it by `scale > 1` would squeeze it to a fraction of a texel, and the
    // "Lanczos" upscale would come out as a blocky nearest-neighbour copy (regress17: the HD
    // textures of an install without the Real-ESRGAN tool were 2x2 pixel blocks).
    let filter_scale = scale.min(1.0);
    let support = (3.0 / filter_scale).ceil().max(1.0) as i64;
    // The window of an output sample `o`: the source samples it reads, clamped to the plane.
    let window = |o: usize| {
        let centre = (o as f32 + 0.5) / scale - 0.5;
        let first = (centre.ceil() as i64 - support).max(0);
        let last = (centre.floor() as i64 + support).min(line_len as i64 - 1);
        (centre, first, last)
    };
    // The kernel's lobes go negative: normalise by the signed sum (an upscaling edge's whole
    // window can sit in one).
    let normalise = |sum: f32, weight_sum: f32| {
        if weight_sum.abs() > 1.0e-6 {
            sum / weight_sum
        } else {
            0.0
        }
    };
    // The weights depend on the output position alone: made once per pass, not once per texel
    // (two `sin` calls a tap were most of an HD run's CPU time).
    let taps: Vec<(usize, Vec<f32>, f32)> = (0..nout)
        .map(|o| {
            let (centre, first, last) = window(o);
            let weights: Vec<f32> = (first..=last)
                .map(|i| lanczos3((i as f32 - centre) * filter_scale))
                .collect();
            let weight_sum = weights.iter().fold(0.0f32, |sum, w| sum + w);
            (first as usize, weights, weight_sum)
        })
        .collect();
    let mut out = vec![0.0f32; lines * nout];
    if along_x {
        // Work unit: one source row -> one output row (`out_stride` = the new width, long).
        out.par_chunks_mut(out_stride)
            .enumerate()
            .for_each(|(line, o_row)| {
                let src = &plane[line * stride..line * stride + line_len];
                for (slot, (first, weights, weight_sum)) in o_row.iter_mut().zip(&taps) {
                    let mut sum = 0.0f32;
                    for (value, weight) in src[*first..].iter().zip(weights) {
                        sum += value * weight;
                    }
                    *slot = normalise(sum, *weight_sum);
                }
            });
    } else {
        // A y pass writes row `o`, column `line` (the plane stays row-major over the new
        // width): work unit = one output row, summed source row by source row.
        out.par_chunks_mut(out_stride)
            .enumerate()
            .for_each(|(o, o_row)| {
                let (first, weights, weight_sum) = &taps[o];
                for (tap, weight) in weights.iter().enumerate() {
                    let row = &plane[(first + tap) * stride..][..lines];
                    for (slot, value) in o_row.iter_mut().zip(row) {
                        *slot += value * weight;
                    }
                }
                for slot in o_row.iter_mut().take(lines) {
                    *slot = normalise(*slot, *weight_sum);
                }
            });
    }
    out
}

/// 4x (or `factor`x) Lanczos upscale of an RGBA8 image, **channel-separated**: the RGB planes
/// resample as opaque data and the alpha plane alone — one premultiplied pass would zero the
/// RGB under a ground's transparent texels, and a ground's alpha is its blend strip, drawn
/// nowhere (MAP-01-T2; the round-47 round-2 finding). `sf-image` decodes; the planes are f32.
#[allow(clippy::indexing_slicing)] // the plane loops index i < n
pub fn upscale_rgba_channel_separated(
    rgba: &[u8],
    w: u32,
    h: u32,
    factor: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if w == 0 || h == 0 || factor < 2 {
        return None;
    }
    resample_rgba_channel_separated(
        rgba,
        w,
        h,
        w.saturating_mul(factor),
        h.saturating_mul(factor),
    )
}

/// Lanczos resample of an RGBA8 image to `nw x nh`, channel-separated (see
/// [`upscale_rgba_channel_separated`] for why the planes are kept apart). The same two-pass
/// kernel the upscale uses, so a downscale (`nw < w`) is the same filter, not a box.
#[allow(clippy::indexing_slicing)] // the plane loops index i < n
pub fn resample_rgba_channel_separated(
    rgba: &[u8],
    w: u32,
    h: u32,
    nw: u32,
    nh: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let (w, h) = (w as usize, h as usize);
    let (nw, nh) = (nw as usize, nh as usize);
    if w == 0 || h == 0 || nw == 0 || nh == 0 {
        return None;
    }
    let mut planes: [Vec<f32>; 4] = Default::default();
    for (p, plane) in planes.iter_mut().enumerate() {
        *plane = (0..w * h)
            .map(|i| f32::from(rgba.get(i * 4 + p).copied().unwrap_or(0)))
            .collect();
    }
    for plane in &mut planes {
        // x: `w`-sample rows, `h` of them -> `nw`-sample rows; y: the `h`-sample columns of
        // the `nw`-wide interim -> `nh` samples, rows `nw` wide.
        let tmp = resample_plane(plane, w, h, w, nw, nw, true);
        *plane = resample_plane(&tmp, nw, nw, h, nh, nw, false);
    }
    let mut out = Vec::with_capacity(nw * nh * 4);
    for i in 0..nw * nh {
        for plane in &planes {
            out.push(plane[i].round().clamp(0.0, 255.0) as u8);
        }
    }
    Some((out, nw as u32, nh as u32))
}

/// Halve an RGBA8 image with the same channel-separated Lanczos filter (the "downscaled" HD
/// options: upscale by the factor, then halve before the KTX2 encode).
#[allow(clippy::indexing_slicing)] // the plane loops index i < n
pub fn downscale_half_rgba_channel_separated(
    rgba: &[u8],
    w: u32,
    h: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let (nw, nh) = (w / 2, h / 2);
    if nw == 0 || nh == 0 {
        return None;
    }
    resample_rgba_channel_separated(rgba, w, h, nw, nh)
}

/// A PNG encoder for the in-memory HD source (the upscaled ground level feeds the same
/// `convert_hd_png` path a `.png` on disk would).
fn encode_png(rgba: &[u8], w: u32, h: u32) -> R<Vec<u8>> {
    let mut buf = Vec::new();
    let mut encoder = png::Encoder::new(&mut buf, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| schema(format!("png header: {e}")))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| schema(format!("png data: {e}")))?;
    drop(writer);
    Ok(buf)
}

#[path = "gpu_upscale.rs"]
pub(crate) mod gpu_upscale;
use crate::commands::{default_path, env_path, Context};
use crate::folder_files::{FolderFiles, StandIn};
use crate::jobs::{Progress, Stage, Watcher};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub use sf_assets::bc_encode::fnv1a64;
use sf_assets::bc_encode::{classify, encode_bc4, encode_bc5, Class};
use sf_assets::curated_textures::texture_stem;
use sf_assets::GamedataDir;
use sf_core::error::{Error, ErrorKind, R};
use sf_image::ktx2::{AlphaClass, Ktx2Format, Ktx2Image};
use sf_io::vfs::Vfs;
use sf_mod::{apply, discover, plan_mounts, MountOrder, PlanOptions};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Bumped when the encoder, its settings or the mip rule change; every entry reconverts.
pub const TOOL: &str = sf_assets::curated_textures::CONVERTER_TOOL;
/// The upscaler id an HD entry records for a source the CPU Lanczos resampler made. The number is
/// the kernel revision: 1 was the kernel scaled by the factor (a nearest-neighbour copy, blocky
/// HD textures on every install without the Real-ESRGAN tool, regress17), 2 the fixed one. A
/// recorded `lanczos-N` other than this revision is stale and is made again, without a flag.
pub const UPSCALE_CPU: &str = "lanczos-2";
/// The upscaler id an HD entry records for a source the setup's model made. It names the model
/// (owner 2026-12-06, `gpu_upscale::RECIPE_ID`): a folder upscaled with another model is stale
/// and made again once, the same per-output staleness a Lanczos kernel bump gets. The blend the
/// equipment class uses has its own id ([`UPSCALE_GPU_BLEND`]), so the two are never confused.
pub const UPSCALE_GPU: &str = gpu_upscale::RECIPE_ID;
/// The upscaler id of a source the 50:50 model/Lanczos blend made (the `equipment` class).
pub const UPSCALE_GPU_BLEND: &str = gpu_upscale::RECIPE_ID_BLEND;
/// The model the upscale runs, by the name the tool folder asks it by
/// (`gpu_upscale::MODEL`): the setup downloads that file (`openforce-setup`'s `tools.rs`).
pub const UPSCALE_MODEL: &str = gpu_upscale::MODEL;
/// The id every Real-ESRGAN source before the model was named recorded (the old x4plus/anime
/// models, owner 2026-12-06): stale once when the model can run, so the owner's folder is rebuilt
/// with `4xLSDIRCompact C3` and never again.
const UPSCALE_GPU_LEGACY: &str = gpu_upscale::LEGACY_ID;
/// An HD source of an older run that recorded no upscaler and whose pixels are not a nearest copy
/// (checked once, then stamped so later runs do not decode it again).
const UPSCALE_VERIFIED: &str = "verified";
/// An HD source the upscaler's own rules skip as they are (a font or UI atlas, a cube map, a tiny
/// source, one already at the output cap): no run makes it again, and the source stays.
const UPSCALE_KEPT: &str = "kept";
/// An HD output **placed** with a ready-made pack: no upscaler of this machine made it, so no
/// run judges it stale by its id. The repair mode re-makes a named one from the shipped texture.
pub const UPSCALE_PLACED: &str = "placed";

/// The recipe of an upscaler run (`x4`, `x4/2`): the factor the source was made at and the
/// downscale that halved it before the encode.
pub fn upscale_settings(factor: u32, downscale: u32) -> String {
    if downscale > 1 {
        format!("x{factor}/{downscale}")
    } else {
        format!("x{factor}")
    }
}

/// [`upscale_settings`] with the gentle blend the pixels went through (`hd_detail`, `hd_blend`):
/// `x4/2 detail 60`, `x4/2 blend 50`, or both. Nothing appended when both are off.
pub fn upscale_settings_gentle(factor: u32, downscale: u32, detail: u32, blend: u32) -> String {
    let mut s = upscale_settings(factor, downscale);
    if detail > 0 {
        s.push_str(&format!(" detail {detail}"));
    }
    if blend > 0 {
        s.push_str(&format!(" blend {blend}"));
    }
    s
}

/// Whether an HD entry's recorded upscaler makes its source stale. `gpu` names the tool this run
/// would use (its stamp, [`gpu_upscale::Tool::version`]): the intended upscaler, so a source the
/// CPU filter made is made again by it (and an old nearest copy from before the id was recorded
/// is, too). A source whose GPU pass was **refused** (`gpu-refused-<stamp>`) is retried only when
/// the stamp changes - a refusal is a property of the tool and its models, so re-running it on
/// every setup run buys nothing. `nearest_copy` judges the pixels of an entry from before the
/// upscaler was recorded (the 0.1.5 installs), and runs only for that case: a Real-ESRGAN source
/// is never judged stale, a CPU one by its kernel revision or by the GPU being available.
pub fn upscale_is_stale(
    recorded: &str,
    gpu: Option<&str>,
    nearest_copy: impl FnOnce() -> bool,
) -> bool {
    match recorded {
        "" => nearest_copy(),
        r if r == UPSCALE_GPU
            || r == UPSCALE_GPU_BLEND
            || r == UPSCALE_VERIFIED
            || r == UPSCALE_KEPT =>
        {
            false
        }
        // The old Real-ESRGAN models (x4plus, x4plus-anime) made this source: rebuilt once when
        // the model can run (owner 2026-12-06), and left alone on a machine without the GPU.
        r if r == UPSCALE_GPU_LEGACY => gpu.is_some(),
        r if r.starts_with(gpu_upscale::REFUSED) => match r.strip_prefix(gpu_upscale::REFUSED) {
            Some(rest) => gpu.is_some_and(|now| rest.trim_start_matches('-') != now),
            None => false,
        },
        r if r.starts_with("lanczos") => gpu.is_some() || r != UPSCALE_CPU,
        _ => false,
    }
}

/// The upscaler policy of one run (owner 2026-11-27). An HD run uses the GPU backend; when the
/// tool or a Vulkan device is missing the run **fails with the reason and what is missing**
/// unless `allowed` names the explicit CPU flag. A CPU run is never silent: its caller shows
/// `Some(warning)` (the setup logs it and the report carries it).
pub(crate) fn cpu_upscale_policy(
    backend: &gpu_upscale::Backend,
    allowed: bool,
) -> Result<Option<String>, String> {
    match backend {
        gpu_upscale::Backend::Gpu(_) => Ok(None),
        gpu_upscale::Backend::Lanczos(why) if allowed => Ok(Some(format!(
            "CPU Lanczos upscale (--allow-cpu-upscale): {why}; the HD set is slower and softer \
             than Real-ESRGAN's"
        ))),
        gpu_upscale::Backend::Lanczos(why) => Err(format!(
            "the HD upscale needs the GPU backend: {why}. The setup places the Real-ESRGAN tool \
             and its {} model under <gamedata>/tools/realesrgan and needs a working Vulkan \
             device; pass --allow-cpu-upscale to use the CPU filter knowingly",
            gpu_upscale::MODEL
        )),
    }
}

/// The release check: `--strict-upscale` turns a CPU backend or a per-texture GPU refusal into a
/// failure once the work that could be done is done (the outputs are written; the caller's exit
/// code says the set is not release quality).
pub(crate) fn strict_upscale_failure(
    strict: bool,
    cpu: bool,
    refusals: &[String],
    written: usize,
) -> Option<String> {
    if !strict {
        return None;
    }
    if cpu && written > 0 {
        return Some(format!(
            "--strict-upscale: {written} HD output(s) were upscaled by the CPU filter; a release \
             needs the GPU backend"
        ));
    }
    if !refusals.is_empty() {
        return Some(format!(
            "--strict-upscale: {} texture(s) the GPU pass refused kept the CPU resize: {}",
            refusals.len(),
            refusals
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    None
}

/// Whether an upscaled image is a (near-)nearest-neighbour copy of a half-size picture: inside a/// 2x2 block the texels barely differ, across the block borders they do. A real 2x resample
/// changes by a similar amount inside a pair as across it. Measured on the owner's 0.1.5 HD
/// folder (4666 sources, all made by the squeezed kernel): inside/across = 0.23 .. 0.32 (the
/// colour restoration leaves a little variation inside the blocks); the fixed Lanczos on real
/// textures of the same folder: 0.74 .. 0.83. The test says yes under 0.5 on both axes, and only
/// for a picture with detail at all (the across differences average over one level).
pub fn is_nearest_copy(rgba: &[u8], w: u32, h: u32) -> bool {
    let (w, h) = (w as usize, h as usize);
    if w < 8 || h < 8 || rgba.len() < w * h * 4 {
        return false;
    }
    let px = |x: usize, y: usize| -> [i32; 3] {
        let o = (y * w + x) * 4;
        [
            i32::from(rgba.get(o).copied().unwrap_or(0)),
            i32::from(rgba.get(o + 1).copied().unwrap_or(0)),
            i32::from(rgba.get(o + 2).copied().unwrap_or(0)),
        ]
    };
    let diff = |a: [i32; 3], b: [i32; 3]| -> u64 {
        a.iter()
            .zip(b)
            .map(|(p, q)| (p - q).unsigned_abs() as u64)
            .sum()
    };
    let (mut inside, mut across) = ([0u64; 2], [0u64; 2]);
    for y in (0..h - 1).step_by(2) {
        for x in (0..w - 1).step_by(2) {
            // Horizontal: x|x+1 is inside the 2x2 block, x+1|x+2 across the border.
            inside[0] += diff(px(x, y), px(x + 1, y));
            if x + 2 < w {
                across[0] += diff(px(x + 1, y), px(x + 2, y));
            }
            // Vertical likewise.
            inside[1] += diff(px(x, y), px(x, y + 1));
            if y + 2 < h {
                across[1] += diff(px(x, y + 1), px(x, y + 2));
            }
        }
    }
    inside.iter().zip(across).all(|(&i, a)| {
        // Detail: the across-border texels differ by more than a level on average.
        a > ((w * h) / 4) as u64 && i * 2 < a
    })
}

pub(crate) const MANIFEST_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;
/// Sources read per parallel batch (bounds the bytes held at once).
const BATCH: usize = 96;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub source_hash: u64,
    pub tool: String,
    /// The main output, relative to its folder; empty when the original stays in use.
    pub output: String,
    /// The BC4/BC5 sidecar, when the class asks for one.
    #[serde(default)]
    pub sidecar: String,
    pub class: Class,
    pub width: u32,
    pub height: u32,
    pub source_bytes: u64,
    pub output_bytes: u64,
    /// Bytes the GPU holds for the converted form (all levels).
    pub gpu_bytes: u64,
    /// What the renderer held before: RGBA8 with its chain, or the shipped blocks.
    pub gpu_bytes_before: u64,
    pub psnr: f32,
    #[serde(default)]
    pub note: String,
    /// The upscaler that made an HD entry's source (`UPSCALE_CPU`, `UPSCALE_GPU`, or
    /// `verified`); empty on an entry written before it was recorded and on every non-HD entry.
    #[serde(default)]
    pub upscale: String,
    /// The upscaler's settings for this output (`x4`, `x4/2`): the factor and the downscale the
    /// source was made with, so a repair can reproduce it without guessing. Empty on a
    /// non-HD entry and on one written before the recipe was recorded.
    #[serde(default)]
    pub upscale_settings: String,
    /// The **shipped** texture this output was upscaled from, as the install's key
    /// (`texture/figure_x.dds`). The upscaler's PNG is a working file an install need not keep;
    /// this names the picture a repair re-upscales when no PNG is there.
    #[serde(default)]
    pub source: String,
    /// FNV-1a of the shipped source's bytes (0 when it was not read). A changed shipped texture
    /// makes the output's recipe stale, exactly as a changed PNG does for [`source_hash`].
    #[serde(default)]
    pub shipped_hash: u64,
    /// The cut-out mask rule ([`sf_assets::curated_textures::MASK_RULE`]) the output was made
    /// with; 0 for one made before the rule or written by a pack that carried no record.
    #[serde(default)]
    pub mask_rule: u32,
    /// The HD edge clean-up the output was made with from its source picture
    /// ([`EDGE_RULE`], ASSETS-02-3); 0 for one made before it or re-made from its own blocks.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub edge_rule: u32,
    /// Where the picture comes from: a ready-made set (`hrt`, `set`), the HD pack's own
    /// (`own`); empty where no combine or texture-pack route wrote it (`crate::hdcombine`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// The version of the HD copy's edge clean-up (ASSETS-02-3: only a pale halo is repainted).
pub const EDGE_RULE: u32 = 1;

/// The version of the **HD source plan** (`hd_source_plan`): which install file an HD copy is
/// upscaled from ([`sf_assets::curated_textures::SOURCE_PLAN`], the one definition the game, the
/// setup and this converter share). `2` makes a ground's copy from its own `texture/<ground>.dds`;
/// `1` (and any record written before the field existed) collapsed every ground to its largest
/// chart level (`texture/terrain/<ground>_l8.tga`), whose 4x upscale is a quarter of the `.dds`'
/// detail (ASSETS-02-7). A folder whose record names a lower plan keeps serving the old ground, so
/// the game says so and the setup converts the grounds again.
pub const SOURCE_PLAN: u32 = sf_assets::curated_textures::SOURCE_PLAN;

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// [`SOURCE_PLAN`] this record was written by a run of. Absent on a record written before the
    /// field existed, which is plan 1.
    #[serde(default)]
    pub source_plan: u32,
    pub entries: BTreeMap<String, Entry>,
}

impl Manifest {
    pub fn load(dir: &Path) -> Manifest {
        std::fs::read_to_string(dir.join("manifest.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Manifest>(&t).ok())
            .filter(|m| m.version == MANIFEST_VERSION)
            .unwrap_or(Manifest {
                version: MANIFEST_VERSION,
                source_plan: SOURCE_PLAN,
                entries: BTreeMap::new(),
            })
    }

    /// The record as the folder serves it: the loose `manifest.json` first, the folder pack's
    /// entry second ([`FolderFiles`]). A packed install has no loose manifest, and without this a
    /// re-run read "nothing yet" and remade every texture (the owner's 2026-11-24 run).
    pub fn load_in(files: &FolderFiles) -> Manifest {
        files
            .read("manifest.json")
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
            .filter(|m| m.version == MANIFEST_VERSION)
            .unwrap_or(Manifest {
                version: MANIFEST_VERSION,
                source_plan: SOURCE_PLAN,
                entries: BTreeMap::new(),
            })
    }

    /// Whether the folder holds the record (loose or packed): a folder that never had one is
    /// different from a record whose every entry is stale.
    pub fn record_present(files: &FolderFiles) -> bool {
        files.present("manifest.json")
    }

    /// Write the record into the folder, and only when its text is not the one the folder already
    /// serves (loose or packed). A run that changed nothing must not touch the folder: a loose
    /// record newer than its pack makes the pack stage rebuild the whole pack (4.2 GiB of
    /// `textures_hd.ofpak` for one identical manifest).
    pub fn save_if_changed(&self, files: &FolderFiles) -> R<bool> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("manifest: {e}")))?;
        if files
            .read("manifest.json")
            .is_some_and(|have| have == text.as_bytes())
        {
            return Ok(false);
        }
        let dir = files.dir();
        std::fs::create_dir_all(dir).map_err(io("create folder"))?;
        let tmp = dir.join("manifest.json.tmp");
        std::fs::write(&tmp, text).map_err(io("write manifest"))?;
        std::fs::rename(&tmp, dir.join("manifest.json")).map_err(io("replace manifest"))?;
        Ok(true)
    }

    /// Is `key` already converted from these bytes by this tool, its outputs served by `files`
    /// (loose or packed)?
    pub fn is_current_in(&self, files: &FolderFiles, key: &str, hash: u64) -> bool {
        self.entries.get(key).is_some_and(|e| {
            e.source_hash == hash
                && sf_assets::curated_textures::entry_tool_is_current(key, &e.tool)
                && (e.output.is_empty() || files.present(&e.output))
                && (e.sidecar.is_empty() || files.present(&e.sidecar))
        })
    }

    pub fn save(&self, dir: &Path) -> R<()> {
        std::fs::create_dir_all(dir).map_err(io("create folder"))?;
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("manifest: {e}")))?;
        let tmp = dir.join("manifest.json.tmp");
        std::fs::write(&tmp, text).map_err(io("write manifest"))?;
        std::fs::rename(&tmp, dir.join("manifest.json")).map_err(io("replace manifest"))
    }

    /// Is `key` already converted from these bytes by this tool, its outputs still on disk?
    pub fn is_current(&self, dir: &Path, key: &str, hash: u64) -> bool {
        self.entries.get(key).is_some_and(|e| {
            e.source_hash == hash
                && sf_assets::curated_textures::entry_tool_is_current(key, &e.tool)
                && (e.output.is_empty() || dir.join(&e.output).is_file())
                && (e.sidecar.is_empty() || dir.join(&e.sidecar).is_file())
        })
    }
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

fn schema(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

/// BC7 blocks of one RGBA8 level with the curated settings. The encoder and the alpha repair are
/// `sf_assets::bc_encode`; this supplies the repair its decode, through `sf-image`'s BC7 decoder.
fn encode_bc7(rgba: &[u8], w: u32, h: u32, alpha: bool) -> Vec<u8> {
    sf_assets::bc_encode::encode_bc7(rgba, w, h, alpha, |blocks, w, h| {
        let image = Ktx2Image {
            format: Ktx2Format::Bc7Srgb,
            width: w,
            height: h,
            levels: vec![blocks.to_vec()],
            alpha: AlphaClass::CutOut,
            verdicts: None,
        };
        image
            .into_block_image()
            .decode_mip0()
            .ok()
            .map(|d| d.pixels)
    })
}

/// The mip chain the renderer would build, cut at the last level with a whole block. A terrain
/// ground's picture (`curated_textures::is_ground_stem`) keeps its pixels as they are and gets a
/// plain chain: its alpha is the ground's blend strip, not coverage. An `hd` copy's edge colour was
/// settled by [`convert_hd_rgba`]; the shipped picture's rule would repaint its dark inside texels.
fn chain(stem: &str, hd: bool, rgba: &[u8], w: u32, h: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut base = rgba.to_vec();
    if sf_assets::curated_textures::is_ground_stem(stem) {
        let rest = sf_render::texprep::mip_chain_plain(&base, w, h);
        let mut levels = vec![(w, h, base)];
        levels.extend(
            rest.into_iter()
                .take_while(|(lw, lh, _)| *lw >= 4 && *lh >= 4),
        );
        return levels;
    }
    if sf_render::texprep::is_black_sheet_cut_out(&base, w as usize, h as usize) {
        // An opaque black sheet is drawn alpha-blended (RENDER-01-07), so the colour under its
        // faint edge is what shows at the edge: the shipped black. Bleeding the leaf's colour
        // there instead paints a light one-pixel rim round every leaf (ASSETS-02 r45).
        sf_render::texprep::blacken_cut_out_colour(&mut base);
    } else {
        sf_render::texprep::bleed_cut_out_colour(&mut base, w as usize, h as usize);
        // The cut-out's own edge band (alpha 1..254) carries the cut's mix with the background,
        // and the outermost drawn pixel shows it (the owner's leaf rim, round 47): the band's
        // colour is replaced from the solid texels beside it, gated to mostly-solid holey
        // textures (ASSETS-02 r47). Effects keep everything (their sheets draw soft, like the
        // HD path's exclusion below).
        if !hd && !stem.starts_with("effect_") {
            sf_render::texprep::decontaminate_cut_out_edge(&mut base, w as usize, h as usize);
        }
    }
    let rest = sf_render::texprep::mip_chain(&base, w, h);
    let mut levels = vec![(w, h, base)];
    levels.extend(
        rest.into_iter()
            .take_while(|(lw, lh, _)| *lw >= 4 && *lh >= 4),
    );
    levels
}

/// PSNR (dB) between the prepared mip 0 and the decoded converted mip 0, over drawn texels.
fn psnr(reference: &[u8], decoded: &[u8]) -> f32 {
    let (mut sum, mut n) = (0f64, 0u64);
    for (a, b) in reference
        .as_chunks::<4>()
        .0
        .iter()
        .zip(decoded.as_chunks::<4>().0)
    {
        if a[3] == 0 {
            continue;
        }
        for (&x, &y) in a.iter().zip(b.iter()) {
            let d = f64::from(x) - f64::from(y);
            sum += d * d;
            n += 1;
        }
    }
    if n == 0 || sum == 0.0 {
        return 99.0;
    }
    (10.0 * (255.0f64 * 255.0 / (sum / n as f64)).log10()) as f32
}

/// Why a source did not become a KTX2 (so the report can count each reason).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// A KTX2 was written.
    Written,
    /// An opaque BC1/BC2/BC3 `.dds`: it already uploads as its own blocks.
    OpaqueBcBlocks,
    /// The mip 0 is not whole 4x4 blocks (kept so the renderer's block grid holds).
    Shape,
    /// A cube map (the original stays).
    CubeMap,
}

/// What one source turned into.
struct Converted {
    key: String,
    entry: Entry,
    files: Vec<(String, Vec<u8>)>,
    keep: Keep,
}

/// [`convert_pixels_as`] for a picture nothing has judged before: its verdicts are the copy's own.
// Nine inputs from the two callers (the PNG and the KTX2 paths); a struct would only relabel them.
#[allow(clippy::too_many_arguments)]
fn convert_pixels(
    key: &str,
    stem: &str,
    rgba: &[u8],
    w: u32,
    h: u32,
    source_hash: u64,
    source_bytes: u64,
    before_gpu: u64,
    sidecars: bool,
) -> R<Converted> {
    convert_pixels_as(
        key,
        stem,
        rgba,
        w,
        h,
        source_hash,
        source_bytes,
        before_gpu,
        sidecars,
        false,
    )
}

/// RGBA8 -> the entry and files for `stem` (`folder` is where the outputs go). `is_sheet` says
/// the picture is a black sheet whatever the encoded copy's texels read.
#[allow(clippy::too_many_arguments)]
fn convert_pixels_as(
    key: &str,
    stem: &str,
    rgba: &[u8],
    w: u32,
    h: u32,
    source_hash: u64,
    source_bytes: u64,
    before_gpu: u64,
    sidecars: bool,
    is_sheet: bool,
) -> R<Converted> {
    let mut entry = Entry {
        source_hash,
        tool: TOOL.to_string(),
        output: String::new(),
        sidecar: String::new(),
        class: Class::Colour,
        width: w,
        height: h,
        source_bytes,
        output_bytes: 0,
        gpu_bytes: 0,
        gpu_bytes_before: before_gpu,
        psnr: 0.0,
        note: String::new(),
        upscale: String::new(),
        upscale_settings: String::new(),
        source: String::new(),
        shipped_hash: 0,
        mask_rule: 0,
        edge_rule: 0,
        origin: String::new(),
    };
    if w < 4 || h < 4 || !w.is_multiple_of(4) || !h.is_multiple_of(4) {
        entry.note = format!("{w}x{h} is not whole 4x4 blocks: the original stays");
        return Ok(Converted {
            key: key.to_string(),
            entry,
            files: Vec::new(),
            keep: Keep::Shape,
        });
    }
    entry.class = classify(stem, rgba);
    let alpha = AlphaClass::of_rgba(rgba);
    let levels = chain(stem, key.starts_with("hd:"), rgba, w, h);
    let has_alpha = alpha != AlphaClass::Opaque;
    let encoded: Vec<Vec<u8>> = levels
        .iter()
        .map(|(lw, lh, px)| encode_bc7(px, *lw, *lh, has_alpha))
        .collect();
    let mut image = Ktx2Image {
        format: Ktx2Format::Bc7Srgb,
        width: w,
        height: h,
        levels: encoded,
        alpha,
        verdicts: None,
    };
    entry.gpu_bytes = image.levels.iter().map(|l| l.len() as u64).sum();
    let reference = levels.first().map_or(&[][..], |l| &l.2);
    let decoded = image.clone().into_block_image().decode_mip0()?;
    entry.psnr = psnr(reference, &decoded.pixels);
    // The texel-only verdicts the loader would otherwise decode for (PERF-01-RAM): the black
    // sheet and ground-decal rules. They are read from the **decoded copy's** mip 0, the texels
    // the renderer draws: the source's own texels differ after the BC7 encode for a faint edge,
    // and 56 of Greyfell's textures then judged differently from a non-streaming load (round 46).
    image.verdicts = Some((
        is_sheet
            || sf_render::black_sheet::is_black_sheet_texels(
                &decoded.pixels,
                w as usize,
                h as usize,
            ),
        sf_render::black_sheet::is_ground_decal_sheet_texels(
            &decoded.pixels,
            w as usize,
            h as usize,
        ),
    ));
    let bytes = image.write(ZSTD_LEVEL)?;
    entry.output_bytes = bytes.len() as u64;
    entry.output = format!("{stem}.ktx2");
    let mut files = vec![(entry.output.clone(), bytes)];
    if sidecars && entry.class != Class::Colour {
        let (format, ext) = if entry.class == Class::Grey {
            (Ktx2Format::Bc4, "r")
        } else {
            (Ktx2Format::Bc5, "rg")
        };
        let side_levels = levels
            .iter()
            .map(|(lw, lh, px)| match format {
                Ktx2Format::Bc4 => encode_bc4(px, *lw, *lh, 0),
                _ => encode_bc5(px, *lw, *lh),
            })
            .collect();
        let side = Ktx2Image {
            format,
            width: w,
            height: h,
            levels: side_levels,
            alpha: AlphaClass::Opaque,
            verdicts: None,
        };
        let side_bytes = side.write(ZSTD_LEVEL)?;
        entry.output_bytes += side_bytes.len() as u64;
        entry.sidecar = format!("{stem}.{ext}.ktx2");
        files.push((entry.sidecar.clone(), side_bytes));
    }
    Ok(Converted {
        key: key.to_string(),
        entry,
        files,
        keep: Keep::Written,
    })
}

/// What the renderer held for a texture before: its blocks for an opaque BC file, else the
/// RGBA8 chain.
fn gpu_before(format: sf_image::PixelFormat, opaque: bool, w: u32, h: u32, mips: u32) -> u64 {
    let rgba_chain: u64 = (0..mips.max(1))
        .map(|l| u64::from((w >> l).max(1)) * u64::from((h >> l).max(1)) * 4)
        .sum();
    let rgba_chain = if mips <= 1 {
        rgba_chain * 4 / 3
    } else {
        rgba_chain
    };
    match format {
        sf_image::PixelFormat::Bc1 | sf_image::PixelFormat::Bc2 | sf_image::PixelFormat::Bc3
            if opaque =>
        {
            let per = if format == sf_image::PixelFormat::Bc1 {
                8
            } else {
                16
            };
            let mut total = 0u64;
            for l in 0..mips.max(1) {
                total += u64::from((w >> l).max(1).div_ceil(4))
                    * u64::from((h >> l).max(1).div_ceil(4))
                    * per;
            }
            total
        }
        _ => rgba_chain,
    }
}

/// What a run converts.
#[derive(Clone, Copy)]
struct Opts {
    sidecars: bool,
    /// Also convert opaque BC1/BC2/BC3 sources, which already upload as blocks (BC7 would not
    /// shrink them: BC1 would double).
    all: bool,
}

fn convert_install_texture(stem: &str, bytes: &[u8], opts: Opts) -> R<Converted> {
    let hash = fnv1a64(bytes);
    let image = sf_image::decode(bytes)?;
    let key = stem.to_string();
    if image.faces > 1 {
        let mut c = convert_pixels(&key, stem, &[], 0, 0, hash, bytes.len() as u64, 0, false)?;
        c.entry.note = "cube map: the original stays".to_string();
        c.keep = Keep::CubeMap;
        return Ok(c);
    }
    let opaque = AlphaClass::of_rgba(&image.pixels) == AlphaClass::Opaque;
    let before = gpu_before(
        image.format,
        opaque,
        image.width,
        image.height,
        image.mip_levels,
    );
    let block_native = matches!(
        image.format,
        sf_image::PixelFormat::Bc1 | sf_image::PixelFormat::Bc2 | sf_image::PixelFormat::Bc3
    ) && opaque;
    if block_native && !opts.all {
        // Already uploaded as its own blocks (RENDER-01-22): BC7 is the same size at best.
        let mut c = convert_pixels(
            &key,
            stem,
            &[],
            0,
            0,
            hash,
            bytes.len() as u64,
            before,
            false,
        )?;
        c.entry.width = image.width;
        c.entry.height = image.height;
        c.entry.note = "opaque BC1-3 already uploads as blocks: the original stays".to_string();
        c.keep = Keep::OpaqueBcBlocks;
        return Ok(c);
    }
    convert_pixels(
        &key,
        stem,
        &image.pixels,
        image.width,
        image.height,
        hash,
        bytes.len() as u64,
        before,
        opts.sidecars,
    )
}

/// The cap an HD upscale's alpha takes when its install texture is a translucent sheet (a cobweb:
/// partial alpha and no opaque texel). The upscaler adds opaque texels, which turns the sheet into
/// a plain translucent texture, so the renderer stops blending it and the web is drawn solid
/// (RENDER-01-03, ASSETS-02). Capping at the install texture's own maximum keeps the sheet class
/// and its strength.
fn sheet_alpha_cap(reference: Option<&[u8]>) -> Option<u8> {
    let image = sf_image::decode(reference?).ok()?;
    if image.faces > 1 || AlphaClass::of_rgba(&image.pixels) != AlphaClass::Sheet {
        return None;
    }
    image.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).max()
}

/// A tangent-space normal map's texels decode to unit vectors: the mean distance of their length
/// from 1 and its spread stay under this. The shipped `waternormal*` measure 0.00; every colour
/// texture with "normal" in its name (the "normal" variant of a creature, a ruin or a tent:
/// `figure_animal_buffalo_normal`) measures above 0.2 (render13-final, O5-34).
const NORMAL_LENGTH_TOLERANCE: f32 = 0.1;

/// Whether an RGBA8 texture is a normal map, decided from its texels, never from its name
/// (ASSETS-02-CR2). The name rule renormalised 42 colour textures and drew their creatures in
/// wrong colours (the bison, O5-34).
pub fn is_normal_map(rgba: &[u8]) -> bool {
    let texels = rgba.as_chunks::<4>().0;
    if texels.is_empty() {
        return false;
    }
    let lengths: Vec<(f32, f32)> = texels
        .iter()
        .map(|p| {
            let [x, y, z] = [p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0 * 2.0 - 1.0);
            ((x * x + y * y + z * z).sqrt(), z)
        })
        .collect();
    let n = lengths.len() as f32;
    let mean_len = lengths.iter().map(|(l, _)| l).sum::<f32>() / n;
    let off = lengths.iter().map(|(l, _)| (l - 1.0).abs()).sum::<f32>() / n;
    let spread = (lengths
        .iter()
        .map(|(l, _)| (l - mean_len) * (l - mean_len))
        .sum::<f32>()
        / n)
        .sqrt();
    let z = lengths.iter().map(|(_, z)| z).sum::<f32>() / n;
    off < NORMAL_LENGTH_TOLERANCE && spread < NORMAL_LENGTH_TOLERANCE && z > 0.5
}

/// Bring an upscale's low frequencies back to its source (ASSETS-02-CR1, render13-final).
///
/// The learned upscalers shift colour and brightness: realesrgan-x4plus darkens the terrain
/// `...d` maps by 13-19 grey levels and changes their hue, so an HD ground beside a shipped one
/// (or its own base map) reads as a different ground (O5-33). Per source texel, the difference
/// between the source colour and the mean of the upscale's `k x k` block over it is taken where
/// the source is visible (weighted by its alpha), smoothed by a `[1 2 1]` kernel normalised by
/// the weight (a transparent texel takes its visible neighbours' correction; a tiling texture
/// wraps, any other clamps), and added back bilinearly at the upscale's texel centres. The
/// model's detail stays; its average over each source texel is the source's again. Alpha is not
/// touched. `tools/upscale/upscale.py` applies the same rule (`restore_source_colour`).
///
/// `colour_under_alpha` (a terrain ground level, ground19): the alpha is a blend strip, not
/// coverage, and the colour under a zero alpha is drawn as ground (the base map's detail mix
/// reads a `...D` map's RGB everywhere), so every source texel counts with weight 1. With the
/// alpha weight alone a strip column, which is transparent for a quarter of the map, kept the
/// model's darkening (13-19 grey levels) and the ground showed it as a regular grid of dark bands.
///
/// `false` (nothing changed) when the sizes are not an integer multiple of the source in both
/// directions with the same factor, or the source has no visible texel.
#[allow(clippy::indexing_slicing)] // the plane loops index i < sw * sh, checked lengths above
#[allow(clippy::too_many_arguments)]
pub fn restore_source_colour(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    source: &[u8],
    sw: u32,
    sh: u32,
    tiled: bool,
    colour_under_alpha: bool,
) -> bool {
    let (w, h, sw, sh) = (w as usize, h as usize, sw as usize, sh as usize);
    if sw == 0 || sh == 0 || w % sw != 0 || h % sh != 0 || w / sw != h / sh {
        return false;
    }
    if rgba.len() < w * h * 4 || source.len() < sw * sh * 4 {
        return false;
    }
    let k = w / sw;
    let texel = |buf: &[u8], i: usize| -> [f32; 4] {
        buf.get(i * 4..i * 4 + 4)
            .map_or([0.0; 4], |p| [p[0], p[1], p[2], p[3]].map(f32::from))
    };
    // The source-texel correction and its weight.
    let mut delta = vec![[0f32; 3]; sw * sh];
    let mut weight = vec![0f32; sw * sh];
    for sy in 0..sh {
        for sx in 0..sw {
            let s = texel(source, sy * sw + sx);
            let a = if colour_under_alpha {
                1.0
            } else {
                s[3] / 255.0
            };
            if a <= 0.0 {
                continue;
            }
            let mut sum = [0f32; 3];
            for y in sy * k..(sy + 1) * k {
                for x in sx * k..(sx + 1) * k {
                    let p = texel(rgba, y * w + x);
                    for c in 0..3 {
                        sum[c] += p[c];
                    }
                }
            }
            let n = (k * k) as f32;
            let i = sy * sw + sx;
            for c in 0..3 {
                delta[i][c] = (s[c] - sum[c] / n) * a;
            }
            weight[i] = a;
        }
    }
    if weight.iter().all(|&a| a <= 0.0) {
        return false;
    }
    // A neighbour index in one direction: wrapped for a tiling texture, clamped otherwise.
    let at = |v: isize, n: usize| -> usize {
        let n = n as isize;
        if tiled {
            v.rem_euclid(n) as usize
        } else {
            v.clamp(0, n - 1) as usize
        }
    };
    let blur = |get: &dyn Fn(usize) -> [f32; 4]| -> Vec<[f32; 4]> {
        const TAPS: [(isize, f32); 3] = [(-1, 0.25), (0, 0.5), (1, 0.25)];
        let mut rows = vec![[0f32; 4]; sw * sh];
        for y in 0..sh {
            for x in 0..sw {
                let mut acc = [0f32; 4];
                for (dx, wt) in TAPS {
                    let v = get(y * sw + at(x as isize + dx, sw));
                    for c in 0..4 {
                        acc[c] += v[c] * wt;
                    }
                }
                rows[y * sw + x] = acc;
            }
        }
        let mut out = vec![[0f32; 4]; sw * sh];
        for y in 0..sh {
            for x in 0..sw {
                let mut acc = [0f32; 4];
                for (dy, wt) in TAPS {
                    let v = rows[at(y as isize + dy, sh) * sw + x];
                    for c in 0..4 {
                        acc[c] += v[c] * wt;
                    }
                }
                out[y * sw + x] = acc;
            }
        }
        out
    };
    let blurred = blur(&|i| [delta[i][0], delta[i][1], delta[i][2], weight[i]]);
    let correction: Vec<[f32; 3]> = blurred
        .iter()
        .map(|v| {
            if v[3] > 1e-3 {
                [v[0] / v[3], v[1] / v[3], v[2] / v[3]]
            } else {
                [0.0; 3]
            }
        })
        .collect();
    // Bilinear onto the upscale's grid at texel centres.
    let coord = |v: usize| -> (isize, f32) {
        let f = (v as f32 + 0.5) / k as f32 - 0.5;
        let f0 = f.floor();
        (f0 as isize, f - f0)
    };
    for y in 0..h {
        let (y0, ty) = coord(y);
        let (ya, yb) = (at(y0, sh), at(y0 + 1, sh));
        for x in 0..w {
            let (x0, tx) = coord(x);
            let (xa, xb) = (at(x0, sw), at(x0 + 1, sw));
            let i = (y * w + x) * 4;
            let corners = [
                correction[ya * sw + xa],
                correction[ya * sw + xb],
                correction[yb * sw + xa],
                correction[yb * sw + xb],
            ];
            let Some(px) = rgba.get_mut(i..i + 3) else {
                continue;
            };
            for (c, value) in px.iter_mut().enumerate() {
                let top = corners[0][c] * (1.0 - tx) + corners[1][c] * tx;
                let bottom = corners[2][c] * (1.0 - tx) + corners[3][c] * tx;
                let add = top * (1.0 - ty) + bottom * ty;
                *value = (f32::from(*value) + add + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    true
}

/// Decode a PNG to RGBA8 with its dimensions (the `png` crate; `sf_image` does not read PNG).
pub fn decode_png_rgba(stem: &str, bytes: &[u8]) -> R<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("{stem}.png: {e}")))?;
    let mut buf = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| schema("png too large"))?
    ];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("{stem}.png: {e}")))?;
    let px = buf.get(..info.buffer_size()).unwrap_or(&[]);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(schema(format!("{stem}.png stayed indexed"))),
    };
    Ok((rgba, info.width, info.height))
}

/// The HD alpha/colour rules applied to one decoded RGBA8 (the upscale lane's PNG or a texture
/// pack's file), then `convert_pixels` under the `hd:` key. The sheet alpha cap, the black-sheet
/// 1-bit mask and the cut-out edge bleed are the ASSETS-02 rules.
///
/// A UI sheet ([`is_ui_sheet`]) takes none of them (ASSETS-02-2): they are rules
/// for the world's alpha-tested cut-outs, the UI blends its alpha. A panel's soft black shadow
/// reads as a black sheet, and the 1-bit mask then drew its half see-through fill solid or not
/// at all.
fn convert_hd_rgba(
    stem: &str,
    mut rgba: Vec<u8>,
    w: u32,
    h: u32,
    source_hash: u64,
    source_bytes: u64,
    reference: Option<&[u8]>,
) -> R<Converted> {
    let ui = is_ui_sheet(stem);
    // The world's rules need the shipped file; a UI sheet is kept as its upscale made it.
    let rules = reference.filter(|_| !ui);
    if let Some(cap) = sheet_alpha_cap(rules) {
        for p in rgba.as_chunks_mut::<4>().0 {
            p[3] = p[3].min(cap);
        }
    }
    // An upscale of a **cut-out** that draws texels its source does not (the upscaler's faint
    // specks in the holes, which the cut-out coverage draws at full opacity, RENDER-01-03) takes
    // the shipped cut-out's mask (ASSETS-02, ours). A copy that spills nothing keeps its own
    // band: that is the upscaler's finer edge, not a defect.
    let mut mask_note = String::new();
    if let Some(source) = rules
        .and_then(|r| sf_image::decode(r).ok())
        .filter(|s| s.faces <= 1 && !is_normal_map(&s.pixels))
    {
        if !sf_assets::curated_textures::is_ground_stem(stem)
            && sf_render::texprep::cut_out_mask_spills(
                &rgba,
                w as usize,
                h as usize,
                &source.pixels,
                source.width as usize,
                source.height as usize,
            )
        {
            let changed = sf_render::texprep::take_cut_out_mask(
                &mut rgba,
                w as usize,
                h as usize,
                &source.pixels,
                source.width as usize,
                source.height as usize,
            );
            if changed > 0 {
                mask_note = format!("{changed} cut-out mask texels from the shipped texture");
            }
        }
    }
    // The upscaler's pale edge band under a cut-out takes the solid colour beside it (a halo of
    // light round every leaf otherwise).
    // A translucent sheet (the install texture's own class) or an effect keeps its soft alpha: the
    // 1-bit mask would turn it into a cut-out (the curated audit flags that).
    // A terrain ground level's alpha is its blend strip: no mask, no bleed (round 46).
    let terrain = sf_assets::curated_textures::is_ground_stem(stem);
    let black_sheet = !stem.starts_with("effect_")
        && !terrain
        && !ui
        && sheet_alpha_cap(rules).is_none()
        && sf_render::texprep::is_black_sheet_cut_out(&rgba, w as usize, h as usize);
    if black_sheet {
        // The shipped sheet's mask is 1-bit; the upscaler's soft ramp of alpha 1..127 round it is
        // blended at its own low opacity and leaves a light seam where two cards meet.
        sf_render::texprep::binarize_cut_out_alpha(&mut rgba);
    }
    if !stem.starts_with("effect_") && !black_sheet && !terrain && !ui {
        sf_render::texprep::bleed_soft_edge_colour(&mut rgba, w as usize, h as usize);
    }
    // The copy is drawn as the sheet it was made as, or as the sheet its shipped picture is: the
    // BC7 noise under the blackened holes must not decide it (ASSETS-02-6). The 1-bit mask
    // with black under it is only right blended.
    let is_sheet = black_sheet || shipped_black_sheet(rules);
    convert_pixels_as(
        &format!("hd:{stem}"),
        stem,
        &rgba,
        w,
        h,
        source_hash,
        source_bytes,
        u64::from(w) * u64::from(h) * 4 * 4 / 3,
        false,
        is_sheet,
    )
    .map(|mut converted| {
        if !mask_note.is_empty() {
            converted.entry.note = if converted.entry.note.is_empty() {
                mask_note
            } else {
                format!("{}; {mask_note}", converted.entry.note)
            };
        }
        converted
    })
}

/// Whether the shipped file `reference` is a black sheet (RENDER-01-07).
fn shipped_black_sheet(reference: Option<&[u8]>) -> bool {
    reference
        .and_then(|r| sf_image::decode(r).ok())
        .is_some_and(|d| {
            sf_render::black_sheet::is_black_sheet_texels(
                &d.pixels,
                d.width as usize,
                d.height as usize,
            )
        })
}

/// The record and files of one HD output a repair re-makes: the HD alpha/colour rules on an
/// already upscaled image (the repair writes the files itself, outside the converter's batch).
pub(crate) type EncodedHd = (Entry, Vec<(String, Vec<u8>)>);

pub(crate) fn encode_hd_repair(
    stem: &str,
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    source_bytes: &[u8],
    reference: &[u8],
) -> R<EncodedHd> {
    let mut converted = convert_hd_rgba(
        stem,
        rgba,
        w,
        h,
        fnv1a64(source_bytes),
        source_bytes.len() as u64,
        Some(reference),
    )?;
    // An edge clean-up made from the source picture is stamped with EDGE_RULE (repair used to
    // leave it 0, so a repaired output still read as outdated).
    converted.entry.edge_rule = EDGE_RULE;
    Ok((converted.entry, converted.files))
}

/// Whether `stem` is a UI atlas: drawn by the screens' own alpha blend, never alpha-tested.
pub(crate) fn is_ui_sheet(stem: &str) -> bool {
    stem.to_ascii_lowercase().starts_with("ui_")
}

/// Whether the cut-out mask rule still changes the HD output `<stem>.ktx2` of `files`: the shipped
/// texture is a cut-out and the output's drawn set is not its mask ([`cut_out_mask_agrees`]). Only
/// an output written before the rule (`texfmt-7`) is asked; one this rule wrote agrees by
/// construction, so a current folder costs no read. `false` for an opaque or soft-sheet output, a
/// terrain level, a normal map, or a source the install does not serve.
fn cut_out_mask_pending(files: &FolderFiles, stem: &str, reference: Option<&[u8]>) -> bool {
    if sf_assets::curated_textures::is_ground_stem(stem) || is_ui_sheet(stem) {
        return false;
    }
    let Some(bytes) = files.read(&format!("{stem}.ktx2")) else {
        return false;
    };
    if sf_image::probe_ktx2_shape_alpha(&bytes).is_err() {
        return false;
    }
    let Some(source) = reference.and_then(|r| sf_image::decode(r).ok()) else {
        return false;
    };
    if source.faces > 1
        || is_normal_map(&source.pixels)
        || !sf_render::texprep::is_cut_out_mask(&source.pixels)
    {
        return false;
    }
    let Some(copy) = sf_render::curated::blocks_of_mip0(&bytes)
        .ok()
        .and_then(|b| b.decode_mip0().ok())
    else {
        return false;
    };
    sf_render::texprep::cut_out_mask_spills(
        &copy.pixels,
        copy.width as usize,
        copy.height as usize,
        &source.pixels,
        source.width as usize,
        source.height as usize,
    )
}

/// An upscaler's PNG: its colour brought back to the install texture first (ASSETS-02-CR1; a
/// normal map keeps its renormalised vectors). A texture pack's file is the artist's colour and
/// does not take this ([`convert_pack_file`]).
fn convert_hd_png(stem: &str, bytes: &[u8], reference: Option<&[u8]>, tiled: bool) -> R<Converted> {
    let hash = fnv1a64(bytes);
    let (mut rgba, w, h) = decode_png_rgba(stem, bytes)?;
    if let Some(source) = reference
        .and_then(|r| sf_image::decode(r).ok())
        .filter(|s| s.faces <= 1 && !is_normal_map(&s.pixels))
    {
        restore_source_colour(
            &mut rgba,
            w,
            h,
            &source.pixels,
            source.width,
            source.height,
            tiled,
            sf_assets::curated_textures::is_ground_stem(stem),
        );
    }
    convert_hd_rgba(stem, rgba, w, h, hash, bytes.len() as u64, reference).map(from_its_source)
}

/// Stamp an output made from its source picture with the edge clean-up's version.
fn from_its_source(mut converted: Converted) -> Converted {
    converted.entry.edge_rule = EDGE_RULE;
    converted
}

/// Bring stale HD outputs up to date **without their PNG sources**: for each `(key, stem, tiled)`
/// the existing `<stem>.ktx2` is decoded (its BC7 blocks), the colour restoration is re-applied
/// against the install texture, and the result is re-encoded; the manifest entry is re-stamped.
/// Returns how many were repaired.
fn repair_hd_outputs(
    stale: &[(String, String, bool)],
    dir: &Path,
    files: &FolderFiles,
    manifest: &mut Manifest,
    totals: &mut Totals,
    install_vfs: Option<&Vfs>,
    install_stems: &BTreeMap<String, String>,
) -> usize {
    let results: Vec<(String, R<Converted>)> = stale
        .par_iter()
        .map(|(key, stem, tiled)| {
            let reference = install_vfs
                .zip(install_stems.get(stem.as_str()))
                .and_then(|(v, k)| v.read_virtual(k).ok());
            (
                key.clone(),
                files
                    .read(&format!("{stem}.ktx2"))
                    .ok_or_else(|| {
                        schema(format!("{stem}.ktx2 is in neither the folder nor its pack"))
                    })
                    .and_then(|bytes| repair_hd_output(stem, &bytes, reference.as_deref(), *tiled)),
            )
        })
        .collect();
    let mut repaired = 0;
    for (key, result) in results {
        match result {
            Ok(c) => {
                let mut ok = true;
                for (name, data) in &c.files {
                    if let Err(e) = std::fs::write(dir.join(name), data) {
                        totals.failed.push(format!("{key}: {name}: {e}"));
                        ok = false;
                    }
                }
                if !ok {
                    continue;
                }
                if c.entry.output.is_empty() {
                    totals.kept_original += 1;
                } else {
                    totals.written += 1;
                }
                totals.source_bytes += c.entry.source_bytes;
                totals.output_bytes += c.entry.output_bytes;
                totals.gpu_before += c.entry.gpu_bytes_before;
                totals.gpu_after += c.entry.gpu_bytes;
                manifest.entries.insert(c.key, c.entry);
                // The repair re-encoded the pixels under this converter's rules, so the entry
                // carries the mask rule now; the shipped source and its hash are recorded for a
                // later repair that may prefer re-upscaling.
                let stem = key.trim_start_matches("hd:").to_string();
                if let Some(e) = manifest.entries.get_mut(&key) {
                    e.mask_rule = sf_assets::curated_textures::MASK_RULE;
                    if let Some(source) = install_stems.get(&stem) {
                        e.source = source.clone();
                        e.shipped_hash = install_vfs
                            .and_then(|v| v.read_virtual(source).ok())
                            .as_deref()
                            .map_or(0, fnv1a64);
                    }
                }
                repaired += 1;
            }
            Err(e) => totals.failed.push(format!("{key}: {e}")),
        }
    }
    if repaired > 0 {
        let _ = manifest.save_if_changed(files);
    }
    repaired
}

/// One HD output rebuilt from its own BC7 blocks (see [`repair_hd_outputs`]).
fn repair_hd_output(
    stem: &str,
    bytes: &[u8],
    reference: Option<&[u8]>,
    tiled: bool,
) -> R<Converted> {
    let image = Ktx2Image::parse(bytes)?;
    let (w, h) = (image.width, image.height);
    let mut rgba = image.into_block_image().decode_mip0()?.pixels;
    if let Some(source) = reference
        .and_then(|r| sf_image::decode(r).ok())
        .filter(|s| s.faces <= 1 && !is_normal_map(&s.pixels))
    {
        restore_source_colour(
            &mut rgba,
            w,
            h,
            &source.pixels,
            source.width,
            source.height,
            tiled,
            sf_assets::curated_textures::is_ground_stem(stem),
        );
    }
    convert_hd_rgba(
        stem,
        rgba,
        w,
        h,
        fnv1a64(bytes),
        bytes.len() as u64,
        reference,
    )
}

/// Decode a texture pack's file (PNG, DDS or TGA) to RGBA8 with its dimensions.
fn decode_pack_image(stem: &str, bytes: &[u8]) -> R<(Vec<u8>, u32, u32)> {
    if bytes.get(..4) == Some(b"\x89PNG".as_slice()) {
        return decode_png_rgba(stem, bytes);
    }
    let image = sf_image::decode(bytes)
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("{stem}: {e}")))?;
    if image.faces > 1 {
        return Err(schema(format!(
            "{stem}: a cube map is not a texture pack image"
        )));
    }
    Ok((image.pixels, image.width, image.height))
}

/// One texture pack file: decoded (any of PNG/DDS/TGA) and converted with the same HD alpha
/// rules the upscale lane's PNG uses.
fn convert_pack_file(stem: &str, bytes: &[u8], reference: Option<&[u8]>) -> R<Converted> {
    let hash = fnv1a64(bytes);
    let (rgba, w, h) = decode_pack_image(stem, bytes)?;
    convert_hd_rgba(stem, rgba, w, h, hash, bytes.len() as u64, reference).map(from_its_source)
}

/// Whether an install texture is current by the **setup's stage record** alone: the converter's
/// record has no entry for it, the stage record (same tool, settings and install) names its output
/// `textures/<stem>.ktx2`, and the folder serves that output loose or from its pack. Consulted per
/// output - a record that names part of the folder never disables it for the rest.
fn adopted_install_texture(
    manifest: &Manifest,
    stand_in: StandIn<'_>,
    files: &FolderFiles,
    stem: &str,
) -> bool {
    let relative = format!("{stem}.ktx2");
    !manifest.entries.contains_key(stem)
        && stand_in.names(&format!("textures/{relative}"))
        && files.present(&relative)
}

/// The HD sources to generate: `(the stem to write, the install key to read)`, sorted by stem.
///
/// Every **install texture** takes one, at its own stem.
///
/// A **ground** is the exception, and the near ground is what decides it (MAP-01-22): the engine
/// draws it from the material row's `texture/landscape_island_<n>_<kind>.dds`, never from a
/// `texture/terrain/..._l<N>.tga` (those are the far chart's thumbnails, `0x008A18D0`). So a
/// ground's HD source is its **`.dds`**, written under the ground's own stem - the name
/// `Art::ground_file` asks the HD folder for first. The `_l<N>` levels are only the stand-in for a
/// ground the install ships without a `.dds`, and then the ground collapses to its largest level
/// (the stem the older lookup asked for, `Art::terrain_texture_at`).
///
/// Before this rule the plan collapsed **every** ground to its largest level, so the HD tier held
/// only a 4x upscale of a 64 px chart thumbnail and the ground's own 256 px `.dds` (the picture the
/// near ground draws) was never upscaled at all. Measured on the owner's pack: 240 of 240 grounds
/// had only `<ground>_l8.ktx2`, and the thumbnail's own detail (mean neighbour difference 11.3) is
/// a quarter of the `.dds`' (45.2) - the low-resolution ground of lane hdground29's brief.
///
/// A ground's base map and its `...D` strip map are distinct stems, so both are covered - that is
/// the rule that leaves no gaps. `skip` holds the stems that already have a `.png` in the folder;
/// `force` regenerates them anyway.
fn hd_source_plan(
    keys: impl IntoIterator<Item = String>,
    filter: &str,
    skip: &std::collections::HashSet<String>,
    force: bool,
) -> Vec<(String, String)> {
    // Grouped by base -> (the source), where a ground's `.dds` beats any level whatever its number.
    let mut sources: BTreeMap<String, HdSource> = BTreeMap::new();
    for key in keys {
        let Some(file) = key.strip_prefix("texture/") else {
            continue;
        };
        if !file.ends_with(".tga") && !file.ends_with(".dds") {
            continue;
        }
        // The HD folder is flat: a file's name is its stem, whatever folder of `texture/` the
        // install keeps it in.
        let stem = texture_stem(file);
        if !stem.contains(filter) {
            continue;
        }
        let level = match stem.rsplit_once("_l") {
            Some((_, level)) if sf_render::texprep::is_terrain_level(&stem) => {
                match level.parse() {
                    Ok(n) => Some(n),
                    Err(_) => continue,
                }
            }
            // Not a level file (the ground's own `.dds`, or foliage, rock, prop): level 0, and a
            // `.dds` is the picture the ground is drawn from.
            _ => None,
        };
        let (base, source) = match level {
            Some(level) => (
                stem.rsplit_once("_l").map(|(base, _)| base.to_string()),
                HdSource::Level {
                    level,
                    stem,
                    key: key.to_string(),
                },
            ),
            None => (
                Some(stem.clone()),
                HdSource::Own {
                    stem,
                    key: key.to_string(),
                },
            ),
        };
        let Some(base) = base else {
            continue;
        };
        match sources.get(&base) {
            // A ground's own file is what the near ground draws: it is never replaced by a level.
            Some(HdSource::Own { .. }) => {}
            // A later level of the same ground wins over an earlier one.
            Some(HdSource::Level { level: had, .. }) => {
                let better = match &source {
                    HdSource::Own { .. } => true,
                    HdSource::Level { level, .. } => level >= had,
                };
                if better {
                    sources.insert(base, source);
                }
            }
            None => {
                sources.insert(base, source);
            }
        }
    }
    let mut plan: Vec<(String, String)> = sources
        .into_values()
        .map(|source| source.stem_and_key())
        .filter(|(stem, _)| force || !skip.contains(stem))
        .collect();
    plan.sort();
    plan
}

/// One base's HD source: the ground's own file, or one of its levels (`hd_source_plan`).
enum HdSource {
    /// `texture/landscape_island_<n>_<kind>.dds`.
    Own { stem: String, key: String },
    /// `texture/terrain/<ground>_l<N>.tga`.
    Level {
        level: u32,
        stem: String,
        key: String,
    },
}

impl HdSource {
    /// The stem the HD file is written under, and the install key to read.
    fn stem_and_key(self) -> (String, String) {
        match self {
            HdSource::Own { stem, key } | HdSource::Level { stem, key, .. } => (stem, key),
        }
    }
}

/// The ground cache's sources (`PERF-01-GPU-61`): `(the stem to write, the install key to read)`
/// for every terrain ground, its largest level, sorted by stem.
///
/// A ground ships as levels (`texture/terrain/<ground>_l1.._l8`,
/// `sf_render::texprep::is_terrain_level`); the loader asks for the largest one's stem
/// (`Art::terrain_texture_in_tier`) and the HD upscale is written under it too, so one entry per
/// ground base is the whole set. The cache is what the renderer's ground array uploads as BC7
/// when HD is off: the picture at the size the shipped tier gives it (256 px), encoded with this
/// file's own encoder and chain rules. `texture/terrain/` holds no flat name the install pass
/// covers, so these stems are the cache's alone.
fn ground_source_plan(
    keys: impl IntoIterator<Item = String>,
    filter: &str,
) -> Vec<(String, String)> {
    // Grouped by base -> (the largest level seen, the level stem to write, the file to read).
    let mut sources: BTreeMap<String, (u32, String, String)> = BTreeMap::new();
    for key in keys {
        let Some(file) = key.strip_prefix("texture/terrain/") else {
            continue;
        };
        if !file.ends_with(".tga") && !file.ends_with(".dds") {
            continue;
        }
        let stem = texture_stem(file);
        if !stem.contains(filter) || !sf_render::texprep::is_terrain_level(&stem) {
            continue;
        }
        let Some((base, level)) = stem.rsplit_once("_l") else {
            continue;
        };
        let Ok(level) = level.parse::<u32>() else {
            continue;
        };
        let entry = sources
            .entry(base.to_string())
            .or_insert((0, stem.clone(), key.to_string()));
        if level >= entry.0 {
            *entry = (level, stem, key);
        }
    }
    let mut plan: Vec<(String, String)> = sources
        .into_values()
        .map(|(_, stem, key)| (stem, key))
        .collect();
    plan.sort();
    plan
}

fn install_root(params: &Value) -> PathBuf {
    default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    )
}

/// The conversion needs the install: without it the HD upscales lose their reference (the sheet
/// cap of cobwebs and spell decals, `sheet_alpha_cap`) and come out Translucent without a word.
fn require_install(params: &Value) -> R<()> {
    let root = install_root(params);
    // A packed install (`base.ofpak`, no `pak/`) is an install too: the mount plan reads the
    // paks' entries out of the pack.
    if root.join("pak").is_dir() || root.join(sf_assets::gamedata::BASE_PACK).is_file() {
        return Ok(());
    }
    Err(schema(format!(
        "assets.convert needs the game install: `{}` has no pak/ folder. Set SPELLFORCE_INSTALL (or pass \
         \"install\") to the install; without it the sheet textures (cobwebs, spell decals) are converted \
         without their reference and come out translucent",
        root.display()
    )))
}

pub(crate) fn mounted_vfs(params: &Value) -> R<Vfs> {
    mount_install(&install_root(params))
}

/// The install's sources as one VFS (its paks, the loose trees and a packed base).
pub(crate) fn mount_install(root: &Path) -> R<Vfs> {
    let discovery = discover(root)?;
    let plan = plan_mounts(
        root,
        &discovery,
        PlanOptions {
            order: MountOrder::Recorded,
            base_tree: true,
            loose_trees: true,
            hash_base: false,
        },
    );
    let mut vfs = Vfs::new();
    apply(&mut vfs, &plan)?;
    Ok(vfs)
}

/// The flat `texture/<file>` entries, one source per stem in the engine's probe order
/// (`.dds` before `.tga`).
fn install_sources(vfs: &Vfs) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for key in vfs.keys() {
        let Some(file) = key.strip_prefix("texture/") else {
            continue;
        };
        if file.contains('/') {
            continue;
        }
        let ext_dds = file.ends_with(".dds");
        if !ext_dds && !file.ends_with(".tga") {
            continue;
        }
        let stem = texture_stem(file);
        if ext_dds || !out.contains_key(&stem) {
            out.insert(stem, key.to_string());
        }
    }
    out
}

/// The install's texture stems, flat and sub-folder alike, each mapped to the key that serves it
/// (a `.dds` over a `.tga`). A texture pack's files are matched against these names, so a pack
/// file replaces the game texture whose stem it carries; a file that matches nothing is reported.
pub(crate) fn install_texture_stems(vfs: &Vfs) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for key in vfs.keys() {
        let Some(file) = key.strip_prefix("texture/") else {
            continue;
        };
        let ext_dds = file.ends_with(".dds");
        if !ext_dds && !file.ends_with(".tga") {
            continue;
        }
        let stem = texture_stem(file);
        if ext_dds || !out.contains_key(&stem) {
            out.insert(stem, key.to_string());
        }
    }
    out
}

/// The texture files in a sub-folder of `texture/` (`texture/terrain/`, `texture/water/`),
/// counted by their first folder. They are textures the game reads — the terrain ground levels
/// and the water frames/normals — but the flat converted tier never serves them, because the
/// loader refuses a sub-folder name (`Art::texture` looks for the flat `texture/<file>`). They
/// are served instead by the HD tier (the ground upscales, `hd_source_plan`) and the decoded
/// path (`water.rs`). The census reports them so a run's "half the install" is accounted for.
fn install_subdir_textures(vfs: &Vfs) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    for key in vfs.keys() {
        let Some(file) = key.strip_prefix("texture/") else {
            continue;
        };
        let Some((folder, _)) = file.split_once('/') else {
            continue;
        };
        if file.ends_with(".dds") || file.ends_with(".tga") {
            *out.entry(folder.to_string()).or_insert(0) += 1;
        }
    }
    out
}

#[derive(Default)]
struct Totals {
    written: usize,
    /// A dry run: the files a real run would write (nothing was written).
    would_write: usize,
    skipped: usize,
    kept_original: usize,
    /// Of `kept_original`: opaque BC1/BC2/BC3 that already upload as blocks.
    opaque_bc_blocks: usize,
    /// Of `kept_original`: mip 0 not whole 4x4 blocks.
    shape: usize,
    /// Of `kept_original`: cube maps.
    cube_maps: usize,
    failed: Vec<String>,
    source_bytes: u64,
    output_bytes: u64,
    gpu_before: u64,
    gpu_after: u64,
}

/// A conversion job: the output key, the stem, the source bytes and (HD only) the install
/// texture's bytes.
/// The last field (HD upscale PNGs only) says the texture tiles (terrain, water): its colour
/// restoration wraps at the edges.
type Job = (String, String, Vec<u8>, Option<Vec<u8>>, bool);

/// One batch through the workers; results are folded into the manifest and written to disk.
/// `hd` selects the upscale PNG path, `pack` the texture-pack path (PNG/DDS/TGA). Returns the
/// keys whose outputs were written (a failed entry keeps the record it had).
fn run_batch(
    jobs: Vec<Job>,
    dir: &Path,
    manifest: &mut Manifest,
    totals: &mut Totals,
    opts: Opts,
    hd: bool,
    pack: bool,
) -> Vec<String> {
    let results: Vec<(String, R<Converted>)> = jobs
        .par_iter()
        .map(|(key, stem, bytes, reference, tiled)| {
            let done = if pack {
                convert_pack_file(stem, bytes, reference.as_deref())
            } else if hd {
                convert_hd_png(stem, bytes, reference.as_deref(), *tiled)
            } else {
                convert_install_texture(stem, bytes, opts)
            };
            (key.clone(), done)
        })
        .collect();
    let mut written = Vec::new();
    for (key, result) in results {
        match result {
            Ok(c) => {
                let mut ok = true;
                for (name, data) in &c.files {
                    if let Err(e) = std::fs::write(dir.join(name), data) {
                        totals.failed.push(format!("{key}: {name}: {e}"));
                        ok = false;
                    }
                }
                if !ok {
                    continue;
                }
                if c.entry.output.is_empty() {
                    totals.kept_original += 1;
                    match c.keep {
                        Keep::OpaqueBcBlocks => totals.opaque_bc_blocks += 1,
                        Keep::Shape => totals.shape += 1,
                        Keep::CubeMap => totals.cube_maps += 1,
                        Keep::Written => {}
                    }
                } else {
                    totals.written += 1;
                    written.push(c.key.clone());
                }
                totals.source_bytes += c.entry.source_bytes;
                totals.output_bytes += c.entry.output_bytes;
                totals.gpu_before += c.entry.gpu_bytes_before;
                totals.gpu_after += if c.entry.output.is_empty() {
                    c.entry.gpu_bytes_before
                } else {
                    c.entry.gpu_bytes
                };
                manifest.entries.insert(c.key, c.entry);
            }
            Err(e) => totals.failed.push(format!("{key}: {e}")),
        }
    }
    written
}

fn progress(
    stage: Stage,
    watcher: &Watcher,
    done: usize,
    total: usize,
    totals: &Totals,
    started: Instant,
) {
    eprintln!(
        "[assets.convert] {}: {done}/{total} ({:.0}%)  written {}  skipped {}  original-kept {}  failed {}  out {:.1} MiB  {:.0} s",
        stage.label(),
        100.0 * done as f64 / total.max(1) as f64,
        totals.written,
        totals.skipped,
        totals.kept_original,
        totals.failed.len(),
        totals.output_bytes as f64 / 1_048_576.0,
        started.elapsed().as_secs_f64()
    );
    watcher.report(Progress {
        written: totals.written,
        skipped: totals.skipped,
        failed: totals.failed.len(),
        ..Progress::counted(stage, done, total)
    });
}

/// The HD source pass's counters and its work, for one progress line.
struct UpscaleLine<'a> {
    machine: &'a crate::jobs::Machine,
    total: usize,
    work_px: u64,
    written: usize,
    skipped: usize,
    failed: usize,
}

/// One line of the HD source pass: its item count and its work in input pixels.
fn upscale_progress(watcher: &Watcher, line: &UpscaleLine, done: usize, done_px: u64) {
    watcher.report(Progress {
        written: line.written,
        skipped: line.skipped,
        failed: line.failed,
        work: line.work_px,
        done_work: done_px,
        machine: line.machine.clone(),
        ..Progress::counted(Stage::Upscale, done, line.total)
    });
}

/// The `.png` names in `dir` (lower case), empty when the folder is absent: a packed install
/// keeps no PNG, and the upscale's plan still has to be computed from the pack's records.
fn png_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.ends_with(".png").then_some(name)
        })
        .collect()
}

/// The stems of a folder's HD sources (`<stem>.png`), sorted and lower case.
fn source_stems(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = png_names(dir)
        .into_iter()
        .map(|name| name.trim_end_matches(".png").to_string())
        .collect();
    out.sort();
    out
}

/// The bytes of one HD source: the folder's PNG first (the one this run uses), the cache's copy
/// second (a dry run sees no link, and the setup makes one before a real run).
fn source_bytes(dir: &Path, cache: Option<&Path>, stem: &str) -> Option<Vec<u8>> {
    let name = format!("{stem}.png");
    std::fs::read(dir.join(&name))
        .ok()
        .or_else(|| cache.and_then(|cache| std::fs::read(cache.join(&name)).ok()))
}

fn gamedata_root(params: &Value) -> R<GamedataDir> {
    match params.get("gamedata").and_then(Value::as_str) {
        Some(p) => Ok(GamedataDir::at(PathBuf::from(p))),
        None => GamedataDir::resolve()
            .ok_or_else(|| schema("no game folder: set OPENFORCE_GAMEDATA or LOCALAPPDATA")),
    }
}

/// `assets.convert`.
pub fn cmd_assets_convert(ctx: &Context, params: &Value) -> R<Value> {
    cmd_assets_convert_with(ctx, params, &crate::jobs::Watcher::silent())
}

/// `assets.convert`, reporting progress to `watcher` and stopping between batches when it asks
/// to (the setup programme's bars and Stop button; a CLI call uses the silent watcher).
///
/// A stopped run returns the same report with `"cancelled": true`; the manifest of the batch it
/// had just finished is already on disk, so the next run continues from there.
pub fn cmd_assets_convert_with(
    _ctx: &Context,
    params: &Value,
    watcher: &crate::jobs::Watcher,
) -> R<Value> {
    require_install(params)?;
    let gd = gamedata_root(params)?;
    let textures = gd.textures_dir();
    let hd_dir = gd.textures_hd_dir();
    let threads = params.get("threads").and_then(Value::as_u64).map_or_else(
        || std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).max(1)),
        |t| t.clamp(1, 64) as usize,
    );
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(usize::MAX, |l| l as usize);
    let do_install = params
        .get("install_textures")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let do_hd = params.get("hd").and_then(Value::as_bool).unwrap_or(true);
    let sidecars = params
        .get("sidecars")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
    // `force`: convert the selected entries again even when the manifest calls them current
    // (a rule change that keeps the tool version, e.g. the terrain rule of round 46).
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let alpha_only = params
        .get("alpha_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // `dry`: report what a run would do and write nothing (the setup's `--dry-run`).
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    // `normal_maps`: generate the tangent-space normal maps of the ground and building textures
    // from their HD colour (ours, RENDER-01-90). `filter` narrows the stems.
    let normal_maps = params
        .get("normal_maps")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // The setup's own stage record's outputs (`openforce-setup.json`): an install packed by a
    // build that did not embed the converter's manifest has no per-entry record, and the stage
    // record (same tool, same settings, same install) is then the only evidence. It is consulted
    // **only** when the folder has no record at all; a record that is there is per entry and wins.
    let trusted: std::collections::BTreeSet<String> = params
        .get("trusted")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let stand_in = StandIn::new(&trusted);
    let opts = Opts { sidecars, all };
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither a filter nor a
    // limit named, the call would convert the whole install - the work itself. The answer is a
    // refusal that names what a conversion run says, before the install is walked. `limit: 0`
    // selects nothing and answers dryly. A `pack_source` alone is a bounded job (one folder), so
    // it is not a parameterless reach.
    if filter.is_empty()
        && limit == usize::MAX
        && params.get("pack_source").is_none()
        && !normal_maps
    {
        return Err(Error::new(ErrorKind::Schema)
            .context(
                "assets.convert: name what to convert (filter, or limit for the whole install); \
                 a parameterless call would convert the whole install",
            )
            .context("see: sfkit command schema assets.convert"));
    }
    // `limit: 0` selects no texture at all: a dry report, and nothing is converted.
    if limit == 0 {
        return Ok(json!({
            "status": "dry",
            "read_semantics": "limit 0 selects no texture; nothing was converted",
            "gamedata": gd.root().display().to_string(),
            "install_textures": do_install,
            "hd": do_hd,
            "converted": 0,
            "skipped": 0,
            "failed": 0,
            "textures": { "written": 0, "skipped": 0, "failed": 0 },
            "textures_hd": { "found": 0, "written": 0, "skipped": 0, "failed": 0 },
        }));
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .map_err(|e| Error::new(ErrorKind::Internal).context(format!("thread pool: {e}")))?;
    let started = Instant::now();
    let mut cancelled = false;
    let mut install_totals = Totals::default();
    let mut hd_totals = Totals::default();
    // The HD outputs already current without a PNG source (a packed install keeps none), and the
    // sources a dry run would make (hours): both belong to the stage's census.
    let mut hd_current_without_png = 0usize;
    let mut hd_would_generate = 0usize;
    // The current HD outputs an older Real-ESRGAN model made (owner 2026-12-06): the set the
    // setup upscales again once with 4xLSDIRCompact C3. The setup shows its size before the work.
    let mut hd_old_model = 0usize;
    // How many outputs this run keeps because the setup's own stage record names them (the
    // folder's record has no entry: an install packed before the records were embedded).
    let mut install_adopted = 0usize;
    let mut hd_adopted = 0usize;
    // The HD outputs the record calls current, and those whose own PNG is another picture than the
    // one they were made from. Both outlive the upscale block: the encode pass and the report read
    // them.
    let mut hd_current_stems: Vec<String> = Vec::new();
    let mut hd_changed_source = 0usize;
    // The sources the setup keeps outside the install (`hd_cache`) and their folder, and the stems
    // of those sources: a dry run plans against them (a real run links them in first).
    let mut hd_cached: Vec<String> = Vec::new();
    let mut hd_cache_dir: Option<PathBuf> = None;
    // The folder as a re-run sees it: the loose files with the folder pack behind them. The
    // installer seals `textures/` and `textures_hd/` and removes the loose copies, so the record
    // and the current outputs are read through the pack (`docs/spec/ASSETS-04-PACK.md`).
    let textures_files = FolderFiles::open(gd.root(), "textures");
    let hd_files = FolderFiles::open(gd.root(), "textures_hd");
    if !dry {
        std::fs::create_dir_all(&textures).map_err(io("create textures folder"))?;
    }
    // One currency rule, the one `hdmesh`, `face` and `audio_convert` already follow: the
    // folder's own record decides **per output**, and an output the record has no entry for is
    // current when the setup's stage record (same tool, settings and install) names that exact
    // file. Never all-or-nothing: a record that exists but names only part of the folder must not
    // throw the stand-in away for the rest (the owner's 2026-11-25 run: `textures_hd.ofpak`
    // carried an empty record, which made the next run upscale all 4,666 sources again).
    let mut manifest = Manifest::load_in(&textures_files);
    // The full census of the install's textures, for the report (item 1): the flat stems the
    // converted tier serves, and the sub-folder files it never does (terrain/water).
    let mut flat_stems = 0usize;
    let mut subdir_textures: BTreeMap<String, usize> = BTreeMap::new();
    // The ground cache's report ([`ground_source_plan`]'s stage), null when the install pass
    // did not run.
    let mut ground_report = Value::Null;
    if do_install {
        let vfs = mounted_vfs(params)?;
        let all_sources = install_sources(&vfs);
        flat_stems = all_sources.len();
        subdir_textures = install_subdir_textures(&vfs);
        let mut sources: Vec<(String, String)> = all_sources
            .into_iter()
            .filter(|(stem, _)| stem.contains(&filter))
            .collect();
        sources.truncate(limit);
        let total = sources.len();
        let mut done = 0usize;
        for batch in sources.chunks(BATCH) {
            let mut jobs = Vec::new();
            for (stem, key) in batch {
                // The record has no entry for it and the setup's stage record names this output:
                // current as it stands, and its source need not even be read.
                if !force && adopted_install_texture(&manifest, stand_in, &textures_files, stem) {
                    install_adopted += 1;
                    install_totals.skipped += 1;
                    continue;
                }
                match vfs.read_virtual(key) {
                    Ok(bytes) => {
                        // A packed install has no loose output: the folder's files decide.
                        if !force && manifest.is_current_in(&textures_files, stem, fnv1a64(&bytes))
                        {
                            install_totals.skipped += 1;
                        } else {
                            jobs.push((stem.clone(), stem.clone(), bytes, None, false));
                        }
                    }
                    Err(e) => install_totals.failed.push(format!("{key}: {e}")),
                }
            }
            if dry {
                install_totals.would_write += jobs.len();
            } else {
                let wrote = !jobs.is_empty();
                pool.install(|| {
                    run_batch(
                        jobs,
                        &textures,
                        &mut manifest,
                        &mut install_totals,
                        opts,
                        false,
                        false,
                    )
                });
                if wrote {
                    manifest.save_if_changed(&textures_files)?;
                }
            }
            done += batch.len();
            progress(
                Stage::Textures,
                watcher,
                done,
                total,
                &install_totals,
                started,
            );
            if watcher.cancelled() {
                cancelled = true;
                break;
            }
        }
        // The ground cache (`PERF-01-GPU-61`): the terrain's ground pictures as BC7 in
        // `textures/`, the form the renderer's ground array uploads when the HD setting is off
        // (with HD on the upscale below serves the same array). Small (one 256 px picture a
        // ground) and resumed by the manifest, like every other entry here. It is written
        // whatever the HD setting: a player who turns HD off keeps the compressed ground.
        if !cancelled {
            let keys: Vec<String> = vfs.keys().iter().map(|k| (*k).to_string()).collect();
            let plan = ground_source_plan(keys, &filter);
            let mut ground_totals = Totals::default();
            let mut jobs: Vec<Job> = Vec::new();
            for (stem, key) in &plan {
                if !force && adopted_install_texture(&manifest, stand_in, &textures_files, stem) {
                    install_adopted += 1;
                    ground_totals.skipped += 1;
                    continue;
                }
                match vfs.read_virtual(key) {
                    Ok(bytes) => {
                        if !force && manifest.is_current_in(&textures_files, stem, fnv1a64(&bytes))
                        {
                            ground_totals.skipped += 1;
                        } else {
                            jobs.push((stem.clone(), stem.clone(), bytes, None, false));
                        }
                    }
                    Err(e) => ground_totals.failed.push(format!("{key}: {e}")),
                }
            }
            let encode_started = Instant::now();
            if !jobs.is_empty() {
                if dry {
                    ground_totals.would_write += jobs.len();
                } else {
                    pool.install(|| {
                        run_batch(
                            jobs,
                            &textures,
                            &mut manifest,
                            &mut ground_totals,
                            Opts {
                                sidecars: false,
                                all: true,
                            },
                            false,
                            false,
                        )
                    });
                    manifest.save_if_changed(&textures_files)?;
                }
            }
            let encode_seconds = encode_started.elapsed().as_secs_f64();
            eprintln!(
                "[assets.convert] grounds: {} ground(s): {} written, {} current, {} failed, \
                 {:.1} MiB, encode {:.1} s",
                plan.len(),
                ground_totals.written,
                ground_totals.skipped,
                ground_totals.failed.len(),
                ground_totals.output_bytes as f64 / 1_048_576.0,
                encode_seconds
            );
            ground_report = json!({
                "layers": plan.len(),
                "written": ground_totals.written,
                "skipped": ground_totals.skipped,
                "failed": ground_totals.failed.len(),
                "failures": ground_totals.failed.iter().take(20).cloned().collect::<Vec<_>>(),
                "output_mib": ground_totals.output_bytes as f64 / 1_048_576.0,
                "seconds": encode_seconds,
            });
        }
    }
    let install_vfs = if do_hd {
        mounted_vfs(params).ok()
    } else {
        None
    };
    // The install textures by stem (the reference of the colour restoration and the sheet cap, and
    // of the cut-out mask rule): needed by the HD plan below, so it is read here.
    let install_stems: BTreeMap<String, String> = install_vfs
        .as_ref()
        .map(install_texture_stems)
        .unwrap_or_default();
    let mut hd_found = 0usize;
    // Which upscaler made the HD sources of this run ("" when none ran).
    let mut hd_backend = String::new();
    // The upscaler policy's visible state (owner 2026-11-27): the warning a CPU run carries, the
    // per-texture GPU refusals that kept the CPU resize, and the release check's failure.
    let mut upscale_warning: Option<String> = None;
    let mut hd_refusals: Vec<String> = Vec::new();
    let mut hd_refused = 0usize;
    let mut hd_written_by_cpu = 0usize;
    let allow_cpu = params
        .get("allow_cpu_upscale")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || params
            .get("force_cpu")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || std::env::var_os("OPENFORCE_UPSCALE_CPU").is_some_and(|v| v != "0");
    let strict_upscale = params
        .get("strict_upscale")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if do_hd && !dry {
        let _ = std::fs::create_dir_all(&hd_dir);
    }
    // A packed install has no `textures_hd/` folder: the record and the outputs come from the
    // pack, and a dry run must read them without creating anything.
    if do_hd && (hd_dir.is_dir() || hd_files.packed() || dry) {
        // `hd_upscale`: generate the HD sources a folder has none for (round 48, objhd-r48).
        // Every **install texture** takes one (`factor`x Lanczos, channel-separated - RGB
        // resampled opaque, the alpha plane alone; one premultiplied pass would zero the RGB
        // under a ground's transparent blend strips and darken a cut-out's edge) into
        // `textures_hd/<stem>.png`, where the `.png` conversion below picks it up like any HD
        // source. **Level files collapse to their base**: a texture shipped as `x_l1..x_l8`
        // (`sf_render::texprep::is_terrain_level`, the grounds' levels - the flat `texture/`
        // tree and `texture/terrain/` alike) upscales from its largest level and is written
        // under that level's stem (`x_l8`), the name the loader's HD lookup asks for; every
        // other texture keeps its stem. That is the rule that leaves no gaps: a ground's base
        // map, its `...D` strip map and any foliage/rock/prop texture all get a source.
        // `force` regenerates the sources that are already there (a folder upscaled by another
        // tool is replaced); `filter` and `limit` bound a run.
        let hd_upscale = params
            .get("hd_upscale")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        if !matches!(hd_upscale, 0 | 2 | 4 | 8) {
            return Err(schema(format!(
                "assets.convert: hd_upscale must be 2, 4 or 8 (or 0 for none), not {hd_upscale}"
            )));
        }
        // `hd_downscale` halves the upscale with a good filter before the encode, so `4/2` is a
        // "downscaled x2" and `8/2` a "downscaled x4" (the owner's order of 11-08).
        let hd_downscale = params
            .get("hd_downscale")
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        if !matches!(hd_downscale, 1 | 2) {
            return Err(schema(format!(
                "assets.convert: hd_downscale must be 1 or 2, not {hd_downscale}"
            )));
        }
        // `hd_detail` / `hd_blend` (texgentle58): the gentler upscale. `hd_detail` keeps that
        // percent of the model's detail on textured art (15 % of it on flat art, the source's
        // variance mask), `hd_blend` keeps it uniformly; both 0 is the model's own result.
        let hd_detail = params.get("hd_detail").and_then(Value::as_u64).unwrap_or(0) as u32;
        if hd_detail > 100 {
            return Err(schema(format!(
                "assets.convert: hd_detail must be 0..=100, not {hd_detail}"
            )));
        }
        let hd_blend = params.get("hd_blend").and_then(Value::as_u64).unwrap_or(0) as u32;
        if hd_blend > 100 {
            return Err(schema(format!(
                "assets.convert: hd_blend must be 0..=100, not {hd_blend}"
            )));
        }
        // The upscaler of every source this run made (stem -> id), and the existing sources an
        // older run left that were checked and are fine: both are stamped on the entries below.
        let mut made: BTreeMap<String, String> = BTreeMap::new();
        let mut verified_stems: Vec<String> = Vec::new();
        // The sources the upscaler's own rules keep as they are: stamped below, so no later run
        // decodes them to skip them again.
        let mut kept_stems: Vec<String> = Vec::new();
        // The HD outputs whose cut-out mask rule (texfmt-7 -> texfmt-8) still changes them: the
        // shipped texture is a cut-out and the output does not draw its mask. The plan fills them;
        // the encode loop and the repair pass below read them.
        let mut mask_pending: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        let mut mask_current: Vec<String> = Vec::new();
        if hd_upscale >= 2 {
            if let Ok(vfs) = mounted_vfs(params) {
                // Real-ESRGAN on the GPU when the tool is there and a Vulkan device answers; the
                // Lanczos resampler otherwise. The owner's policy (2026-11-27): a missing tool or
                // device **fails the run with the reason**; the CPU is used only when the caller
                // passed the explicit flag, and then it is a visible warning, never a silent
                // fallback. Decided before the staleness pass: a run that can use Real-ESRGAN is
                // the one that replaces a source the CPU filter made.
                let scratch = gd.root().join("tools").join("upscale_scratch");
                let backend = gpu_upscale::choose_backend(
                    gpu_upscale::find_tool(gd.root()),
                    allow_cpu,
                    |tool| gpu_upscale::vulkan_probe(tool, &scratch.join("probe")),
                );
                let gpu = matches!(backend, gpu_upscale::Backend::Gpu(_));
                // Deferred until the plan is known (below): a run with no source to upscale uses
                // no backend and must not fail for one it never touches (a current install).
                let policy = cpu_upscale_policy(&backend, allow_cpu);
                // The stamp of the tool this run would use; a refusal is recorded with it.
                let gpu_stamp = match &backend {
                    gpu_upscale::Backend::Gpu(tool) => Some(tool.version()),
                    gpu_upscale::Backend::Lanczos(_) => None,
                };
                hd_backend = backend.describe();
                eprintln!("[assets.convert] hd_upscale backend: {hd_backend}");
                // The sources in the folder, and those the setup keeps outside the install
                // (`hd_cache`, `--keep-hd-sources`). A real run links the cache's back before it
                // looks, so a dry run must count them too: its plan is the real run's plan.
                let hd_cache = params
                    .get("hd_cache")
                    .and_then(Value::as_str)
                    .map(Path::new);
                hd_cached = hd_cache.map(source_stems).unwrap_or_default();
                hd_cache_dir = hd_cache.map(Path::to_path_buf);
                let mut png_stems: std::collections::HashSet<String> =
                    source_stems(&hd_dir).into_iter().collect();
                png_stems.extend(hd_cached.iter().cloned());
                let prior = Manifest::load_in(&hd_files);

                // The HD outputs the folder serves that are **current**, judged from the record
                // alone - no source is needed, and none is looked at. A current output stays
                // whatever became of its PNG: present, stashed, restored or gone (the owner's
                // 2026-11-25 install holds 4,666 outputs and no PNG at all). The record decides
                // per output; an output it has no entry for is current when the setup's stage
                // record names that exact file.
                if !force {
                    let mut outputs: Vec<String> =
                        sf_assets::curated_textures::stems_in_sources(&gd.sources(), "textures_hd")
                            .into_iter()
                            .collect();
                    outputs.sort();
                    for stem in outputs {
                        let key = format!("hd:{stem}");
                        let Some(entry) = prior.entries.get(&key) else {
                            if stand_in.names(&format!("textures_hd/{stem}.ktx2"))
                                && hd_files.present(&format!("{stem}.ktx2"))
                            {
                                hd_adopted += 1;
                                hd_current_stems.push(stem);
                            }
                            continue;
                        };
                        // An output an older model made: the mismatch is what makes the folder
                        // rebuild once, whatever else makes it stale. Counted before the tool
                        // check, so a folder a converter bump also reaches still says why.
                        if entry.upscale == UPSCALE_GPU_LEGACY {
                            hd_old_model += 1;
                        }
                        if !sf_assets::curated_textures::entry_tool_is_current(&key, &entry.tool) {
                            continue;
                        }
                        let output = if entry.output.is_empty() {
                            format!("{stem}.ktx2")
                        } else {
                            entry.output.clone()
                        };
                        if !hd_files.present(&output) {
                            continue;
                        }
                        // An entry that recorded no upscaler is current as it stands: the pixels
                        // it would be judged by are the **source's**, which is a working file this
                        // install does not have to keep.
                        if upscale_is_stale(&entry.upscale, gpu_stamp.as_deref(), || false) {
                            continue;
                        }
                        // The cut-out mask rule: an output of the previous converter that does
                        // not draw its shipped cut-out's mask is made again; one that agrees is
                        // current, and is re-stamped once this run writes anything.
                        if entry.tool == sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS {
                            let reference = install_vfs
                                .as_ref()
                                .zip(install_stems.get(stem.as_str()))
                                .and_then(|(v, k)| v.read_virtual(k).ok());
                            if cut_out_mask_pending(&hd_files, &stem, reference.as_deref()) {
                                mask_pending.insert(stem.clone());
                                continue;
                            }
                            mask_current.push(key.clone());
                        }
                        // A source that is here and is another picture than the one the output was
                        // made from (the player's own PNG, another upscaler's) re-encodes the
                        // output - a *changed* source only: a restored one is the same bytes.
                        if let Some(bytes) = source_bytes(&hd_dir, hd_cache, &stem) {
                            if entry.source_hash != 0 && fnv1a64(&bytes) != entry.source_hash {
                                hd_changed_source += 1;
                                continue;
                            }
                        }
                        hd_current_stems.push(stem);
                    }
                    // A source an older run made with the nearest-copy kernel (regress17), or with
                    // the CPU filter while Real-ESRGAN was meant to make it, is made again - but
                    // only for an output that has to be rebuilt anyway: its stem leaves the
                    // "already there" set, so the plan below includes it. The entry's recorded
                    // upscaler (or, for an entry from before it was recorded, the pixels) decides.
                    let judged: Vec<(String, bool, bool)> = png_stems
                        .iter()
                        .filter(|stem| !hd_current_stems.contains(stem))
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_par_iter()
                        .map(|stem| {
                            let recorded = prior
                                .entries
                                .get(&format!("hd:{stem}"))
                                .map_or("", |e| e.upscale.as_str());
                            let mut looked = false;
                            let stale = upscale_is_stale(recorded, gpu_stamp.as_deref(), || {
                                looked = true;
                                source_bytes(&hd_dir, hd_cache, &stem)
                                    .and_then(|b| decode_png_rgba(&stem, &b).ok())
                                    .is_some_and(|(px, w, h)| is_nearest_copy(&px, w, h))
                            });
                            (stem, stale, looked && !stale)
                        })
                        .collect();
                    let mut redo = 0usize;
                    for (stem, stale, ok) in judged {
                        if stale {
                            png_stems.remove(&stem);
                            redo += 1;
                        } else if ok {
                            verified_stems.push(stem);
                        }
                    }
                    if redo > 0 {
                        eprintln!(
                            "[assets.convert] {redo} HD sources were made by an older upscale kernel{}; they are made again",
                            if gpu { " or the CPU filter" } else { "" }
                        );
                    }
                    // They need no source: they leave the generation plan below.
                    for stem in &hd_current_stems {
                        png_stems.insert(stem.clone());
                    }
                }
                // The cache's sources count as present for the plan (a real run links them in).
                let current_without_png = hd_current_stems
                    .iter()
                    .filter(|stem| !hd_dir.join(format!("{stem}.png")).is_file())
                    .count();
                hd_current_without_png = current_without_png;
                let keys: Vec<String> = vfs.keys().iter().map(|k| (*k).to_string()).collect();
                let sources = hd_source_plan(keys, &filter, &png_stems, force);
                // The policy, now that the work is known: a source to upscale needs the GPU (or
                // the explicit CPU flag, with its warning); a run with none (every output
                // current) is not an HD run and must not fail for a backend it never uses.
                match &policy {
                    Ok(Some(warning)) => {
                        eprintln!("[assets.convert] WARNING: {warning}");
                        upscale_warning = Some(warning.clone());
                    }
                    Ok(None) => {}
                    Err(_) if sources.is_empty() => {}
                    Err(why) => return Err(schema(why.clone())),
                }
                let mut generated = 0usize;
                let mut skipped = 0usize;
                let mut gpu_done = 0usize;
                let mut failures: Vec<String> = Vec::new();
                // The pass's work, in **input pixels**, counted before the first texture is
                // upscaled: a texture's cost follows its texels, not its count (a 1024² ground is
                // a thousand 32² props), so this is the only honest unit for a time left. Only
                // the sources this run makes are counted (the stale/missing ones: the plan
                // already dropped the current). The header is read, not decoded.
                let work_px: Vec<u64> = sources
                    .iter()
                    .map(|(_, key)| {
                        vfs.read_virtual(key)
                            .ok()
                            .and_then(|bytes| sf_image::probe_shape(&bytes).ok())
                            .map_or(0, |(_, w, h)| u64::from(w) * u64::from(h))
                    })
                    .collect();
                let work_total: u64 = work_px.iter().copied().sum();
                let machine = backend.machine();
                if !sources.is_empty() {
                    eprintln!(
                        "[assets.convert] hd_upscale work: {} source(s), {:.1} input Mpx ({})",
                        sources.len(),
                        work_total as f64 / 1_000_000.0,
                        machine.label
                    );
                }
                // The work's line before any of it is done: the setup's estimate starts from the
                // whole plan instead of guessing, and it names the backend in its log.
                let tick = |done: usize, px: u64, written: usize, skipped: usize, failed: usize| {
                    upscale_progress(
                        watcher,
                        &UpscaleLine {
                            machine: &machine,
                            total: sources.len(),
                            work_px: work_total,
                            written,
                            skipped,
                            failed,
                        },
                        done,
                        px,
                    );
                };
                tick(0, 0, 0, 0, 0);
                let mut up_done = 0usize;
                let mut up_px = 0u64;
                let mut up_cancelled = false;
                let finish =
                    |write_stem: &str, rgba: Vec<u8>, w: u32, h: u32| -> Result<(), String> {
                        let (rgba, w, h) = if hd_downscale == 2 {
                            downscale_half_rgba_channel_separated(&rgba, w, h)
                                .ok_or("the downscale refused the image")?
                        } else {
                            (rgba, w, h)
                        };
                        let png = encode_png(&rgba, w, h).map_err(|e| e.to_string())?;
                        std::fs::write(hd_dir.join(format!("{write_stem}.png")), png)
                            .map_err(|e| e.to_string())
                    };
                let lanczos =
                    |image: &sf_image::DecodedImage| -> Result<(Vec<u8>, u32, u32), String> {
                        upscale_rgba_channel_separated(
                            &image.pixels,
                            image.width,
                            image.height,
                            hd_upscale,
                        )
                        .ok_or_else(|| "the upscale refused the image".to_string())
                    };
                let note = |failures: &mut Vec<String>, line: String| {
                    if failures.len() < 12 {
                        failures.push(line);
                    }
                };
                if dry {
                    // The plan is the answer: a real run would make these sources (hours).
                    hd_would_generate = sources.len();
                } else {
                    match &backend {
                        gpu_upscale::Backend::Gpu(tool) => {
                            // Batches of textures per launch; memory stays bounded. Each batch moves
                            // the stage's line and its work (the batch's input pixels); a stop is
                            // obeyed between batches, so a four-hour pass is not a four-hour wait.
                            for (batch, batch_px) in sources.chunks(256).zip(work_px.chunks(256)) {
                                let mut decoded: Vec<(String, String, sf_image::DecodedImage)> =
                                    Vec::new();
                                for (write_stem, key) in batch {
                                    let image =
                                        vfs.read_virtual(key).map_err(|e| e.to_string()).and_then(
                                            |b| sf_image::decode(&b).map_err(|e| e.to_string()),
                                        );
                                    match image {
                                        Ok(image) => {
                                            if gpu_upscale::skip_reason(
                                                key,
                                                image.width,
                                                image.height,
                                                gpu_upscale::output_factor(
                                                    hd_upscale,
                                                    hd_downscale,
                                                ),
                                            )
                                            .is_some()
                                            {
                                                skipped += 1;
                                                kept_stems.push(write_stem.clone());
                                            } else {
                                                decoded.push((
                                                    write_stem.clone(),
                                                    key.clone(),
                                                    image,
                                                ));
                                            }
                                        }
                                        Err(reason) => {
                                            note(
                                                &mut failures,
                                                format!("{write_stem} <- {key}: {reason}"),
                                            );
                                        }
                                    }
                                }
                                let items: Vec<gpu_upscale::GpuItem> = decoded
                                    .iter()
                                    .map(|(_, key, image)| gpu_upscale::GpuItem {
                                        key: key.clone(),
                                        rgba: image.pixels.clone(),
                                        width: image.width,
                                        height: image.height,
                                    })
                                    .collect();
                                // Each texture is halved and written as it comes off the GPU,
                                // on every core, while the tool runs the next chunk.
                                let gentle = gpu_upscale::Gentle {
                                    detail: hd_detail,
                                    blend: hd_blend,
                                };
                                let outcomes = gpu_upscale::upscale_batch_gentle(
                                    tool,
                                    &items,
                                    hd_upscale,
                                    gentle,
                                    &scratch,
                                    |index, result| {
                                        let Some((write_stem, key, image)) = decoded.get(index)
                                        else {
                                            return (String::new(), None, Err(String::new()));
                                        };
                                        let (id, refusal, outcome) = match result {
                                            Ok(up) => (
                                                gpu_upscale::upscale_id(key).to_string(),
                                                None,
                                                Ok(up),
                                            ),
                                            // The GPU pass failed on this one: Lanczos keeps the
                                            // source, and the refusal is recorded with the tool's
                                            // stamp so the next run does not run it through the
                                            // GPU again. The owner's policy: it is a warning,
                                            // listed, and `--strict-upscale` turns the list into
                                            // a failure.
                                            Err(why) => (
                                                gpu_stamp.clone().map_or_else(
                                                    || UPSCALE_CPU.to_string(),
                                                    |v| format!("{}-{v}", gpu_upscale::REFUSED),
                                                ),
                                                Some(why),
                                                lanczos(image),
                                            ),
                                        };
                                        let written = outcome.and_then(|(rgba, w, h)| {
                                            finish(write_stem, rgba, w, h)
                                        });
                                        (id, refusal, written)
                                    },
                                );
                                for ((write_stem, key, _), (id, refusal, written)) in
                                    decoded.iter().zip(outcomes)
                                {
                                    if let Some(why) = refusal {
                                        eprintln!(
                                            "[assets.convert]   {write_stem}: GPU pass failed ({why}); kept the CPU resize, retried when the tool changes"
                                        );
                                        hd_refused += 1;
                                        if hd_refusals.len() < 100 {
                                            hd_refusals.push(format!("{write_stem}: {why}"));
                                        }
                                    }
                                    match written {
                                        Ok(()) => {
                                            generated += 1;
                                            gpu_done += usize::from(
                                                id == UPSCALE_GPU || id == UPSCALE_GPU_BLEND,
                                            );
                                            made.insert(write_stem.clone(), id);
                                        }
                                        Err(reason) => {
                                            note(
                                                &mut failures,
                                                format!("{write_stem} <- {key}: {reason}"),
                                            );
                                        }
                                    }
                                }
                                up_done += batch.len();
                                up_px += batch_px.iter().sum::<u64>();
                                tick(up_done, up_px, generated, skipped, failures.len());
                                if watcher.cancelled() {
                                    up_cancelled = true;
                                    break;
                                }
                            }
                            let _ = std::fs::remove_dir_all(&scratch);
                        }
                        gpu_upscale::Backend::Lanczos(_) => {
                            // Inside the stage's pool: `resample_plane` spreads a texture's rows over
                            // its threads, so the upscale of one large texture uses the whole `threads`
                            // setting and the result is the serial bytes. One line per texture: the
                            // CPU pass is seconds per texture, so it moves the bar as it goes.
                            pool.install(|| {
                                for ((write_stem, key), px) in sources.iter().zip(&work_px) {
                                    if watcher.cancelled() {
                                        up_cancelled = true;
                                        break;
                                    }
                                    let written = vfs
                                        .read_virtual(key)
                                        .map_err(|e| e.to_string())
                                        .and_then(|b| {
                                            sf_image::decode(&b).map_err(|e| e.to_string())
                                        })
                                        .and_then(|image| lanczos(&image))
                                        .and_then(|(rgba, w, h)| finish(write_stem, rgba, w, h));
                                    match written {
                                        Ok(()) => {
                                            generated += 1;
                                            hd_written_by_cpu += 1;
                                            made.insert(
                                                write_stem.clone(),
                                                UPSCALE_CPU.to_string(),
                                            );
                                        }
                                        Err(reason) => {
                                            note(
                                                &mut failures,
                                                format!("{write_stem} <- {key}: {reason}"),
                                            );
                                        }
                                    }
                                    up_done += 1;
                                    up_px += *px;
                                    tick(up_done, up_px, generated, skipped, failures.len());
                                }
                            });
                        }
                    }
                }
                if up_cancelled {
                    cancelled = true;
                }
                eprintln!(
                    "[assets.convert] hd_upscale {hd_upscale}x (hd_downscale {hd_downscale}): generated {generated} sources \
                     ({gpu_done} by Real-ESRGAN, {skipped} skipped by the upscaler's rules, {} failed)",
                    failures.len()
                );
                for failure in &failures {
                    eprintln!("[assets.convert]   {failure}");
                }
            }
        }
        let mut pngs: Vec<(String, PathBuf)> = png_names(&hd_dir)
            .into_iter()
            .map(|name| {
                let stem = name.trim_end_matches(".png").to_string();
                let path = hd_dir.join(&name);
                (stem, path)
            })
            .filter(|(stem, _)| stem.contains(&filter))
            .collect();
        // A dry run links nothing in: the sources the setup keeps in the cache (`hd_cache`) are the
        // ones a real run seeds into the folder first, so they belong to its plan too - otherwise
        // the dry run promises fewer encodes than the run makes.
        if dry {
            let in_folder: std::collections::HashSet<String> =
                pngs.iter().map(|(stem, _)| stem.clone()).collect();
            if let Some(cache) = &hd_cache_dir {
                for stem in &hd_cached {
                    if stem.contains(&filter) && !in_folder.contains(stem) {
                        pngs.push((stem.clone(), cache.join(format!("{stem}.png"))));
                    }
                }
            }
        }
        pngs.sort();
        pngs.truncate(limit);
        hd_found = pngs.len() + hd_current_without_png;
        let mut hd_manifest = Manifest::load_in(&hd_files);
        // The plan this run makes its sources by is the current one (ASSETS-02-7): a record the
        // run writes states it, so a folder converted here is never judged by the old plan again.
        // A run that writes no output does not reach the save (its record is left alone).
        hd_manifest.source_plan = SOURCE_PLAN;
        // A packed install's current outputs have no PNG: they are not part of `pngs`, so count
        // them here (the stage's line reads "written, current, failed").
        hd_totals.skipped += hd_current_without_png;
        let total = pngs.len();
        let mut done = 0usize;
        // The outputs above that are current: a source is not even read for them.
        let current: std::collections::HashSet<&String> = hd_current_stems.iter().collect();
        // The sources an older run left and this one checked: stamped, so no later run decodes
        // them again.
        for stem in &verified_stems {
            if let Some(e) = hd_manifest.entries.get_mut(&format!("hd:{stem}")) {
                if e.upscale.is_empty() {
                    e.upscale = UPSCALE_VERIFIED.to_string();
                }
            }
        }
        // The outputs the cut-out mask rule left as they are: current under this converter, so no
        // later run reads them again for the rule (the record is saved with the run's writes).
        for key in &mask_current {
            if let Some(e) = hd_manifest.entries.get_mut(key) {
                e.tool = TOOL.to_string();
            }
        }
        for batch in pngs.chunks(BATCH / 4) {
            // A stop asked for during the pass above is obeyed now, before another batch.
            if cancelled {
                break;
            }
            let mut jobs = Vec::new();
            // The shipped source of every job of this batch (`stem -> (install key, hash)`): the
            // recipe the entry records, so a repair can re-make it without the PNG.
            let mut shipped: BTreeMap<String, (String, u64)> = BTreeMap::new();
            for (stem, path) in batch {
                // The output is current (loose or sealed in the pack): the source is a working
                // file, and its presence - restored, stashed, the player's own - never makes a
                // current output stale. Nothing is read and nothing is written for it.
                if !force && current.contains(stem) {
                    hd_totals.skipped += 1;
                    continue;
                }
                match std::fs::read(path) {
                    Ok(bytes) => {
                        let key = format!("hd:{stem}");
                        // `alpha_only`: a tool bump that only touches alpha (texfmt-3) leaves the
                        // opaque outputs as they are and re-stamps their entries.
                        let opaque_output = alpha_only
                            && !force
                            && !sf_assets::curated_textures::is_ground_stem(stem)
                            && hd_files
                                .read(&format!("{stem}.ktx2"))
                                .and_then(|b| Ktx2Image::parse(&b).ok())
                                .is_some_and(|k| k.alpha == AlphaClass::Opaque);
                        if opaque_output {
                            if let Some(e) = hd_manifest.entries.get_mut(&key) {
                                e.tool = TOOL.to_string();
                            }
                            hd_totals.skipped += 1;
                        } else if !force
                            && hd_manifest.is_current_in(&hd_files, &key, fnv1a64(&bytes))
                            && !mask_pending.contains(stem.as_str())
                        {
                            hd_totals.skipped += 1;
                        } else {
                            // The install texture of the stem, in any folder of `texture/` (a
                            // ground level is a `texture/terrain/*.tga`): the reference of the
                            // sheet cap and of the colour restoration (ASSETS-02-CR1).
                            let source_key = install_stems.get(stem.as_str());
                            let reference = install_vfs
                                .as_ref()
                                .zip(source_key)
                                .and_then(|(v, k)| v.read_virtual(k).ok());
                            let tiled = source_key.is_some_and(|k| gpu_upscale::is_tiling_key(k));
                            if let Some(key) = source_key {
                                let hash = reference
                                    .as_deref()
                                    .map_or(0, sf_assets::bc_encode::fnv1a64);
                                shipped.insert(stem.clone(), (key.clone(), hash));
                            }
                            jobs.push((key, stem.clone(), bytes, reference, tiled));
                        }
                    }
                    Err(e) => hd_totals.failed.push(format!("{}: {e}", path.display())),
                }
            }
            if dry {
                hd_totals.would_write += jobs.len();
            } else {
                let wrote = !jobs.is_empty();
                let produced = pool.install(|| {
                    run_batch(
                        jobs,
                        &hd_dir,
                        &mut hd_manifest,
                        &mut hd_totals,
                        Opts {
                            sidecars: false,
                            all: true,
                        },
                        true,
                        false,
                    )
                });
                // An entry this run wrote carries its whole recipe: the upscaler that made its
                // source, the factor and downscale, the shipped texture it came from (path and
                // hash) and the cut-out mask rule. That is what a repair re-makes it from when
                // the PNG is gone (owner 2026-11-27).
                for key in &produced {
                    let Some(e) = hd_manifest.entries.get_mut(key) else {
                        continue;
                    };
                    let stem = key.trim_start_matches("hd:").to_string();
                    if let Some(id) = made.get(stem.as_str()) {
                        e.upscale = id.clone();
                        e.upscale_settings =
                            upscale_settings_gentle(hd_upscale, hd_downscale, hd_detail, hd_blend);
                    } else if kept_stems.contains(&stem) {
                        e.upscale = UPSCALE_KEPT.to_string();
                    } else if e.upscale.is_empty() && verified_stems.contains(&stem) {
                        e.upscale = UPSCALE_VERIFIED.to_string();
                    }
                    if let Some((source, hash)) = shipped.get(&stem) {
                        e.source = source.clone();
                        e.shipped_hash = *hash;
                    }
                    e.mask_rule = sf_assets::curated_textures::MASK_RULE;
                }
                // A run that wrote no output leaves the record alone: a loose record newer than
                // its pack would make the pack stage rebuild the whole pack for nothing.
                if wrote {
                    hd_manifest.save_if_changed(&hd_files)?;
                }
            }
            done += batch.len();
            progress(Stage::TexturesHd, watcher, done, total, &hd_totals, started);
            if watcher.cancelled() {
                cancelled = true;
                break;
            }
        }
        // A converter fix must reach an install whose PNG sources are gone (the owner deleted
        // 6 GB of them after the first upscale): an HD output whose entry is stale and whose
        // source is missing is **repaired from its own BC7 blocks** - decode, re-apply the colour
        // restoration to the install texture, re-encode - instead of re-upscaling. The loss
        // against a conversion from the source is the BC7 round trip's only.
        if !cancelled {
            let stale: Vec<(String, String, bool)> = hd_manifest
                .entries
                .iter()
                .filter(|(key, entry)| {
                    key.starts_with("hd:")
                        && (!sf_assets::curated_textures::entry_tool_is_current(key, &entry.tool)
                            || (entry.tool == sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS
                                && mask_pending.contains(key.trim_start_matches("hd:"))))
                })
                .filter_map(|(key, _)| {
                    let stem = key.strip_prefix("hd:")?;
                    let source = hd_dir.join(format!("{stem}.png"));
                    // The stale output is loose or sealed in the pack (a packed install has no
                    // loose file): its own BC7 blocks are the repair's input either way. A source
                    // the setup keeps in the cache is not missing: a real run seeds it and
                    // re-encodes from it, so the repair is not planned for it (a dry run must not
                    // promise work the real run does another way).
                    let cached = hd_cached.iter().any(|cached| cached == stem);
                    if source.is_file() || cached || !hd_files.present(&format!("{stem}.ktx2")) {
                        return None;
                    }
                    let source_key = install_stems.get(stem)?;
                    let tiled = gpu_upscale::is_tiling_key(source_key);
                    Some((key.clone(), stem.to_string(), tiled))
                })
                .collect();
            if !stale.is_empty() && dry {
                hd_totals.would_write += stale.len();
                eprintln!(
                    "[assets.convert] hd repair (dry): {} stale output(s) would be re-derived from \
                     their BC7 blocks (their PNG sources are absent)",
                    stale.len()
                );
            } else if !stale.is_empty() {
                let repaired = repair_hd_outputs(
                    &stale,
                    &hd_dir,
                    &hd_files,
                    &mut hd_manifest,
                    &mut hd_totals,
                    install_vfs.as_ref(),
                    &install_stems,
                );
                eprintln!(
                    "[assets.convert] hd repair: {repaired} stale output(s) re-derived from their \
                     BC7 blocks (their PNG sources are absent)"
                );
            }
        }
    }
    // Texture packs (item 3): `pack_source` is a folder of PNG/DDS/TGA images from a mod. Each
    // file is matched by stem against the install's names and written as
    // `textures_hd/<stem>.ktx2` with the ASSETS-02 alpha rules; files that match nothing are
    // reported. The install's file is the reference for the sheet alpha cap, so a pack cannot
    // silently turn a cobweb solid.
    let pack_source = params
        .get("pack_source")
        .and_then(Value::as_str)
        .map(str::to_string);
    let pack_origin = params
        .get("pack_origin")
        .and_then(Value::as_str)
        .unwrap_or(crate::hdcombine::ORIGIN_SET);
    let mut pack_written = 0usize;
    let mut pack_would_write = 0usize;
    let mut pack_skipped = 0usize;
    let mut pack_failed = 0usize;
    let mut pack_unmatched: Vec<String> = Vec::new();
    if let Some(pack_dir) = pack_source.as_deref() {
        let vfs = mounted_vfs(params)?;
        let stems = install_texture_stems(&vfs);
        if !dry {
            std::fs::create_dir_all(&hd_dir).map_err(io("create textures_hd folder"))?;
        }
        let mut pack_manifest = Manifest::load_in(&hd_files);
        let mut pack_totals = Totals::default();
        // The shipped source of each pack job (`stem -> (key, hash)`): recorded in the entry.
        let mut pack_shipped: BTreeMap<String, (String, u64)> = BTreeMap::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(pack_dir)
            .map_err(io("read the texture pack folder"))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|x| x.to_str()).is_some_and(|e| {
                    matches!(e.to_ascii_lowercase().as_str(), "png" | "dds" | "tga")
                })
            })
            .collect();
        files.sort();
        let mut jobs: Vec<Job> = Vec::new();
        for path in files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let stem = texture_stem(&name);
            let Some(key) = stems.get(&stem) else {
                pack_unmatched.push(name);
                continue;
            };
            let reference = vfs.read_virtual(key).ok();
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) => {
                    pack_totals.failed.push(format!("{name}: {e}"));
                    continue;
                }
            };
            let pkey = format!("hd:{stem}");
            if !force && pack_manifest.is_current_in(&hd_files, &pkey, fnv1a64(&bytes)) {
                pack_totals.skipped += 1;
            } else {
                if let Some(source) = stems.get(&stem) {
                    pack_shipped.insert(
                        stem.clone(),
                        (source.clone(), reference.as_deref().map_or(0, fnv1a64)),
                    );
                }
                jobs.push((pkey, stem, bytes, reference, false));
            }
        }
        for batch in jobs.chunks(BATCH / 4) {
            if dry {
                pack_totals.would_write += batch.len();
                pack_would_write += batch.len();
                continue;
            }
            let produced = pool.install(|| {
                run_batch(
                    batch.to_vec(),
                    &hd_dir,
                    &mut pack_manifest,
                    &mut pack_totals,
                    Opts {
                        sidecars: false,
                        all: true,
                    },
                    false,
                    true,
                )
            });
            // A pack image is the artist's own picture: no upscaler made it (`upscale` stays
            // empty), but its shipped reference and the mask rule that shaped it are recorded.
            for key in &produced {
                if let Some(e) = pack_manifest.entries.get_mut(key) {
                    let stem = key.trim_start_matches("hd:");
                    if let Some((source, hash)) = pack_shipped.get(stem) {
                        e.source = source.clone();
                        e.shipped_hash = *hash;
                    }
                    e.mask_rule = sf_assets::curated_textures::MASK_RULE;
                    e.origin = pack_origin.to_string();
                }
            }
            pack_manifest.save(&hd_dir)?;
            if watcher.cancelled() {
                cancelled = true;
                break;
            }
        }
        pack_written = pack_totals.written;
        pack_skipped = pack_totals.skipped;
        pack_failed = pack_totals.failed.len();
    }
    let psnr_stats = psnr_summary(&manifest);
    // The generated normal maps (ours, RENDER-01-90): `normal_maps` runs the pass
    // over the HD tier's ground and building colours; `filter` narrows it. The run reports what
    // it wrote and why a texture was skipped (painted lighting, flat, not a ground/building).
    let normal_report = if normal_maps {
        Some(sf_convert::normal::generate_for_folder(
            &gd,
            &filter,
            sf_convert::normal::Settings::default(),
            force,
        )?)
    } else {
        None
    };
    let normal = normal_report.as_ref().map_or(Value::Null, |r| {
        json!({
            "written": r.written.len(),
            "skipped": r.skipped.len(),
            "painted_lighting": r.skipped_count(sf_convert::normal::Skip::PaintedLighting),
            "flat": r.skipped_count(sf_convert::normal::Skip::Flat),
            "not_eligible": r.skipped_count(sf_convert::normal::Skip::NotEligible),
            "unreadable": r.skipped_count(sf_convert::normal::Skip::Unreadable),
            "no_colour": r.skipped_count(sf_convert::normal::Skip::NoColour),
            "textures": r.written.iter().take(20).map(|(s, b, w, h)| json!({
                "stem": s, "bytes": b, "width": w, "height": h,
            })).collect::<Vec<_>>(),
        })
    });
    let cap = |v: &Vec<String>| v.iter().take(20).cloned().collect::<Vec<_>>();
    let mib = |b: u64| b as f64 / 1_048_576.0;
    // The release check (owner 2026-11-27): a CPU backend or a per-texture GPU refusal makes a
    // release run fail **after** the work, so the reason is the run's, not a hidden log line.
    let cpu_outputs = hd_written_by_cpu + if dry { hd_would_generate } else { 0 };
    let strict_failure = strict_upscale_failure(
        strict_upscale,
        hd_backend.starts_with("Lanczos"),
        &hd_refusals,
        cpu_outputs,
    );
    let report = json!({
        "gamedata": gd.root().display().to_string(),
        "seconds": started.elapsed().as_secs_f64(),
        "cancelled": cancelled,
        "threads": threads,
        "tool": TOOL,
        // A dry run wrote nothing: `would_write` is what a real run would make (and
        // `upscale_would_generate` the HD sources it would upscale, hours of work).
        "dry": dry,
        "would_write": install_totals.would_write + hd_totals.would_write + pack_would_write,
        "upscale_would_generate": hd_would_generate,
        // The CPU backend's visible warning, when the explicit flag allowed it: the setup shows
        // it and the report carries it. None on a GPU run.
        "upscale_warning": upscale_warning,
        "strict_upscale": strict_upscale,
        "strict_failed": strict_failure.is_some(),
        "strict_reason": strict_failure,
        "textures": {
            "written": install_totals.written,
            "would_write": install_totals.would_write,
            "skipped": install_totals.skipped,
            "adopted": install_adopted,
            "original_kept": install_totals.kept_original,
            "opaque_bc_blocks": install_totals.opaque_bc_blocks,
            "shape_excluded": install_totals.shape,
            "cube_maps": install_totals.cube_maps,
            "failed": install_totals.failed.len(),
            "failures": cap(&install_totals.failed),
            "source_mib": mib(install_totals.source_bytes),
            "output_mib": mib(install_totals.output_bytes),
            "gpu_mib_before": mib(install_totals.gpu_before),
            "gpu_mib_after": mib(install_totals.gpu_after),
        },
        "install_textures": {
            "flat_stems": flat_stems,
            "subdir": subdir_textures,
            "subdir_total": subdir_textures.values().sum::<usize>(),
            "total": flat_stems + subdir_textures.values().sum::<usize>(),
        },
        "grounds": ground_report,
        "texture_pack": {
            "source": pack_source,
            "written": pack_written,
            "skipped": pack_skipped,
            "failed": pack_failed,
            "unmatched": cap(&pack_unmatched),
            "unmatched_count": pack_unmatched.len(),
        },
        "textures_hd": {
            "found": hd_found,
            "upscale_backend": hd_backend,
            "upscale_would_generate": hd_would_generate,
            "upscale_old_model": hd_old_model,
            "sources_changed": hd_changed_source,
            "adopted": hd_adopted,
            "written": hd_totals.written,
            "would_write": hd_totals.would_write,
            "skipped": hd_totals.skipped,
            "failed": hd_totals.failed.len(),
            "failures": cap(&hd_totals.failed),
            // The GPU's per-texture refusals: they kept the CPU resize and are retried when the
            // tool changes. A warning list, and `--strict-upscale` turns it into a failure.
            "refused": hd_refused,
            "refusals": hd_refusals.iter().take(20).cloned().collect::<Vec<_>>(),
            "output_mib": mib(hd_totals.output_bytes),
        },
        "manifest_entries": manifest.entries.len(),
        "psnr": psnr_stats,
        "normal_maps": normal,
    });
    if let Some(why) = report
        .get("strict_reason")
        .and_then(Value::as_str)
        .filter(|_| strict_upscale)
    {
        eprintln!("[assets.convert] {why}");
        return Err(Error::new(ErrorKind::Schema).context(why.to_string()));
    }
    Ok(report)
}

/// Quality over the manifest: the worst textures and the mean.
fn psnr_summary(manifest: &Manifest) -> Value {
    let mut scored: Vec<(&String, f32)> = manifest
        .entries
        .iter()
        .filter(|(_, e)| !e.output.is_empty())
        .map(|(k, e)| (k, e.psnr))
        .collect();
    scored.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mean = scored.iter().map(|s| f64::from(s.1)).sum::<f64>() / scored.len().max(1) as f64;
    let classes = |c: Class| {
        manifest
            .entries
            .values()
            .filter(|e| e.class == c && !e.output.is_empty())
            .count()
    };
    json!({
        "mean_db": mean,
        "worst": scored.iter().take(8).map(|(k, p)| json!({"texture": k, "db": p})).collect::<Vec<_>>(),
        "colour": classes(Class::Colour),
        "grey_sidecars": classes(Class::Grey),
        "normal_sidecars": classes(Class::Normal),
    })
}

/// How a converted level's alpha differs from the prepared source: the engine's alpha test draws
/// a texel at alpha > 0 (RENDER-01-03), so a source-0 texel that decodes above 0 is a **stray**
/// pixel and a source-drawn texel that decodes to 0 is **lost**.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AlphaLoss {
    pub stray: u64,
    pub lost: u64,
    pub drawn: u64,
}

/// Compare two RGBA8 levels of the same size by alpha.
pub fn alpha_loss(source: &[u8], decoded: &[u8]) -> AlphaLoss {
    let mut out = AlphaLoss::default();
    for (s, d) in source
        .as_chunks::<4>()
        .0
        .iter()
        .zip(decoded.as_chunks::<4>().0)
    {
        let floor = sf_image::ktx2::BC7_ALPHA_FLOOR;
        if s[3] > floor {
            out.drawn += 1;
        }
        if s[3] == 0 && d[3] > floor {
            out.stray += 1;
        }
        if s[3] > floor && d[3] <= floor {
            out.lost += 1;
        }
    }
    out
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
mod tests {
    use super::*;

    /// A UI panel as the shipped atlases have it: a hole, a see-through black shadow, a half
    /// see-through fill and a solid frame. The world rules read it as a black sheet and cut it to
    /// one bit (ASSETS-02-2); the same picture under a world stem still is.
    #[test]
    fn a_ui_sheet_keeps_its_see_through_alpha_and_a_world_sheet_takes_the_mask() {
        let (w, h) = (64u32, 64u32);
        let band = |y: u32| match y / 16 {
            0 => [0, 0, 0, 0],
            1 => [0, 0, 0, 32],
            2 => [90, 90, 90, 136],
            _ => [200, 180, 90, 255],
        };
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| band(i / w)).collect();
        let alphas = |stem: &str| -> Vec<u8> {
            let converted = convert_hd_rgba(stem, rgba.clone(), w, h, 1, 1, None).unwrap();
            let bytes = &converted.files[0].1;
            let image = Ktx2Image::parse(bytes)
                .unwrap()
                .into_block_image()
                .decode_mip0()
                .unwrap();
            [8, 24, 40, 56]
                .map(|y| image.pixels[(y * w as usize + 32) * 4 + 3])
                .to_vec()
        };
        let near =
            |got: &[u8], want: [u8; 4]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3);
        let ui = alphas("ui_cnt0");
        assert!(near(&ui, [0, 32, 136, 255]), "{ui:?}");
        let world = alphas("nature_tree_branch");
        assert!(near(&world, [0, 0, 255, 255]), "{world:?}");
    }

    /// The repair path on the real ground19 material (`target/ground19`): gdA is the texfmt-6
    /// output of a ground level, gdB the texfmt-7 output from the *same* PNG source. Repairing
    /// gdA from its own BC7 blocks must land near gdB; the gap is the BC7 round trip's (the PNG
    /// source is not needed). Skipped when the lane's measuring folder is not on this machine.
    #[test]
    fn a_ground_level_is_repaired_from_its_bc7_blocks_with_a_measured_loss() {
        let root = std::env::var_os("OPENFORCE_GROUND19")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ground19")
            });
        let (before_dir, after_dir) = (
            root.join("gdA").join("textures_hd"),
            root.join("gdB").join("textures_hd"),
        );
        if !before_dir.is_dir() || !after_dir.is_dir() {
            eprintln!("SKIP: no target/ground19 material");
            return;
        }
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from);
        let vfs = install.as_ref().and_then(|root| {
            let params = json!({ "install": root.display().to_string() });
            mounted_vfs(&params).ok()
        });
        let stems = [
            "landscape_island_001_based_l8",
            "landscape_island_002_grassd_l8",
            "landscape_island_003_grassd_l8",
        ];
        let mut losses = Vec::new();
        for stem in stems {
            let (Ok(before), Ok(after)) = (
                std::fs::read(before_dir.join(format!("{stem}.ktx2"))),
                std::fs::read(after_dir.join(format!("{stem}.ktx2"))),
            ) else {
                continue;
            };
            let reference = vfs
                .as_ref()
                .and_then(|v| v.read_virtual(&format!("texture/terrain/{stem}.tga")).ok());
            let dir = std::env::temp_dir().join(format!("of-repair-{}-{stem}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{stem}.ktx2")), &before).unwrap();
            let converted = repair_hd_output(stem, &before, reference.as_deref(), true).unwrap();
            let repaired = converted
                .files
                .iter()
                .find(|(name, _)| name == &format!("{stem}.ktx2"))
                .map(|(_, bytes)| bytes.clone())
                .expect("the repair writes its ktx2");
            let pixels = |bytes: &[u8]| -> Vec<u8> {
                Ktx2Image::parse(bytes)
                    .unwrap()
                    .into_block_image()
                    .decode_mip0()
                    .unwrap()
                    .pixels
            };
            let (before_px, after_px, repaired_px) =
                (pixels(&before), pixels(&after), pixels(&repaired));
            let from_source_to_repaired = psnr(&after_px, &repaired_px);
            let stale_to_after = psnr(&after_px, &before_px);
            eprintln!(
                "{stem}: repaired vs from-source {from_source_to_repaired:.2} dB (stale vs \
                 from-source {stale_to_after:.2} dB)"
            );
            assert!(
                from_source_to_repaired > 30.0,
                "{stem}: repair {from_source_to_repaired:.1} dB"
            );
            // The repair moves the picture towards the fixed one: the bands are gone, and only
            // the BC7 round trip separates it from a conversion from the PNG.
            assert!(
                from_source_to_repaired > stale_to_after,
                "{stem}: repair {from_source_to_repaired:.1} dB is not better than the stale \
                 output's {stale_to_after:.1} dB"
            );
            losses.push(from_source_to_repaired);
            let _ = std::fs::remove_dir_all(&dir);
        }
        assert!(!losses.is_empty(), "no ground level material was repaired");
    }

    /// FNV-1a over every file the curated pipeline writes for a fixed pair of synthetic
    /// textures: a cut-out (BC7 with the alpha repair) and a normal map (BC7 plus its BC5
    /// sidecar). The value was taken from the pipeline before its encoders moved into
    /// `sf-assets` (M-E3 import); moving them must not change one byte of the output.
    #[test]
    fn the_curated_output_is_byte_identical_to_the_pre_move_pipeline() {
        let (w, h) = (64u32, 48u32);
        let (mut leaf, mut normal) = (Vec::new(), Vec::new());
        for y in 0..h {
            for x in 0..w {
                let a = match (x * 7 + y * 3) % 5 {
                    0 => 0u8,
                    1 => 1,
                    2 => 128,
                    3 => 254,
                    _ => 255,
                };
                leaf.extend_from_slice(&[
                    ((x * 4) ^ y) as u8,
                    (y * 4) as u8,
                    ((x * y) % 251) as u8,
                    a,
                ]);
                normal.extend_from_slice(&[
                    (113 + (x * 5) % 31) as u8,
                    (113 + (y * 3) % 31) as u8,
                    (230 + (x + y) % 20) as u8,
                    255,
                ]);
            }
        }
        let mut bytes = Vec::new();
        for (key, rgba, sidecars) in [("leaf_test", &leaf, false), ("wall_normal", &normal, true)] {
            let c = convert_pixels(key, key, rgba, w, h, 0, 0, 0, sidecars).unwrap();
            for (_, file) in c.files {
                bytes.extend_from_slice(&file);
            }
        }
        const GOLDEN: u64 = 0x082d_2b0d_0161_d0a7;
        assert_eq!(fnv1a64(&bytes), GOLDEN);
    }

    /// The BC7 alpha repair, through the decoder: a block whose texel 0 is source alpha 0 but
    /// decodes drawn is re-encoded as mode 5, after which the texel decodes to exactly 0 and the
    /// drawn texels stay drawn (ASSETS-02 r45, RENDER-01-03).
    #[test]
    fn the_alpha_repair_keeps_zero_alpha_zero_and_drawn_texels_drawn() {
        let mut texels = [[0u8; 4]; 16];
        for (i, t) in texels.iter_mut().enumerate() {
            let a = match i % 4 {
                0 => 0,
                1 => 2,
                2 => 130,
                _ => 255,
            };
            *t = [(i * 15) as u8, 200 - (i * 9) as u8, 40, a];
        }
        let block = sf_assets::bc_encode::mode5_block(&texels);
        let img = Ktx2Image {
            format: Ktx2Format::Bc7Srgb,
            width: 4,
            height: 4,
            levels: vec![block.to_vec()],
            alpha: AlphaClass::CutOut,
            verdicts: None,
        };
        let d = img.into_block_image().decode_mip0().unwrap();
        for (i, t) in texels.iter().enumerate() {
            let a = d.pixels[i * 4 + 3];
            if t[3] == 0 {
                assert_eq!(a, 0, "texel {i}");
            }
            if t[3] > sf_image::ktx2::BC7_ALPHA_FLOOR {
                assert!(a > sf_image::ktx2::BC7_ALPHA_FLOOR, "texel {i} lost: {a}");
            }
        }
        assert_eq!(
            sf_assets::bc_encode::BC7_ALPHA_FLOOR,
            sf_image::ktx2::BC7_ALPHA_FLOOR
        );
    }
    /// The channel-separated upscale keeps an opaque image's colour exact and gives a
    /// transparent texel's neighbourhood the straight (not premultiplied) mean — Pillow's
    /// RGBA resize zeroes the RGB under transparent texels, which the ground's dark strip
    /// residue made visible (round 47 round 2).
    #[test]
    fn the_upscale_keeps_colour_under_transparent_texels() {
        // 1x2: stone (alpha 0) beside grass (alpha 255).
        let rgba = vec![100, 110, 90, 0, 40, 180, 60, 255];
        let (up, w, h) = upscale_rgba_channel_separated(&rgba, 1, 2, 4).expect("1x2 upscales");
        assert_eq!((w, h), (4, 8));
        // The stone texel's own neighbourhood keeps stone RGB (alpha ramps toward it).
        let stone = &up[(2 * 4) * 4..(2 * 4) * 4 + 3];
        assert!(
            stone[0] > 60 && stone[1] > 60,
            "no black residue: {stone:?}"
        );
        let opaque = &up[(7 * 4) * 4..(7 * 4) * 4 + 3];
        // regress17: "exact" held only because the kernel was squeezed to a nearest copy. A real
        // Lanczos upscale rings at a hard stone/grass edge (here 17 levels at one texel), so the
        // grass texel next to the edge stays grass within that overshoot, not bit-exact.
        for (got, want) in opaque.iter().zip([40i32, 180, 60]) {
            assert!(
                (i32::from(*got) - want).abs() <= 20,
                "opaque texel stays grass: {opaque:?}"
            );
        }
    }

    /// regress17 guard: the 2x upscale interpolates. A smooth ramp stays a smooth ramp (every
    /// interior output texel within 3 levels of the line through the source), and the two output
    /// texels of one source texel differ. The kernel scaled by the factor made them equal -
    /// a nearest-neighbour copy, the blocky HD textures of the 0.1.5 install.
    #[test]
    fn the_2x_upscale_interpolates_and_is_not_a_nearest_copy() {
        let (w, h) = (16usize, 4usize);
        let mut rgba = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                let v = (x * 12) as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let (up, nw, nh) =
            upscale_rgba_channel_separated(&rgba, w as u32, h as u32, 2).expect("upscales");
        assert_eq!((nw as usize, nh as usize), (2 * w, 2 * h));
        let row = |o: usize| up[(nw as usize + o) * 4]; // second row
        for o in 6..(2 * w - 6) {
            // The output texel's centre in source space is o/2 - 0.25 (texel centres at i).
            let ideal = (o as f32 / 2.0 - 0.25) * 12.0;
            let got = f32::from(row(o));
            assert!(
                (got - ideal).abs() <= 3.0,
                "o {o}: {got} vs the ramp {ideal}"
            );
            if o % 2 == 0 {
                assert_ne!(row(o), row(o + 1), "o {o}: a nearest copy repeats a texel");
            }
        }
    }

    /// regress17/upscale17: an HD entry made by the old kernel, or by the CPU filter while    /// Real-ESRGAN can run, is stale and made again with no flag; one Real-ESRGAN made, kept or
    /// verified is not. An entry from before the upscaler was recorded is judged by its pixels,
    /// and only then.
    #[test]
    fn an_hd_source_of_the_old_kernel_is_stale_and_a_real_esrgan_one_is_not() {
        let looked = std::cell::Cell::new(false);
        let look = || {
            looked.set(true);
            true
        };
        const TOOL: &str = "realesrgan-0.2.5.0-0123456789abcdef";
        // With Real-ESRGAN available the CPU filter's source is made again by it.
        assert!(
            upscale_is_stale(UPSCALE_CPU, Some(TOOL), look),
            "the CPU fallback"
        );
        assert!(
            !upscale_is_stale(UPSCALE_GPU, Some(TOOL), look),
            "Real-ESRGAN"
        );
        // The model's own id is current; the blend's id is too (owner 2026-12-06).
        assert!(!upscale_is_stale(UPSCALE_GPU_BLEND, Some(TOOL), look));
        // A source the old x4plus/anime models made is rebuilt **once**, when the model can run;
        // without it the old source stays (there is nothing to rebuild it with).
        assert!(
            upscale_is_stale("realesrgan", Some(TOOL), look),
            "the old model's source"
        );
        assert!(!upscale_is_stale("realesrgan", None, look));
        // Without it, the fixed CPU kernel is current and only the old blocky one is not.
        assert!(!upscale_is_stale(UPSCALE_CPU, None, look));
        assert!(upscale_is_stale("lanczos-1", None, look), "the old kernel");
        assert!(upscale_is_stale("lanczos-1", Some(TOOL), look));
        assert!(!upscale_is_stale(UPSCALE_GPU, None, look), "Real-ESRGAN");
        assert!(!upscale_is_stale("verified", Some(TOOL), look));
        assert!(
            !upscale_is_stale("kept", Some(TOOL), look),
            "the rules skip it"
        );
        assert!(!looked.get(), "the pixels are not looked at");
        // A refused source stays refused while the tool is the same one; a new tool retries it.
        let refused = format!("{}-{TOOL}", gpu_upscale::REFUSED);
        assert!(!upscale_is_stale(&refused, Some(TOOL), look));
        assert!(upscale_is_stale(
            &refused,
            Some("realesrgan-0.2.6.0-ffeeddccbbaa9988"),
            look
        ));
        // Without a GPU there is nothing to retry it with: the Lanczos result stays current.
        assert!(!upscale_is_stale(&refused, None, look));
        assert!(upscale_is_stale(
            format!("{}-", gpu_upscale::REFUSED).as_str(),
            Some(TOOL),
            look
        ));
        // Written before the upscaler was recorded: the pixels decide.
        assert!(upscale_is_stale("", Some(TOOL), || true), "a nearest copy");
        assert!(
            !upscale_is_stale("", Some(TOOL), || false),
            "a real upscale"
        );
    }

    /// The pixel test on both kernels' outputs: the nearest copy a 0.1.5 install holds is
    /// found, the fixed Lanczos upscale of the same picture is not.
    /// The weight table and the row-wise y pass write the bytes of the plain per-texel sum.
    #[test]
    fn the_tabled_resample_is_the_per_texel_sum_bit_for_bit() {
        let (w, h) = (23usize, 17usize);
        let plane: Vec<f32> = (0..w * h).map(|i| ((i * 97 + 13) % 256) as f32).collect();
        for (nw, nh) in [(92usize, 68usize), (11, 8), (23, 17)] {
            let one = |at: &dyn Fn(usize) -> f32, len: usize, n: usize, o: usize| -> f32 {
                let scale = n as f32 / len as f32;
                let filter = scale.min(1.0);
                let support = (3.0 / filter).ceil().max(1.0) as i64;
                let centre = (o as f32 + 0.5) / scale - 0.5;
                let first = (centre.ceil() as i64 - support).max(0);
                let last = (centre.floor() as i64 + support).min(len as i64 - 1);
                let (mut sum, mut weights) = (0.0f32, 0.0f32);
                for i in first..=last {
                    let weight = lanczos3((i as f32 - centre) * filter);
                    sum += at(i as usize) * weight;
                    weights += weight;
                }
                if weights.abs() > 1.0e-6 {
                    sum / weights
                } else {
                    0.0
                }
            };
            let tmp = resample_plane(&plane, w, h, w, nw, nw, true);
            for y in 0..h {
                for x in 0..nw {
                    let want = one(&|i| plane[y * w + i], w, nw, x);
                    assert_eq!(tmp[y * nw + x].to_bits(), want.to_bits());
                }
            }
            let out = resample_plane(&tmp, nw, nw, h, nh, nw, false);
            for y in 0..nh {
                for x in 0..nw {
                    let want = one(&|i| tmp[i * nw + x], h, nh, y);
                    assert_eq!(out[y * nw + x].to_bits(), want.to_bits());
                }
            }
        }
    }

    #[test]
    fn a_nearest_copy_is_told_from_a_lanczos_upscale() {
        let (w, h) = (24usize, 24usize);
        let mut src = Vec::new();
        for y in 0..h {
            for x in 0..w {
                // Detail at every scale: a hash of the texel.
                let v = ((x * 73 + y * 151 + x * y * 7) % 251) as u8;
                src.extend_from_slice(&[v, v.wrapping_mul(3), 255 - v, 255]);
            }
        }
        let mut nearest = Vec::new();
        for y in 0..2 * h {
            for x in 0..2 * w {
                let o = ((y / 2) * w + x / 2) * 4;
                nearest.extend_from_slice(&src[o..o + 4]);
            }
        }
        assert!(is_nearest_copy(&nearest, 2 * w as u32, 2 * h as u32));
        let (lanczos, nw, nh) =
            upscale_rgba_channel_separated(&src, w as u32, h as u32, 2).expect("upscales");
        assert!(!is_nearest_copy(&lanczos, nw, nh), "a real 2x upscale");
        // A flat picture has no detail to judge: never stale on that alone.
        assert!(!is_nearest_copy(&vec![9u8; 32 * 32 * 4], 32, 32));
    }

    #[test]
    fn the_downscale_halves_with_the_same_channel_separated_kernel() {
        // 2x2: stone (alpha 0) in the top-left, grass (alpha 255) elsewhere.
        let rgba = vec![
            100, 110, 90, 0, 40, 180, 60, 255, 40, 180, 60, 255, 40, 180, 60, 255,
        ];
        let (up, w, h) = upscale_rgba_channel_separated(&rgba, 2, 2, 4).expect("2x2 upscales");
        assert_eq!((w, h), (8, 8));
        let (half, w, h) = downscale_half_rgba_channel_separated(&up, w, h).expect("8x8 halves");
        assert_eq!((w, h), (4, 4));
        // The transparent texel's own neighbourhood keeps its stone RGB (no premultiplied black
        // residue); the far grass texel stays grass (Lanczos rings a hard edge by at most one).
        let stone = &half[0..3];
        assert!(
            stone[0] > 60 && stone[1] > 60,
            "no black residue: {stone:?}"
        );
        let grass = &half[15 * 4..15 * 4 + 3];
        assert!(
            (i32::from(grass[0]) - 40).abs() <= 2 && (i32::from(grass[1]) - 180).abs() <= 2,
            "far grass holds its colour: {grass:?}"
        );
    }

    /// The HD source plan leaves no gaps (round 48): a ground's base map **and** its `...D` strip
    /// map both take a source, a ground collapses to its largest level (the stem the loader asks
    /// for), a plain texture keeps its own name, non-textures are ignored, and `force` regenerates
    /// what the folder already has.
    #[test]
    fn the_hd_source_plan_leaves_no_gaps() {
        let keys = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let plan = |v: &[&str], filter: &str, skip: &[&str], force: bool| {
            let skip: std::collections::HashSet<String> =
                skip.iter().map(|s| s.to_string()).collect();
            hd_source_plan(keys(v), filter, &skip, force)
        };
        let all = [
            "texture/terrain/landscape_island_002_grass_l1.tga",
            "texture/terrain/landscape_island_002_grass_l8.tga",
            // A ground's `...D` strip map is its own base, not a level of the base map.
            "texture/terrain/landscape_island_002_grassd_l8.tga",
            "texture/terrain/landscape_island_002_grassd_l1.tga",
            // A flat texture (foliage) is its own stem.
            "texture/nature_grass_grassbunch_id1.dds",
            // A texture with a `_l<N>` name that is not a ground keeps its own stem.
            "texture/font_arial_narrow_l8.tga",
            // A file no texture reader takes.
            "texture/some_notes.txt",
        ];
        assert_eq!(
            plan(&all, "", &[], false),
            vec![
                (
                    "font_arial_narrow_l8".to_string(),
                    "texture/font_arial_narrow_l8.tga".to_string()
                ),
                (
                    "landscape_island_002_grass_l8".to_string(),
                    "texture/terrain/landscape_island_002_grass_l8.tga".to_string()
                ),
                (
                    "landscape_island_002_grassd_l8".to_string(),
                    "texture/terrain/landscape_island_002_grassd_l8.tga".to_string()
                ),
                (
                    "nature_grass_grassbunch_id1".to_string(),
                    "texture/nature_grass_grassbunch_id1.dds".to_string()
                ),
            ]
        );
        // `filter` selects by stem ("grass" catches the ground, its `...D` map and the foliage);
        // a source the folder already has is skipped unless forced.
        assert_eq!(plan(&all, "grass", &[], false).len(), 3);
        assert_eq!(
            plan(&all, "", &["landscape_island_002_grass_l8"], false).len(),
            3
        );
        assert_eq!(
            plan(&all, "", &["landscape_island_002_grass_l8"], true).len(),
            4
        );
    }

    /// A ground's HD source is its **own `.dds`** - the file the near ground is drawn from
    /// (MAP-01-22) - never a level: a level is the far chart's thumbnail and its 4x upscale is
    /// already a quarter of the `.dds`' detail (lane hdground29 measured 11.3 against 45.2 mean
    /// neighbour difference). The level is the source only for a ground the install ships without
    /// a `.dds`, and then the largest level.
    #[test]
    fn a_ground_is_upscaled_from_its_own_dds_and_never_from_a_chart_level() {
        let keys = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let plan = |v: &[&str]| {
            let empty = std::collections::HashSet::new();
            hd_source_plan(keys(v), "", &empty, false)
        };
        // The shipped ground: `texture/landscape_island_002_grass.dds` plus the chart's levels.
        // The `.dds` wins whatever order the keys come in and whatever level numbers exist.
        let shipped = [
            "texture/landscape_island_002_grass.dds",
            "texture/terrain/landscape_island_002_grass_l1.tga",
            "texture/terrain/landscape_island_002_grass_l8.tga",
            "texture/landscape_island_002_grassd.dds",
            "texture/terrain/landscape_island_002_grassd_l8.tga",
        ];
        assert_eq!(
            plan(&shipped),
            vec![
                (
                    "landscape_island_002_grass".to_string(),
                    "texture/landscape_island_002_grass.dds".to_string()
                ),
                (
                    "landscape_island_002_grassd".to_string(),
                    "texture/landscape_island_002_grassd.dds".to_string()
                ),
            ]
        );
        // A ground the install ships as levels only: the largest level stands in.
        let levels_only = [
            "texture/terrain/landscape_island_075_stonemud_l3.tga",
            "texture/terrain/landscape_island_075_stonemud_l8.tga",
            "texture/terrain/landscape_island_075_stonemudd_l8.tga",
        ];
        assert_eq!(
            plan(&levels_only),
            vec![
                (
                    "landscape_island_075_stonemud_l8".to_string(),
                    "texture/terrain/landscape_island_075_stonemud_l8.tga".to_string()
                ),
                (
                    "landscape_island_075_stonemudd_l8".to_string(),
                    "texture/terrain/landscape_island_075_stonemudd_l8.tga".to_string()
                ),
            ]
        );
    }

    /// Probe (--ignored): `PROBE_STEM` names an HD texture of `OF_GAMEDATA/textures_hd`; prints how
    /// the colour of its drawn texels (alpha > 4) differs between the PNG and the decoded KTX2, and
    /// the blue-dominant texels of each (the r45 rim hunt).
    #[test]
    #[ignore = "reads the owner's folder"]
    fn probe_hd_rim() {
        let (Ok(gd), Ok(stem)) = (std::env::var("OF_GAMEDATA"), std::env::var("PROBE_STEM")) else {
            return;
        };
        let dir = Path::new(&gd).join("textures_hd");
        let k =
            Ktx2Image::parse(&std::fs::read(dir.join(format!("{stem}.ktx2"))).unwrap()).unwrap();
        let dec = k.into_block_image().decode_mip0().unwrap();
        let bytes = std::fs::read(dir.join(format!("{stem}.png"))).unwrap();
        let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
        d.set_transformations(png::Transformations::EXPAND);
        let mut r = d.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        let src = &buf[..info.buffer_size()];
        let blue = |p: &[u8]| p[2] as i32 > p[1] as i32 + 15 && p[2] as i32 > p[0] as i32 + 15;
        let whole = Ktx2Image::parse(&std::fs::read(dir.join(format!("{stem}.ktx2"))).unwrap())
            .unwrap()
            .into_block_image();
        for n in 0..whole.levels.len().min(8) {
            let mut b = whole.clone();
            b.levels.drain(..n);
            b.width = (b.width >> n).max(1);
            b.height = (b.height >> n).max(1);
            let Ok(d) = b.decode_mip0() else { continue };
            let px = d.pixels.as_chunks::<4>().0;
            if let Ok(out) = std::env::var("PROBE_DUMP") {
                std::fs::write(
                    format!("{out}.mip{n}.{}x{}.rgba", d.width, d.height),
                    &d.pixels,
                )
                .unwrap();
            }
            let drawn = px.iter().filter(|p| p[3] > 4).count();
            let blue_n = px.iter().filter(|p| p[3] > 4 && blue(&p[..])).count();
            let blue_all = px.iter().filter(|p| blue(&p[..])).count();
            eprintln!(
                "  mip {n}: {}x{} drawn {drawn} blue-drawn {blue_n} blue-any {blue_all}",
                d.width, d.height
            );
        }
        let blue = |p: &[u8]| p[2] as i32 > p[1] as i32 + 15 && p[2] as i32 > p[0] as i32 + 15;
        let (mut sb, mut db, mut dbz, mut n) = (0u64, 0u64, 0u64, 0u64);
        for (s, d) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dec.pixels.as_chunks::<4>().0)
        {
            if s[3] > 4 {
                n += 1;
                sb += u64::from(blue(s));
            }
            if d[3] > 4 {
                db += u64::from(blue(d));
            }
            if d[3] <= 4 && blue(d) {
                dbz += 1;
            }
        }
        eprintln!("{stem}: drawn(src) {n}, blue drawn src {sb}, blue drawn decoded {db}, blue in decoded holes {dbz}");
    }

    /// Corpus check (slow, --ignored): the stray/lost alpha over every shipped texture with
    /// alpha, tested against the BC7 alpha floor. Fails when any texture draws a stray pixel.
    #[test]
    #[ignore = "reads the corpus; ~20 min"]
    fn corpus_alpha_audit() {
        let Ok(root) = std::env::var("SPELLFORCE_CORPUS") else {
            return;
        };
        let dir = std::path::Path::new(&root).join("texture");
        let mut rows = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("dds") {
                continue;
            }
            if let Ok(f) = std::env::var("ALPHA_AUDIT_FILTER") {
                if !p.to_string_lossy().contains(&f) {
                    continue;
                }
            }
            let bytes = std::fs::read(&p).unwrap();
            let Ok(img) = sf_image::decode(&bytes) else {
                continue;
            };
            if img.faces > 1 || AlphaClass::of_rgba(&img.pixels) == AlphaClass::Opaque {
                continue;
            }
            let (w, h) = (img.width, img.height);
            if w < 4 || h < 4 || w % 4 != 0 || h % 4 != 0 {
                continue;
            }
            let levels = chain("", false, &img.pixels, w, h);
            let (lw, lh, px) = &levels[0];
            let enc = encode_bc7(px, *lw, *lh, true);
            let k = Ktx2Image {
                format: Ktx2Format::Bc7Srgb,
                width: w,
                height: h,
                levels: vec![enc],
                alpha: AlphaClass::CutOut,
                verdicts: None,
            };
            let dec = k.into_block_image().decode_mip0().unwrap();
            let l = alpha_loss(px, &dec.pixels);
            if l.stray + l.lost > 0 {
                rows.push((
                    l.stray + l.lost,
                    p.file_name().unwrap().to_string_lossy().to_string(),
                    l,
                ));
            }
        }
        rows.sort_by_key(|a| std::cmp::Reverse(a.0));
        for r in rows.iter().take(25) {
            eprintln!("{} {:?}", r.1, r.2);
        }
        eprintln!("{} textures with alpha drift", rows.len());
        assert!(rows.iter().all(|r| r.2.stray == 0), "stray pixels remain");
    }

    fn gradient(w: u32, h: u32, alpha: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 90, alpha(x, y)]);
            }
        }
        v
    }

    #[test]
    fn a_converted_texture_decodes_close_to_its_source_with_its_chain() {
        let rgba = gradient(64, 32, |_, _| 255);
        let c = convert_pixels("k", "grass", &rgba, 64, 32, 7, 100, 0, true).unwrap();
        assert_eq!(c.entry.output, "grass.ktx2");
        assert!(c.entry.psnr > 38.0, "psnr {}", c.entry.psnr);
        let image = Ktx2Image::parse(&c.files[0].1).unwrap();
        assert_eq!((image.width, image.height), (64, 32));
        assert_eq!(image.levels.len(), 4, "64x32 down to 8x4");
        assert_eq!(image.alpha, AlphaClass::Opaque);
        assert!(c.entry.gpu_bytes < 64 * 32 * 4 * 4 / 3 / 3);
    }

    #[test]
    fn a_cut_out_keeps_its_holes_and_its_class() {
        let rgba = gradient(32, 32, |x, _| if x % 8 < 3 { 0 } else { 255 });
        let c = convert_pixels("k", "leaf", &rgba, 32, 32, 7, 100, 0, true).unwrap();
        let image = Ktx2Image::parse(&c.files[0].1).unwrap();
        assert_eq!(image.alpha, AlphaClass::CutOut);
        let decoded = image.into_block_image().decode_mip0().unwrap();
        // The holes stay holes: the alpha test still discards them.
        // Row 0 (texel 1 and texel 5): byte offsets of RGBA texels 1 and 5 in a 32-wide image.
        let hole = 4;
        let solid = 20;
        assert!(
            decoded.pixels[hole + 3] < 16,
            "{}",
            decoded.pixels[hole + 3]
        );
        assert!(decoded.pixels[solid + 3] > 240);
    }

    /// The rule behind `BC7_ALPHA_FLOOR`: a BC7 block that mixes colours may decode a source-0
    /// alpha as 1..=4, never more, and never loses a drawn texel. The shader tests curated BC7
    /// against the floor, so no stray pixel is drawn.
    #[test]
    fn bc7_alpha_noise_stays_under_the_floor() {
        // Branch-like card: noisy colour, a binary mask in diagonal stripes plus a soft edge.
        let (w, h) = (64u32, 64u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let a = match (x + y) % 16 {
                    0..=5 => 0,
                    6 => 90,
                    _ => 255,
                };
                rgba.extend_from_slice(&[(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8, a]);
            }
        }
        let c = convert_pixels("k", "branch", &rgba, w, h, 7, 100, 0, false).unwrap();
        let image = Ktx2Image::parse(&c.files[0].1).unwrap();
        let decoded = image.into_block_image().decode_mip0().unwrap();
        let prepared = &chain("", false, &rgba, w, h)[0].2;
        let loss = alpha_loss(prepared, &decoded.pixels);
        assert_eq!(loss.stray, 0, "{loss:?}");
        assert_eq!(loss.lost, 0, "{loss:?}");
        assert!(loss.drawn > 0);
    }

    #[test]
    fn alpha_loss_reads_the_floor() {
        let src = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 0, 0, 0, 200];
        let dec = [0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 3, 0, 0, 0, 255];
        let l = alpha_loss(&src, &dec);
        assert_eq!((l.stray, l.lost, l.drawn), (1, 1, 2));
    }

    #[test]
    fn grey_and_normal_textures_get_a_sidecar() {
        let grey: Vec<u8> = (0..16 * 16u32)
            .flat_map(|i| [i as u8, i as u8, i as u8, 255])
            .collect();
        let c = convert_pixels("k", "mask", &grey, 16, 16, 1, 1, 0, true).unwrap();
        assert_eq!(c.entry.class, Class::Grey);
        assert_eq!(c.entry.sidecar, "mask.r.ktx2");
        let side = Ktx2Image::parse(&c.files[1].1).unwrap();
        assert_eq!(side.format, Ktx2Format::Bc4);
        let decoded = side.into_block_image().decode_mip0().unwrap();
        let err: i32 = (0..256)
            .map(|i| (i32::from(decoded.pixels[i * 4]) - (i as i32 & 255)).abs())
            .max()
            .unwrap();
        assert!(err <= 8, "bc4 max error {err}");

        let normal: Vec<u8> = (0..16 * 16u32)
            .flat_map(|i| [100 + (i % 50) as u8, 130 + (i % 20) as u8, 230, 255])
            .collect();
        let n = convert_pixels("k", "rock_normal", &normal, 16, 16, 1, 1, 0, true).unwrap();
        assert_eq!(n.entry.class, Class::Normal);
        let side = Ktx2Image::parse(&n.files[1].1).unwrap();
        assert_eq!(side.format, Ktx2Format::Bc5);
        let d = side.into_block_image().decode_mip0().unwrap();
        for i in 0..256usize {
            assert!((i32::from(d.pixels[i * 4]) - i32::from(normal[i * 4])).abs() <= 6);
            assert!((i32::from(d.pixels[i * 4 + 1]) - i32::from(normal[i * 4 + 1])).abs() <= 6);
        }
        // A colour texture and a name without the normal words stay plain.
        assert_eq!(classify("rock", &normal), Class::Colour);
        assert_eq!(
            classify("rock_normal", &gradient(8, 8, |_, _| 255)),
            Class::Colour
        );
    }

    #[test]
    fn a_level_off_the_block_grid_still_encodes_whole_blocks() {
        // 2000-style: 100 px halves to 50 and 25, which are not multiples of 4 (the greyfell failure).
        let rgba = gradient(100, 100, |_, _| 255);
        let c = convert_pixels("k", "odd_mips", &rgba, 100, 100, 7, 100, 0, false).unwrap();
        let image = Ktx2Image::parse(&c.files[0].1).unwrap();
        assert_eq!(image.levels.len(), 3, "100, 50 and 25 px");
        assert!(c.entry.psnr > 35.0, "{}", c.entry.psnr);
    }

    #[test]
    fn odd_sizes_stay_with_the_original() {
        let rgba = gradient(30, 30, |_, _| 255);
        let c = convert_pixels("k", "odd", &rgba, 30, 30, 1, 1, 0, true).unwrap();
        assert!(c.entry.output.is_empty() && c.files.is_empty());
        assert!(c.entry.note.contains("original"));
    }

    /// A 32-bit, top-down TGA of `rgba` (the install's own file format for a test reference).
    fn tga(rgba: &[u8], w: u16, h: u16) -> Vec<u8> {
        let mut out = vec![0u8; 18];
        out[2] = 2; // uncompressed true colour
        out[12] = w as u8;
        out[13] = (w >> 8) as u8;
        out[14] = h as u8;
        out[15] = (h >> 8) as u8;
        out[16] = 32;
        out[17] = 0x20 | 0x08; // top-down, 8 alpha bits
        for p in rgba.as_chunks::<4>().0 {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        out
    }

    /// Our rule (ASSETS-02, the HD upscale): an HD copy that draws in the shipped cut-out's holes
    /// takes the shipped mask (and says so); one that spills nothing keeps its own band.
    #[test]
    fn an_hd_cut_out_that_draws_in_the_shipped_holes_takes_the_shipped_mask() {
        let mut source = gradient(4, 4, |_, _| 255);
        for y in 1..3 {
            for x in 1..3 {
                source[(y * 4 + x) * 4 + 3] = 0;
            }
        }
        let reference = tga(&source, 4, 4);
        // The upscale left faint coverage in the hole (a speck the cut-out draws).
        let mut up = gradient(8, 8, |_, _| 255);
        for y in 2..6 {
            for x in 2..6 {
                up[(y * 8 + x) * 4 + 3] = 90;
            }
        }
        let c = convert_hd_rgba("leaf", up.clone(), 8, 8, 7, 100, Some(&reference)).unwrap();
        assert!(c.entry.note.contains("cut-out mask"), "{}", c.entry.note);
        let image = Ktx2Image::parse(&c.files[0].1).unwrap();
        let decoded = image.into_block_image().decode_mip0().unwrap();
        assert!(
            decoded.pixels[(3 * 8 + 3) * 4 + 3] <= sf_image::ktx2::BC7_ALPHA_FLOOR,
            "the hole is a hole: {}",
            decoded.pixels[(3 * 8 + 3) * 4 + 3]
        );
        assert!(decoded.pixels[3] > 200, "the drawn texels stay drawn");
        // The same upscale with its holes at 0 spills nothing: its band is kept, no note.
        let mut clean = up;
        for y in 2..6 {
            for x in 2..6 {
                clean[(y * 8 + x) * 4 + 3] = 0;
            }
        }
        clean[7] = 200; // its own band value on a drawn texel (texel 1's alpha)
        let c = convert_hd_rgba("leaf", clean, 8, 8, 7, 100, Some(&reference)).unwrap();
        assert!(c.entry.note.is_empty(), "{}", c.entry.note);
    }

    /// ASSETS-02-6: an HD copy of a shipped black sheet says it is one, whatever its own
    /// encoded texels read.
    #[test]
    fn an_hd_copy_of_a_shipped_black_sheet_is_keyed_as_one() {
        // The shipped picture: a drawn centre, a black faint edge, holes.
        let mut source = gradient(16, 16, |_, _| 255);
        for (i, p) in source.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            match i {
                0..=127 => p.copy_from_slice(&[0, 0, 0, 20]),
                128..=191 => p[3] = 0,
                _ => {}
            }
        }
        let reference = tga(&source, 16, 16);
        // An upscale whose faint edge is bright reads as no sheet by itself.
        let up = gradient(32, 32, |_, _| 255);
        let key = |reference: Option<&[u8]>| {
            let c = convert_hd_rgba("branch", up.clone(), 32, 32, 7, 100, reference).unwrap();
            sf_image::ktx2::verdicts_of(&c.files[0].1).unwrap()
        };
        assert!(key(Some(&reference)).black_sheet);
        assert!(!key(None).black_sheet);
    }

    /// Our rule (ASSETS-02): an HD output of the previous converter is stale only where the rule
    /// changes it; one whose holes are holes is current.
    #[test]
    fn only_an_hd_output_that_draws_in_the_shipped_holes_is_stale() {
        let dir = std::env::temp_dir().join(format!("of-mask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = FolderFiles::loose(&dir);
        let mut source = gradient(4, 4, |_, _| 255);
        for y in 1..3 {
            for x in 1..3 {
                source[(y * 4 + x) * 4 + 3] = 0;
            }
        }
        let reference = tga(&source, 4, 4);
        // The output the previous converter wrote: the upscaler's faint coverage in the hole.
        let mut up = gradient(8, 8, |_, _| 255);
        for y in 2..6 {
            for x in 2..6 {
                up[(y * 8 + x) * 4 + 3] = 90;
            }
        }
        let previous = convert_pixels("hd:leaf", "leaf", &up, 8, 8, 7, 100, 0, false).unwrap();
        std::fs::write(dir.join("leaf.ktx2"), &previous.files[0].1).unwrap();
        assert!(cut_out_mask_pending(&files, "leaf", Some(&reference)));
        // The file this converter writes passes the same test.
        let fixed = convert_hd_rgba("leaf", up, 8, 8, 7, 100, Some(&reference)).unwrap();
        std::fs::write(dir.join("leaf.ktx2"), &fixed.files[0].1).unwrap();
        assert!(!cut_out_mask_pending(&files, "leaf", Some(&reference)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_manifest_skips_only_what_is_unchanged_and_present() {
        let dir = std::env::temp_dir().join(format!("of-texfmt-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rgba = gradient(8, 8, |_, _| 255);
        let c = convert_pixels("grass", "grass", &rgba, 8, 8, 42, 1, 0, true).unwrap();
        let mut m = Manifest::load(&dir);
        assert!(!m.is_current(&dir, "grass", 42));
        std::fs::write(dir.join("grass.ktx2"), &c.files[0].1).unwrap();
        m.entries.insert("grass".into(), c.entry);
        m.save(&dir).unwrap();
        let m = Manifest::load(&dir);
        assert!(m.is_current(&dir, "grass", 42));
        assert!(!m.is_current(&dir, "grass", 43), "the source changed");
        std::fs::remove_file(dir.join("grass.ktx2")).unwrap();
        assert!(!m.is_current(&dir, "grass", 42), "the output went missing");
        let mut old = Manifest::load(&dir);
        old.entries.get_mut("grass").unwrap().tool = "texfmt-0".into();
        assert!(!old.is_current(&dir, "grass", 42), "the tool version moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A deterministic `w x h` colour texture with texel-scale variation (and alpha `a`).
    fn noisy(w: usize, h: usize, a: u8) -> Vec<u8> {
        let mut seed = 0x2545_f491u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 24) as u8
        };
        (0..w * h)
            .flat_map(|_| [60 + next() / 2, 90 + next() / 3, 20 + next() / 8, a])
            .collect()
    }

    /// The mean colour of an upscale's `k x k` block over source texel `(sx, sy)`.
    fn block_mean(rgba: &[u8], w: usize, k: usize, sx: usize, sy: usize) -> [f32; 3] {
        let mut sum = [0f32; 3];
        for y in sy * k..(sy + 1) * k {
            for x in sx * k..(sx + 1) * k {
                for c in 0..3 {
                    sum[c] += f32::from(rgba[(y * w + x) * 4 + c]);
                }
            }
        }
        sum.map(|s| s / (k * k) as f32)
    }

    /// O5-33/O5-34 (ASSETS-02-CR1): an upscale the model darkened and shifted (the x4plus
    /// result of the terrain `...d` maps: -21/-14/-15) comes back to its source's colour per
    /// source texel, and the detail inside a block is kept.
    #[test]
    fn the_colour_restoration_brings_a_darkened_upscale_back_to_its_source() {
        let (sw, sh, k) = (16usize, 16usize, 4usize);
        let source = noisy(sw, sh, 255);
        let (w, h) = (sw * k, sh * k);
        // The model's result: the source enlarged, a fine checker of detail, darkened.
        let mut hd = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let s = &source[((y / k) * sw + x / k) * 4..][..4];
                let detail: i16 = if (x + y) % 2 == 0 { 6 } else { -6 };
                let shift = [-21i16, -14, -15];
                for c in 0..3 {
                    hd[(y * w + x) * 4 + c] =
                        (i16::from(s[c]) + shift[c] + detail).clamp(0, 255) as u8;
                }
                hd[(y * w + x) * 4 + 3] = 255;
            }
        }
        let before = block_mean(&hd, w, k, 5, 7);
        assert!(restore_source_colour(
            &mut hd, w as u32, h as u32, &source, 16, 16, true, false
        ));
        let mut worst = 0f32;
        for sy in 0..sh {
            for sx in 0..sw {
                let m = block_mean(&hd, w, k, sx, sy);
                for c in 0..3 {
                    let s = f32::from(source[(sy * sw + sx) * 4 + c]);
                    worst = worst.max((m[c] - s).abs());
                }
            }
        }
        let s = &source[(7 * sw + 5) * 4..][..3];
        assert!(
            (before[0] - f32::from(s[0])).abs() > 15.0,
            "the fixture is darkened"
        );
        // The [1 2 1] smoothing leaves part of a texel-to-texel difference; the mean shift goes.
        assert!(
            worst < 20.0,
            "a block stays far from its source texel: {worst}"
        );
        let mean_err: f32 = (0..sw * sh)
            .map(|i| {
                let m = block_mean(&hd, w, k, i % sw, i / sw);
                (0..3)
                    .map(|c| m[c] - f32::from(source[i * 4 + c]))
                    .sum::<f32>()
                    / 3.0
            })
            .sum::<f32>()
            / (sw * sh) as f32;
        assert!(mean_err.abs() < 1.0, "the mean shift is gone: {mean_err}");
        // The checker detail inside a block survives.
        let a = hd[(10 * w + 10) * 4];
        let b = hd[(10 * w + 11) * 4];
        assert!(
            a.abs_diff(b) >= 8,
            "the model's detail is kept ({a} vs {b})"
        );
    }

    /// The transparent texels of a source carry no weight: the correction there comes from
    /// their visible neighbours, and a source with no visible texel changes nothing.
    #[test]
    fn the_colour_restoration_ignores_what_the_source_does_not_show() {
        let (sw, sh, k) = (8usize, 8usize, 2usize);
        let mut source = noisy(sw, sh, 255);
        for x in 0..sw {
            // Row 3 is transparent and black under its alpha.
            source[(3 * sw + x) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
        }
        let (w, h) = (sw * k, sh * k);
        let mut hd: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let s = &source[(((i / w) / k) * sw + (i % w) / k) * 4..][..4];
                [s[0].saturating_sub(10), s[1].saturating_sub(10), s[2], 255]
            })
            .collect();
        restore_source_colour(&mut hd, w as u32, h as u32, &source, 8, 8, false, false);
        // The visible row beside the transparent one takes its whole correction (+10): the
        // hidden black under alpha 0 does not drag it down; the transparent row itself takes
        // its neighbours' correction.
        let up = block_mean(&hd, w, k, 4, 2);
        let src_up = f32::from(source[(2 * sw + 4) * 4]);
        assert!((up[0] - src_up).abs() < 1.0, "{} vs {src_up}", up[0]);
        let hidden = block_mean(&hd, w, k, 4, 3);
        assert!((hidden[0] - 10.0).abs() < 1.0, "{}", hidden[0]);
        let mut none = vec![9u8; 4 * 4 * 4];
        assert!(!restore_source_colour(
            &mut none,
            4,
            4,
            &[0u8; 2 * 2 * 4],
            2,
            2,
            false,
            false
        ));
        assert!(none.iter().all(|&v| v == 9));
        // Sizes that are no integer multiple are left alone.
        let mut odd = vec![9u8; 5 * 5 * 4];
        assert!(!restore_source_colour(
            &mut odd,
            5,
            5,
            &noisy(2, 2, 255),
            2,
            2,
            false,
            false
        ));
    }

    /// ground19: a terrain `...D` level's alpha is a blend strip and its colour under a zero alpha
    /// is drawn (the base map's detail mix). A wide transparent band - a strip quarter - kept the
    /// upscale's darkening under the visible-weighted rule (its smoothing reaches one texel); with
    /// `colour_under_alpha` the band's mean is the source's again.
    #[test]
    fn a_ground_strip_band_takes_the_colour_restoration_too() {
        let (sw, sh, k) = (16usize, 8usize, 2usize);
        let mut source = noisy(sw, sh, 255);
        for y in 0..sh {
            // Columns 4..12 are transparent: a strip band eight texels wide.
            for x in 4..12 {
                source[(y * sw + x) * 4 + 3] = 0;
            }
        }
        let (w, h) = (sw * k, sh * k);
        let darkened = |source: &[u8]| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    let s = &source[(((i / w) / k) * sw + (i % w) / k) * 4..][..4];
                    [
                        s[0].saturating_sub(15),
                        s[1].saturating_sub(15),
                        s[2].saturating_sub(15),
                        s[3],
                    ]
                })
                .collect()
        };
        let band_error = |hd: &[u8]| -> f32 {
            let mut worst = 0f32;
            for sy in 0..sh {
                for sx in 4..12 {
                    let m = block_mean(hd, w, k, sx, sy);
                    // Mid-band texels only: the [1 2 1] smoothing is not what is measured.
                    let s = f32::from(source[(sy * sw + sx) * 4]);
                    if (6..10).contains(&sx) {
                        worst = worst.max((m[0] - s).abs());
                    }
                }
            }
            worst
        };
        let mut weighted = darkened(&source);
        assert!(restore_source_colour(
            &mut weighted,
            w as u32,
            h as u32,
            &source,
            sw as u32,
            sh as u32,
            true,
            false
        ));
        assert!(
            band_error(&weighted) > 10.0,
            "the visible-weighted rule leaves the band dark: {}",
            band_error(&weighted)
        );
        let mut ground = darkened(&source);
        assert!(restore_source_colour(
            &mut ground,
            w as u32,
            h as u32,
            &source,
            sw as u32,
            sh as u32,
            true,
            true
        ));
        assert!(
            band_error(&ground) < 6.0,
            "a ground level's band is restored as well: {}",
            band_error(&ground)
        );
        // The alpha is never touched.
        let source_alpha = |i: usize| source[(((i / w) / k) * sw + (i % w) / k) * 4 + 3];
        assert!(ground
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .all(|(i, p)| p[3] == source_alpha(i)));
    }

    /// O5-34 (ASSETS-02-CR2): a normal map is known by its texels. The shipped water normal map
    /// is (127, 127, 234..255) everywhere; the "normal" buffalo's colour map is brown fur.
    #[test]
    fn a_normal_map_is_known_by_its_texels_not_its_name() {
        let water: Vec<u8> = (0..64)
            .flat_map(|i| [127, 127, 234 + (i % 20) as u8, 255])
            .collect();
        assert!(is_normal_map(&water));
        // A flat up-vector is a normal map too.
        assert!(is_normal_map(&[128, 128, 255, 255].repeat(16)));
        // Brown fur (the buffalo's mean is 86/65/48) and a mid grey are colour maps.
        assert!(!is_normal_map(&noisy(8, 8, 255)));
        assert!(!is_normal_map(&[86, 65, 48, 255].repeat(16)));
        assert!(!is_normal_map(&[128, 128, 128, 255].repeat(16)));
        assert!(!is_normal_map(&[]));
    }

    /// Real install textures for the resampler's tests: the HD source plan's first `want` whose
    /// longest side is 64..1024 px (a spread of real sizes; no giant outlier). Skips without
    /// `SPELLFORCE_INSTALL`.
    fn corpus_images(want: usize) -> Option<Vec<(String, sf_image::DecodedImage)>> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
        let params = json!({ "install": install.to_string_lossy() });
        let vfs = mounted_vfs(&params).ok()?;
        let keys: Vec<String> = vfs.keys().iter().map(|k| (*k).to_string()).collect();
        let mut out = Vec::new();
        for (stem, key) in hd_source_plan(keys, "", &Default::default(), false) {
            if out.len() >= want {
                break;
            }
            let Some(image) = vfs
                .read_virtual(&key)
                .ok()
                .and_then(|b| sf_image::decode(&b).ok())
            else {
                continue;
            };
            let longest = image.width.max(image.height);
            if (64..=1024).contains(&longest) {
                out.push((stem, image));
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// A pool of `threads` threads around one upscale: the parallel resampler spreads the plane's
    /// rows over whatever pool it runs in.
    fn upscale_in_pool(
        threads: usize,
        image: &sf_image::DecodedImage,
        factor: u32,
    ) -> (Vec<u8>, u32, u32) {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("the test's pool builds");
        pool.install(|| {
            upscale_rgba_channel_separated(&image.pixels, image.width, image.height, factor)
                .expect("the upscale takes the image")
        })
    }

    /// The HD source pass (the Real-ESRGAN/Lanczos upscale) reports its work in **input pixels**
    /// before the first texture is made and reaches that work as it goes: the first line states
    /// the backend, the source count and the whole Mpx, the last has all of it done. That is what
    /// the setup's estimate measures its rate from (`apps/openforce-setup/src/timing.rs`). The
    /// filter keeps the test to a handful of sources; the CPU filter keeps it off the GPU. Skips
    /// without `SPELLFORCE_INSTALL`.
    #[test]
    fn the_hd_source_pass_reports_its_work_in_input_pixels() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            eprintln!("skipped: SPELLFORCE_INSTALL not set");
            return;
        };
        let gamedata = std::env::temp_dir().join(format!(
            "openforce-sfkit-upscale-work-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&gamedata);
        std::fs::create_dir_all(&gamedata).expect("the temp game folder");
        let seen: std::sync::Arc<std::sync::Mutex<Vec<crate::jobs::Progress>>> =
            std::sync::Arc::default();
        let recorder = std::sync::Arc::clone(&seen);
        let watcher = crate::jobs::Watcher::silent().on_progress(move |p| {
            if let Ok(mut lines) = recorder.lock() {
                lines.push(p);
            }
        });
        let params = json!({
            "install": PathBuf::from(&install).display().to_string(),
            "gamedata": gamedata.display().to_string(),
            "limit": 1_000_000u64,
            "install_textures": false,
            "hd": true,
            "hd_upscale": 2,
            "hd_downscale": 1,
            "filter": "buffalo",
            "threads": 2,
            "force_cpu": true,
        });
        let ctx = crate::commands::Context::new(&gamedata);
        let report = cmd_assets_convert_with(&ctx, &params, &watcher).expect("the pass runs");
        let lines: Vec<Progress> = seen
            .lock()
            .map(|lines| {
                lines
                    .iter()
                    .filter(|p| p.stage == Stage::Upscale)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&gamedata);
        let first = lines.first().cloned().expect("the pass reported nothing");
        assert_eq!(first.done, 0, "the plan comes first");
        assert!(first.total > 0, "the plan counts no sources: {report}");
        assert!(first.work > 0, "the plan counts no input pixels: {report}");
        assert!(!first.machine.label.is_empty(), "the plan names no backend");
        assert!(!first.machine.gpu, "the CPU was forced");
        let last = lines.last().cloned().expect("the pass reported nothing");
        assert_eq!(last.done, first.total, "the sources all passed: {report}");
        assert_eq!(
            last.done_work, first.work,
            "the work came out whole: {report}"
        );
        // Every line carries the plan's whole work, so the estimate can follow any of them.
        assert!(lines.iter().all(|p| p.work == first.work));
    }

    /// upscale17: the parallel resampler is the serial one byte for byte. Real install textures,
    /// upscaled x2 inside a one-thread pool and inside the machine's pool, agree exactly (the
    /// rows are independent and each sample keeps its tap order, so the thread count cannot reach
    /// the output). Skips without `SPELLFORCE_INSTALL`.
    #[test]
    fn a_parallel_upscale_is_the_serial_bytes_on_real_textures() {
        let Some(images) = corpus_images(6) else {
            eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
            return;
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let (mut pixels, mut millis) = (0u64, 0u128);
        for (stem, image) in &images {
            let serial = upscale_in_pool(1, image, 2);
            let started = Instant::now();
            let parallel = upscale_in_pool(threads, image, 2);
            millis += started.elapsed().as_millis();
            assert_eq!(
                (serial.1, serial.2),
                (parallel.1, parallel.2),
                "{stem}: the size"
            );
            assert_eq!(
                serial.0, parallel.0,
                "{stem}: {threads} threads changed a byte"
            );
            pixels += u64::from(serial.1) * u64::from(serial.2);
        }
        eprintln!(
            "{} real textures: {pixels} output px, the parallel runs took {millis} ms on {threads} \
             threads",
            images.len()
        );
    }

    /// Heavy (--ignored): the same 200 real install textures upscaled x2 serially (a one-thread
    /// pool: the upscale before upscale17) and on the machine's pool, with the throughput of each.
    /// `UPSCALE_TEXTURES` picks the count. Prints megapixels per second of the output.
    #[test]
    #[ignore = "heavy: 200 real textures upscaled x2 twice, about two minutes"]
    fn probes_the_upscale_timing_on_200_real_textures() {
        let want = std::env::var("UPSCALE_TEXTURES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(200usize);
        let Some(images) = corpus_images(want) else {
            eprintln!("skipped: SPELLFORCE_INSTALL not set");
            return;
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let pixels: u64 = images
            .iter()
            // A x2 upscale is four output texels per source texel (= four bytes of source RGBA).
            .map(|(_, i)| u64::from(i.width) * u64::from(i.height) * 4)
            .sum();
        let (mut serial_bytes, mut parallel_bytes) = (0u64, 0u64);
        let mut serial = std::time::Duration::ZERO;
        let mut parallel = std::time::Duration::ZERO;
        for (_, image) in &images {
            let started = Instant::now();
            serial_bytes += upscale_in_pool(1, image, 2).0.len() as u64;
            serial += started.elapsed();
            let started = Instant::now();
            parallel_bytes += upscale_in_pool(threads, image, 2).0.len() as u64;
            parallel += started.elapsed();
        }
        assert_eq!(serial_bytes, parallel_bytes);
        let mpx = pixels as f64 / 1_000_000.0;
        eprintln!(
            "{want} real textures, {mpx:.1} output Mpx in total: serial {serial:.1?} \
             ({:.2} Mpx/s), {threads} threads {parallel:.1?} ({:.2} Mpx/s, {:.2}x)",
            mpx / serial.as_secs_f64(),
            mpx / parallel.as_secs_f64(),
            serial.as_secs_f64() / parallel.as_secs_f64().max(f64::EPSILON)
        );
    }

    /// Probe (--ignored): `PROBE_PNG` is one HD source; prints its size and whether it is a
    /// nearest-neighbour copy (the regress17 pixel test: an upscaler whose output repeats 2x2
    /// blocks fails it). Confirms a generated source is a real upscale.
    #[test]
    #[ignore = "reads the owner's folder"]
    fn probe_hd_source() {
        let Ok(path) = std::env::var("PROBE_PNG") else {
            return;
        };
        let bytes = std::fs::read(&path).expect("the probe reads its file");
        let (px, w, h) = decode_png_rgba("probe", &bytes).expect("the probe decodes its file");
        eprintln!(
            "{path}: {w}x{h}, nearest copy: {}",
            is_nearest_copy(&px, w, h)
        );
    }

    /// An HD entry as the converter writes it: the output current, its source (the PNG the
    /// upscaled picture was made from) named by its hash, and the kernel that made the source.
    fn hd_entry(stem: &str, source_hash: u64, upscale: &str) -> Entry {
        Entry {
            source_hash,
            tool: TOOL.to_string(),
            output: format!("{stem}.ktx2"),
            sidecar: String::new(),
            class: Class::Colour,
            width: 4,
            height: 4,
            source_bytes: 16,
            output_bytes: 16,
            gpu_bytes: 16,
            gpu_bytes_before: 64,
            psnr: 40.0,
            note: String::new(),
            upscale: upscale.to_string(),
            upscale_settings: "x4".to_string(),
            source: format!("texture/{stem}.dds"),
            shipped_hash: 0,
            mask_rule: sf_assets::curated_textures::MASK_RULE,
            edge_rule: 0,
            origin: String::new(),
        }
    }

    /// The owner's upscaler policy (2026-11-27): no silent fallback. A run that cannot use the GPU
    /// fails with the reason and the missing pieces; only the explicit flag allows the CPU, and
    /// then the report carries the warning. A release (`strict_upscale`) fails on a CPU output.
    #[test]
    fn the_hd_upscale_never_falls_back_to_the_cpu_silently() {
        let stems = ["aa"];
        let (gamedata, install) =
            packed_hd_install("policy", br#"{"version":1,"entries":{}}"#, &stems);
        // A real picture behind the stem (the fixture's bytes are not an image).
        let (w, h) = (64u32, 64u32);
        std::fs::write(
            install.join("texture/aa.tga"),
            tiny_tga(w, h, [40, 90, 160, 255]),
        )
        .unwrap();
        let params = json!({
            "install": install.display().to_string(),
            "gamedata": gamedata.display().to_string(),
            "limit": 10,
            "install_textures": false,
            "hd": true,
            "hd_upscale": 2,
            "hd_downscale": 1,
            "threads": 1,
            "allow_cpu_upscale": false,
        });
        let ctx = crate::commands::Context::new(&gamedata);
        let err = cmd_assets_convert_with(&ctx, &params, &crate::jobs::Watcher::silent())
            .expect_err("a GPU-less run without the flag is refused");
        let text = format!("{err}");
        assert!(text.contains("needs the GPU backend"), "{text}");
        assert!(text.contains("--allow-cpu-upscale"), "{text}");
        // The explicit flag: the CPU runs, and the report names the warning.
        let mut allowed = params.clone();
        allowed["allow_cpu_upscale"] = json!(true);
        let report = cmd_assets_convert_with(&ctx, &allowed, &crate::jobs::Watcher::silent())
            .expect("the allowed CPU run plans");
        assert!(
            report["upscale_warning"]
                .as_str()
                .is_some_and(|w| w.contains("--allow-cpu-upscale")),
            "{report}"
        );
        // A run with nothing to upscale is not an HD run: the next one (no flag) finds every
        // source current and answers without touching a backend it never uses.
        let current = cmd_assets_convert_with(&ctx, &params, &crate::jobs::Watcher::silent())
            .expect("a current folder needs no GPU");
        assert_eq!(
            current["upscale_would_generate"], 0,
            "the source the allowed run made is current"
        );
        // A release with the CPU is a failure, after the work it could do.
        let mut strict = allowed.clone();
        strict["strict_upscale"] = json!(true);
        // The earlier run left its PNG: force the source through the CPU again.
        strict["force"] = json!(true);
        let err = cmd_assets_convert_with(&ctx, &strict, &crate::jobs::Watcher::silent())
            .expect_err("strict refuses a CPU upscale");
        assert!(format!("{err}").contains("--strict-upscale"), "{err}");
        let _ = std::fs::remove_dir_all(gamedata.parent().unwrap_or(&gamedata));
    }

    /// An uncompressed 32-bit TGA of one colour (a picture `sf_image` decodes).
    fn tiny_tga(w: u32, h: u32, bgra: [u8; 4]) -> Vec<u8> {
        let mut out = vec![0u8; 18];
        out[2] = 2; // uncompressed true-colour
        out[12..14].copy_from_slice(&(w as u16).to_le_bytes());
        out[14..16].copy_from_slice(&(h as u16).to_le_bytes());
        out[16] = 32;
        out[17] = 0x28; // 8 alpha bits, top-down
        for _ in 0..(w * h) {
            out.extend_from_slice(&bgra);
        }
        out
    }

    /// Probe the owner's numbers (ignored: it reads the owner's pack).
    #[test]
    #[ignore = "reads the owner's pack and the install"]
    fn probe_owner_head_spills() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            return;
        };
        let install = PathBuf::from(install);
        let vfs = mounted_vfs(&json!({"install": install.display().to_string()})).unwrap();
        let stems = install_texture_stems(&vfs);
        let owner = owner_pack_path().and_then(|p| sf_pack::Archive::open(&p).ok());
        for stem in [
            "figure_hero_female_head_headband_short_black",
            "figure_hero_female_head_mediumhair_black",
            "figure_hero_male_head_beard_brown",
        ] {
            let source = sf_image::decode(&vfs.read_virtual(&stems[stem]).unwrap()).unwrap();
            let (sw, sh) = (source.width as usize, source.height as usize);
            for (label, copy) in [
                (
                    "owner",
                    owner
                        .as_ref()
                        .and_then(|a| a.read(&format!("textures_hd/{stem}.ktx2")).ok())
                        .and_then(|b| {
                            Ktx2Image::parse(&b)
                                .ok()
                                .and_then(|i| i.into_block_image().decode_mip0().ok())
                        }),
                ),
                ("synthetic", {
                    let (rgba, w, h) = upscale_rgba_channel_separated(
                        &source.pixels,
                        source.width,
                        source.height,
                        2,
                    )
                    .unwrap();
                    let alpha = AlphaClass::of_rgba(&rgba);
                    let mut levels = vec![(w, h, rgba)];
                    levels.extend(
                        sf_render::texprep::mip_chain(&levels[0].2, w, h)
                            .into_iter()
                            .take_while(|(lw, lh, _)| *lw >= 4 && *lh >= 4),
                    );
                    let encoded: Vec<Vec<u8>> = levels
                        .iter()
                        .map(|(lw, lh, px)| {
                            sf_assets::bc_encode::encode_bc7(
                                px,
                                *lw,
                                *lh,
                                alpha != AlphaClass::Opaque,
                                |_, _, _| None,
                            )
                        })
                        .collect();
                    let image = Ktx2Image {
                        format: Ktx2Format::Bc7Srgb,
                        width: w,
                        height: h,
                        levels: encoded,
                        alpha,
                        verdicts: None,
                    };
                    Ktx2Image::parse(&image.write(3).unwrap())
                        .ok()
                        .and_then(|i| i.into_block_image().decode_mip0().ok())
                }),
            ] {
                let Some(copy) = copy else {
                    eprintln!("{stem} [{label}]: absent");
                    continue;
                };
                let (cw, ch) = (copy.width as usize, copy.height as usize);
                let kx = cw / sw;
                let ky = ch / sh;
                let mut holes = 0;
                let mut drawn = 0;
                let mut copy_above_zero = 0;
                for sy in 0..sh {
                    for sx in 0..sw {
                        if source.pixels[(sy * sw + sx) * 4 + 3] != 0 {
                            continue;
                        }
                        holes += 1;
                        let mut any = false;
                        for y in sy * ky..(sy + 1) * ky {
                            for x in sx * kx..(sx + 1) * kx {
                                if copy.pixels[(y * cw + x) * 4 + 3] > 0 {
                                    copy_above_zero += 1;
                                    any = true;
                                }
                            }
                        }
                        if any {
                            drawn += 1;
                        }
                    }
                }
                let mut masked = copy.pixels.clone();
                let changed = sf_render::texprep::take_cut_out_mask(
                    &mut masked,
                    cw,
                    ch,
                    &source.pixels,
                    sw,
                    sh,
                );
                eprintln!(
                    "{stem} [{label}]: copy {cw}x{ch} holes {holes} holes-drawn {drawn} \
                     copy>0 {copy_above_zero} mask-changed {changed}"
                );
            }
        }
    }

    /// The three hero heads and the spilled texels the owner measured on their HD pack
    /// (ASSETS-02-CR4): 6,091 / 5,182 / 3,266 before the mask rule, 0 after.
    const HERO_HEADS: [(&str, usize); 3] = [
        ("figure_hero_female_head_headband_short_black", 6091),
        ("figure_hero_female_head_mediumhair_black", 5182),
        ("figure_hero_male_head_beard_brown", 3266),
    ];

    /// The owner's ready-made `textures_hd.ofpak` (read only), when it is on this machine.
    fn owner_pack_path() -> Option<PathBuf> {
        std::env::var_os("OPENFORCE_OWNER_HD_PACK")
            .map(PathBuf::from)
            .or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .skip(1)
                    .take(8)
                    .map(|base| base.join("OpenForce").join("textures_hd.ofpak"))
                    .find(|path| path.is_file())
            })
    }

    /// The same pack made here: each shipped head upscaled x2 with the CPU kernel and encoded
    /// **without** the mask rule (the pre-`texfmt-8` pixels), so the test also runs on a machine
    /// without the owner's pack.
    fn synthetic_head_pack(install: &Path) -> PathBuf {
        let vfs = mounted_vfs(&json!({"install": install.display().to_string()}))
            .expect("the install mounts");
        let stems = install_texture_stems(&vfs);
        let dir = std::env::temp_dir().join(format!("of-synthetic-heads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        for (stem, _) in HERO_HEADS {
            let key = stems
                .get(stem)
                .expect("the install serves the head's texture");
            let source = sf_image::decode(&vfs.read_virtual(key).unwrap()).unwrap();
            let (rgba, w, h) =
                upscale_rgba_channel_separated(&source.pixels, source.width, source.height, 2)
                    .unwrap();
            let alpha = AlphaClass::of_rgba(&rgba);
            let mut levels = vec![(w, h, rgba)];
            levels.extend(
                sf_render::texprep::mip_chain(&levels[0].2, w, h)
                    .into_iter()
                    .take_while(|(lw, lh, _)| *lw >= 4 && *lh >= 4),
            );
            let encoded: Vec<Vec<u8>> = levels
                .iter()
                .map(|(lw, lh, px)| {
                    sf_assets::bc_encode::encode_bc7(
                        px,
                        *lw,
                        *lh,
                        alpha != AlphaClass::Opaque,
                        |_, _, _| None,
                    )
                })
                .collect();
            let image = Ktx2Image {
                format: Ktx2Format::Bc7Srgb,
                width: w,
                height: h,
                levels: encoded,
                alpha,
                verdicts: None,
            };
            writer.add(sf_pack::EntryInput::new(
                format!("textures_hd/{stem}.ktx2"),
                image.write(3).unwrap(),
            ));
        }
        std::fs::write(dir.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();
        dir
    }

    /// The spilled-texel count of one output in `gamedata`'s pack against its shipped source: the
    /// source holes the copy draws above the renderer's alpha floor (0 after the rule).
    fn spilled_in_pack(gamedata: &Path, install: &Path, stem: &str) -> usize {
        let files = FolderFiles::open(gamedata, "textures_hd");
        let bytes = files
            .read(&format!("{stem}.ktx2"))
            .expect("the pack serves the output");
        let copy = Ktx2Image::parse(&bytes)
            .unwrap()
            .into_block_image()
            .decode_mip0()
            .unwrap();
        let vfs = mounted_vfs(&json!({"install": install.display().to_string()})).unwrap();
        let stems = install_texture_stems(&vfs);
        let source = sf_image::decode(&vfs.read_virtual(&stems[stem]).unwrap()).unwrap();
        sf_render::texprep::cut_out_mask_spill_count(
            &copy.pixels,
            copy.width as usize,
            copy.height as usize,
            &source.pixels,
            source.width as usize,
            source.height as usize,
        )
    }

    /// ASSETS-02-CR4, the lane's acceptance: the three hero heads draw no texel their shipped
    /// cut-out leaves empty, **from a pack with no PNGs**. The fixture is made here from the
    /// shipped heads, upscaled by the CPU kernel **without** the mask rule, so it carries a known
    /// spill on every machine. It never reads the owner's live `textures_hd.ofpak`: the 2026-11-29
    /// repair brought that pack to its repaired state, so the "before" spill is 0 there and the
    /// test would prove nothing. A record written by the placement path is what names the outputs;
    /// the repair re-upscales them from the shipped textures.
    #[test]
    fn the_three_hero_heads_lose_every_spilled_texel_from_a_pack_without_pngs() {
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from);
        let Some(install) =
            install.filter(|root| root.join("pak").is_dir() || root.join("base.ofpak").is_file())
        else {
            eprintln!("skip: SPELLFORCE_INSTALL is not an install (the shipped heads are needed)");
            return;
        };
        let gamedata = synthetic_head_pack(&install);
        // A ready-made pack: no loose folder, no PNG, no record until the placement writes one.
        assert!(!gamedata.join("textures_hd").is_dir(), "no loose folder");
        assert!(!FolderFiles::open(&gamedata, "textures_hd").present("manifest.json"));
        let record = crate::hdrepair::adopt_placed_hd_pack(
            &gamedata,
            &install,
            sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS,
            "from a downloaded pack (no stamp)",
            false,
        )
        .expect("the placement records a ready-made pack");
        assert_eq!(record["entries"], 3, "{record}");
        assert_eq!(record["with_source"], 3, "{record}");
        assert_eq!(
            record["mask_rule"], 0,
            "an unstamped pack is not claimed current"
        );
        let files = FolderFiles::open(&gamedata, "textures_hd");
        assert!(
            files.present("manifest.json"),
            "the record travels in the pack"
        );
        // Before: the shipped cut-out's holes the copy draws (the defect the rule repairs).
        let before: Vec<usize> = HERO_HEADS
            .iter()
            .map(|(stem, _)| spilled_in_pack(&gamedata, &install, stem))
            .collect();
        // The fixture's own known spill (the CPU kernel without the rule). The owner's ready-made
        // pack measured 6,091 / 5,182 / 3,266 before the rule (ASSETS-02-CR4); this fixture is
        // Lanczos-upscaled, so its holes differ, but every head still draws in them.
        assert_eq!(before, vec![1987, 2903, 339], "the fixture's known spill");
        let params = json!({
            "gamedata": gamedata.display().to_string(),
            "install": install.display().to_string(),
            "rule": "cut-out-mask",
            "allow_cpu_upscale": true,
            "limit": 3,
        });
        let ctx = crate::commands::Context::new(&gamedata);
        let report = crate::hdrepair::cmd_assets_repair(&ctx, &params).expect("the repair runs");
        assert_eq!(report["targets"], 3, "{report}");
        assert_eq!(report["repaired"], 3, "{report}");
        assert_eq!(
            report["spilled_before"],
            before.iter().sum::<usize>(),
            "{report}"
        );
        assert_eq!(report["spilled_after"], 0, "{report}");
        assert_eq!(report["pack"]["rewritten"], true, "{report}");
        let items = report["items"].as_array().expect("items");
        // The mask texels the rule rewrites in this fixture (its own counts, fixed here so a
        // change in the upscaler or the rule is visible; the owner's pack differs, see above).
        assert_eq!(items[0]["mask_texels_before"], 25362, "{report}");
        assert_eq!(items[1]["mask_texels_before"], 27463, "{report}");
        assert_eq!(items[2]["mask_texels_before"], 23448, "{report}");
        for (stem, _) in HERO_HEADS {
            assert_eq!(
                spilled_in_pack(&gamedata, &install, stem),
                0,
                "{stem} still draws in its shipped holes"
            );
        }
        // The rewritten pack names each output's recipe: the shipped source and its hash, the
        // upscaler and its settings, the mask rule.
        let files = FolderFiles::open(&gamedata, "textures_hd");
        let manifest = Manifest::load_in(&files);
        for (stem, _) in HERO_HEADS {
            let entry = manifest
                .entries
                .get(&format!("hd:{stem}"))
                .unwrap_or_else(|| panic!("{stem} has no record"));
            assert!(entry.source.contains(stem), "{}: {}", stem, entry.source);
            assert!(entry.source.ends_with(".dds"), "{}: {}", stem, entry.source);
            assert_ne!(entry.shipped_hash, 0, "{stem}");
            assert_eq!(entry.upscale, UPSCALE_CPU, "{stem}");
            assert_eq!(entry.upscale_settings, upscale_settings(2, 1), "{stem}");
            assert_eq!(
                entry.mask_rule,
                sf_assets::curated_textures::MASK_RULE,
                "{stem}"
            );
            assert_eq!(entry.tool, TOOL, "{stem}");
        }
        // No PNG anywhere, and no loose output left in front of the pack.
        let loose = std::fs::read_dir(gamedata.join("textures_hd"))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .to_ascii_lowercase()
                            .ends_with(".png")
                    })
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(loose, 0, "the repair needed no PNG and left none");
        assert!(!gamedata
            .join("textures_hd")
            .join(format!("{}.ktx2", HERO_HEADS[0].0))
            .exists());
        let _ = std::fs::remove_dir_all(&gamedata);
    }

    /// A gamedata folder whose `textures_hd` is **packed** - the record and the outputs in
    /// `textures_hd.ofpak`, no loose folder - and the install its stems come from. Returns
    /// `(gamedata, install)`.
    fn packed_hd_install(tag: &str, record: &[u8], stems: &[&str]) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("of-hd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("install");
        let gamedata = root.join("gamedata");
        std::fs::create_dir_all(install.join("texture")).unwrap();
        // `require_install` wants the folder the original's paks live in; the fixture's install is
        // bare, and the stems come from its `texture/` names alone.
        std::fs::create_dir_all(install.join("pak")).unwrap();
        std::fs::create_dir_all(&gamedata).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/manifest.json",
            record.to_vec(),
        ));
        for stem in stems {
            std::fs::write(
                install.join("texture").join(format!("{stem}.tga")),
                b"a texture",
            )
            .unwrap();
            writer.add(sf_pack::EntryInput::new(
                format!("textures_hd/{stem}.ktx2"),
                vec![7u8; 16],
            ));
        }
        std::fs::write(gamedata.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();
        (gamedata, install)
    }

    /// One `assets.convert` pass over the HD folder of a fixture, as the setup calls it.
    fn run_hd_convert(install: &Path, gamedata: &Path, dry: bool, trusted: &[String]) -> Value {
        run_hd_convert_with_cache(install, gamedata, dry, trusted, None)
    }

    /// [`run_hd_convert`] with the HD source cache the setup keeps outside the install.
    fn run_hd_convert_with_cache(
        install: &Path,
        gamedata: &Path,
        dry: bool,
        trusted: &[String],
        cache: Option<&Path>,
    ) -> Value {
        let params = json!({
            "install": install.display().to_string(),
            "gamedata": gamedata.display().to_string(),
            "limit": 1_000_000u64,
            "install_textures": false,
            "hd": true,
            "hd_upscale": 2,
            "hd_downscale": 1,
            "threads": 2,
            "force_cpu": true,
            "dry": dry,
            "trusted": trusted,
            "hd_cache": cache.map(|dir| dir.display().to_string()),
        });
        let ctx = crate::commands::Context::new(gamedata);
        cmd_assets_convert_with(&ctx, &params, &crate::jobs::Watcher::silent())
            .expect("the pass runs")
    }

    fn count(report: &Value, field: &str) -> u64 {
        report
            .pointer(&format!("/textures_hd/{field}"))
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX)
    }

    /// The owner's 2026-11-25 install, and the release-blocking defect: `textures_hd.ofpak`
    /// carries an **empty** record beside 4,666 outputs, and the setup's stage record (same tool,
    /// settings and install) names them all. The run after that planned 4,666 sources (4 h 50 min
    /// of Real-ESRGAN). An empty or partial record must not disable the stage record's stand-in,
    /// per output: dry and real both upscale nothing and write nothing.
    #[test]
    fn a_packed_folder_with_an_empty_record_upscales_nothing_its_stage_record_names() {
        let stems = ["aa", "bb", "cc"];
        let trusted: Vec<String> = stems
            .iter()
            .map(|stem| format!("textures_hd/{stem}.ktx2"))
            .collect();
        let (gamedata, install) =
            packed_hd_install("empty-record", br#"{"version":1,"entries":{}}"#, &stems);
        let dry = run_hd_convert(&install, &gamedata, true, &trusted);
        assert!(
            !dry.pointer("/textures_hd/upscale_backend")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty(),
            "the fixture's install did not mount, so nothing was planned: {dry}"
        );
        assert_eq!(count(&dry, "found"), 3, "{dry}");
        assert_eq!(count(&dry, "upscale_would_generate"), 0, "{dry}");
        assert_eq!(count(&dry, "would_write"), 0, "{dry}");
        assert!(
            !gamedata.join("textures_hd/aa.png").exists(),
            "the dry run wrote a source"
        );
        let real = run_hd_convert(&install, &gamedata, false, &trusted);
        assert_eq!(count(&real, "written"), 0, "{real}");
        assert_eq!(count(&real, "skipped"), 3, "{real}");
        assert!(
            !gamedata.join("textures_hd/aa.png").exists(),
            "the real run upscaled a source"
        );
        assert!(
            !gamedata.join("textures_hd/manifest.json").exists(),
            "a run that wrote nothing rewrote the record (the pack would be rebuilt for it)"
        );
        let _ = std::fs::remove_dir_all(gamedata.parent().unwrap_or(&gamedata));
    }

    /// A current output needs no source, and a source that comes back (the setup's cache link, a
    /// stash the player restored) never makes it stale: the record's entry decides. Only a source
    /// that is **another picture** makes the output stale, and even then it is re-encoded from that
    /// source, never upscaled again.
    #[test]
    fn a_current_hd_output_needs_no_source_and_a_restored_one_changes_nothing() {
        let stems = ["aa", "bb"];
        let png = b"the source the picture was made from".to_vec();
        let mut entries = BTreeMap::new();
        // `aa`: the 0.1.5 install, its kernel never recorded, no source anywhere.
        entries.insert("hd:aa".to_string(), hd_entry("aa", 0, ""));
        // `bb`: its source hash recorded, the source itself stashed away.
        entries.insert("hd:bb".to_string(), hd_entry("bb", fnv1a64(&png), ""));
        let record = serde_json::to_vec(&Manifest {
            version: MANIFEST_VERSION,
            source_plan: SOURCE_PLAN,
            entries,
        })
        .unwrap();
        let (gamedata, install) = packed_hd_install("source-free", &record, &stems);
        let dry = run_hd_convert(&install, &gamedata, true, &[]);
        assert_eq!(count(&dry, "found"), 2, "{dry}");
        assert_eq!(count(&dry, "upscale_would_generate"), 0, "{dry}");
        assert_eq!(count(&dry, "would_write"), 0, "{dry}");
        // Its source comes back byte for byte: still current, nothing is read or written.
        std::fs::create_dir_all(gamedata.join("textures_hd")).unwrap();
        std::fs::write(gamedata.join("textures_hd/bb.png"), &png).unwrap();
        let dry = run_hd_convert(&install, &gamedata, true, &[]);
        assert_eq!(count(&dry, "upscale_would_generate"), 0, "{dry}");
        assert_eq!(count(&dry, "would_write"), 0, "{dry}");
        let real = run_hd_convert(&install, &gamedata, false, &[]);
        assert_eq!(count(&real, "written"), 0, "{real}");
        assert_eq!(count(&real, "skipped"), 2, "{real}");
        // Another picture for `bb` (the player's own PNG): the output is remade **from it** -
        // one encode, no upscale.
        std::fs::write(gamedata.join("textures_hd/bb.png"), b"another picture").unwrap();
        let dry = run_hd_convert(&install, &gamedata, true, &[]);
        assert_eq!(count(&dry, "upscale_would_generate"), 0, "{dry}");
        assert_eq!(count(&dry, "would_write"), 1, "{dry}");
        assert_eq!(count(&dry, "sources_changed"), 1, "{dry}");
        let _ = std::fs::remove_dir_all(gamedata.parent().unwrap_or(&gamedata));
    }

    /// The dry run plans against the HD source cache (`hd_cache`) exactly as a real run plans
    /// against the sources the setup seeds from it: a converter bump on a `--keep-hd-sources`
    /// install re-encodes from the cached source (no new upscale), and the dry run says so.
    #[test]
    fn a_cached_hd_source_is_in_the_dry_runs_plan() {
        // A previous converter's output: stale by tool, so it has to be rebuilt, and its source
        // is not in the folder (a packed install keeps none).
        let stems = ["landscape_grass_l8"];
        let mut entries = BTreeMap::new();
        let mut entry = hd_entry(stems[0], 0, UPSCALE_GPU);
        entry.tool = sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS.to_string();
        entries.insert(format!("hd:{}", stems[0]), entry);
        let record = serde_json::to_vec(&Manifest {
            version: MANIFEST_VERSION,
            source_plan: SOURCE_PLAN,
            entries,
        })
        .unwrap();
        let (gamedata, install) = packed_hd_install("cached-source", &record, &stems);
        // No source anywhere: the pass makes one from the install texture.
        let dry = run_hd_convert(&install, &gamedata, true, &[]);
        assert_eq!(count(&dry, "upscale_would_generate"), 1, "{dry}");
        // The cache holds it: the source is used as it is, so the plan makes none - and the dry
        // run counts the encode the real run would do with it.
        let cache = gamedata.parent().unwrap_or(&gamedata).join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let source = encode_png(&noisy(8, 8, 255), 8, 8).unwrap();
        std::fs::write(cache.join(format!("{}.png", stems[0])), &source).unwrap();
        let dry = run_hd_convert_with_cache(&install, &gamedata, true, &[], Some(&cache));
        assert_eq!(count(&dry, "upscale_would_generate"), 0, "{dry}");
        assert_eq!(count(&dry, "would_write"), 1, "{dry}");
        // The real run after the setup's seed (`job::seed_hd_sources`): one encode from the cached
        // source, no new upscale, the source itself untouched.
        std::fs::create_dir_all(gamedata.join("textures_hd")).unwrap();
        std::fs::copy(
            cache.join(format!("{}.png", stems[0])),
            gamedata
                .join("textures_hd")
                .join(format!("{}.png", stems[0])),
        )
        .unwrap();
        let real = run_hd_convert(&install, &gamedata, false, &[]);
        assert_eq!(count(&real, "written"), 1, "{real}");
        assert_eq!(count(&real, "failed"), 0, "{real}");
        assert_eq!(
            std::fs::read(
                gamedata
                    .join("textures_hd")
                    .join(format!("{}.png", stems[0]))
            )
            .unwrap(),
            source,
            "the source was written over instead of used"
        );
        let _ = std::fs::remove_dir_all(gamedata.parent().unwrap_or(&gamedata));
    }

    /// The kernel rule the two tests above rest on: an entry that recorded no upscaler is current    /// as it stands (its pixels are the **source's**, and a packed install keeps no source), while
    /// a named old kernel is still made again.
    #[test]
    fn an_hd_entry_without_a_recorded_kernel_is_current_and_an_old_kernel_is_not() {
        let never = || false;
        assert!(!upscale_is_stale("", Some(TOOL), never));
        assert!(!upscale_is_stale(UPSCALE_VERIFIED, Some(TOOL), never));
        assert!(!upscale_is_stale(UPSCALE_KEPT, Some(TOOL), never));
        assert!(upscale_is_stale("lanczos-1", Some(TOOL), never));
        assert!(upscale_is_stale(UPSCALE_CPU, Some(TOOL), never));
    }

    /// The owner's ofpak-only install (2026-11-24): the record lives inside `textures.ofpak`
    /// beside the output, and a run must read both through the folder. Without this the record
    /// read "nothing yet" and every texture was converted again.
    #[test]
    fn a_packed_record_makes_its_entry_current() {
        let root = std::env::temp_dir().join(format!("of-packed-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = b"a source";
        let mut entries = BTreeMap::new();
        entries.insert(
            "a".to_string(),
            Entry {
                source_hash: fnv1a64(source),
                tool: TOOL.to_string(),
                output: "a.ktx2".to_string(),
                sidecar: String::new(),
                class: Class::Colour,
                width: 4,
                height: 4,
                source_bytes: source.len() as u64,
                output_bytes: 16,
                gpu_bytes: 16,
                gpu_bytes_before: 64,
                psnr: 40.0,
                note: String::new(),
                upscale: String::new(),
                upscale_settings: String::new(),
                source: String::new(),
                shipped_hash: 0,
                mask_rule: 0,
                edge_rule: 0,
                origin: String::new(),
            },
        );
        let record = serde_json::to_vec(&Manifest {
            version: MANIFEST_VERSION,
            source_plan: SOURCE_PLAN,
            entries,
        })
        .unwrap();
        // An entry of the previous tool: current for a plain texture, and the terrain level rule
        // is `curated_textures`' own (tested there).
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("textures/manifest.json", record));
        writer.add(sf_pack::EntryInput::new("textures/a.ktx2", vec![7u8; 16]));
        std::fs::write(root.join("textures.ofpak"), writer.finish().unwrap()).unwrap();

        let files = FolderFiles::open(&root, "textures");
        assert!(!files.has_loose(), "the packed install has no loose folder");
        let manifest = Manifest::load_in(&files);
        assert!(Manifest::record_present(&files));
        assert!(
            manifest.is_current_in(&files, "a", fnv1a64(source)),
            "a current entry with its output in the pack"
        );
        assert!(!manifest.is_current_in(&files, "a", fnv1a64(b"changed source")));
        assert!(!manifest.is_current_in(&files, "b", fnv1a64(source)));
        // The loose record of a converter that just ran wins over the pack's.
        std::fs::create_dir_all(root.join("textures")).unwrap();
        std::fs::write(root.join("textures/manifest.json"), b"{\"version\":1}").unwrap();
        assert_eq!(
            Manifest::load_in(&files).entries.len(),
            0,
            "the loose record is the fresher copy"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The manifest states the gentle blend a run used, and nothing when it used none.
    #[test]
    fn the_upscale_settings_name_the_gentle_blend() {
        assert_eq!(upscale_settings(4, 2), "x4/2");
        assert_eq!(upscale_settings_gentle(4, 2, 0, 0), "x4/2");
        assert_eq!(upscale_settings_gentle(4, 2, 60, 0), "x4/2 detail 60");
        assert_eq!(upscale_settings_gentle(4, 2, 0, 50), "x4/2 blend 50");
        assert_eq!(
            upscale_settings_gentle(4, 2, 35, 50),
            "x4/2 detail 35 blend 50"
        );
    }
}
