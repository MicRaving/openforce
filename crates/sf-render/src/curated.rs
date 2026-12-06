// SPDX-License-Identifier: GPL-3.0-or-later
//! The curated texture lookup: HD (when the setting is on) -> converted KTX2 -> the install's
//! own file (`docs/spec/ASSETS-02-CURATED.md`).
//!
//! The folder is the game folder of `sf_assets::GamedataDir` (`OPENFORCE_GAMEDATA`, else the shard
//! a lane or a test was given when it holds a conversion, else `%LOCALAPPDATA%\OpenForce\gamedata`;
//! owner row 2026-11-25: a test routine works in its shard). Its `textures` and `textures_hd`
//! listings are read once; a stem not in them costs a hash probe. Anything wrong with a file (a
//! damaged KTX2, a format the reader does not take) is a miss: the caller then reads the original,
//! silently.
//!
//! `OPENFORCE_NO_CURATED_TEXTURES` set (any value) turns the converted folder off, the A/B
//! switch the measurements and the golden scenarios use.

use sf_assets::curated_textures::{stems_in_sources, texture_stem};
use sf_assets::{GamedataDir, Sources};
use sf_image::ktx2::Ktx2Image;
use sf_image::BlockImage;
use std::collections::HashSet;

/// The environment switch that ignores the converted folder.
pub const DISABLE_ENV: &str = "OPENFORCE_NO_CURATED_TEXTURES";

/// Set: every read of an HD file is printed (`hd-read: textures_hd/<stem>.ktx2`), which pictures
/// of the HD tier a run asks for.
pub const HD_LOG_ENV: &str = "OPENFORCE_HD_LOG";

/// How many textures were drawn from the HD folder so far (the scenario capture notes report it:
/// the proof that the switch changed what a capture shows).
static HD_LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How many textures were drawn from the converted (`textures/`) tier so far (the qa-reveal-r48
/// probe: which tier a run's textures came from, HD / converted / the install's own file).
static CONVERTED_LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How many textures fell through to the install's own file (the paks or the loose `texture/`
/// tree) because neither curated folder had a usable copy.
static RAW_LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The number of HD textures loaded so far in this process.
pub fn hd_loads() -> u64 {
    HD_LOADS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The number of converted-tier textures loaded so far in this process.
pub fn converted_loads() -> u64 {
    CONVERTED_LOADS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The number of textures read from the install's own file so far in this process.
pub fn raw_loads() -> u64 {
    RAW_LOADS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The listings of the game folder's texture sub-folders.
#[derive(Clone, Default)]
pub struct CuratedTextures {
    dir: Option<GamedataDir>,
    converted: HashSet<String>,
    hd: HashSet<String>,
    hd_on: bool,
    sources: Sources,
}

/// Which folder a texture came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Converted,
    Hd,
}

impl CuratedTextures {
    /// The folder the environment names, when it holds converted textures and is not disabled.
    pub fn from_environment() -> CuratedTextures {
        if std::env::var_os(DISABLE_ENV).is_some() {
            return CuratedTextures::default();
        }
        CuratedTextures::at(GamedataDir::resolve())
    }

    /// The lookup over `dir` (`None` turns it off).
    pub fn at(dir: Option<GamedataDir>) -> CuratedTextures {
        let Some(dir) = dir else {
            return CuratedTextures::default();
        };
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            if let Some(w) = sf_assets::curated_textures::stale_report(&dir).warning() {
                eprintln!("WARNING: {w}");
            }
        });
        let sources = dir.sources();
        let converted = stems_in_sources(&sources, "textures");
        let hd = stems_in_sources(&sources, "textures_hd");
        CuratedTextures {
            dir: Some(dir),
            converted,
            hd,
            hd_on: false,
            sources,
        }
    }

    /// The bytes of a curated file, from the packs and the loose folder in lookup order. `path`
    /// is the loose path [`CuratedTextures::path_of`] names; a file inside a `<folder>.ofpak`
    /// has no such path, so the folder's root is cut off and the rest is the pack's entry name.
    /// A name the sources lack is read from `path` itself.
    pub fn read_file(&self, path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        if let Some(dir) = &self.dir {
            if let Ok(rel) = path.strip_prefix(dir.root()) {
                let name = rel
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if name.starts_with("textures_hd/") && std::env::var_os(HD_LOG_ENV).is_some() {
                    eprintln!("hd-read: {name}");
                }
                if let Some(bytes) = self.sources.read(&name) {
                    return Ok(bytes);
                }
            }
        }
        std::fs::read(path)
    }

    /// The bytes of the curated KTX2 file at `path` that hold its header and its key/value
    /// block, which is all a shape question reads: its first [`HEAD_BYTES`] where a source can
    /// give them (the packs store KTX2 files uncompressed), else the whole file
    /// (PERF-01-109).
    fn read_head(&self, path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        if let Some(dir) = &self.dir {
            if let Ok(rel) = path.strip_prefix(dir.root()) {
                let name = rel
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if let Some(head) = self.sources.read_prefix(&name, HEAD_BYTES) {
                    if holds_ktx2_keys(&head) {
                        return Ok(head);
                    }
                }
            }
        }
        self.read_file(path)
    }

    /// The `hd_textures` setting.
    pub fn set_hd(&mut self, on: bool) {
        self.hd_on = on;
    }

    /// The `hd_textures` setting as last set.
    pub fn hd_on(&self) -> bool {
        self.hd_on
    }

    /// Whether any converted texture is available.
    pub fn is_active(&self) -> bool {
        self.dir.is_some() && (!self.converted.is_empty() || (self.hd_on && !self.hd.is_empty()))
    }

    /// The grounds this HD folder serves only from a **chart level** while the install also has the
    /// ground's own `.dds`: the shape a pack built before the HD source plan 2 has (ASSETS-02-7).
    /// The rule is [`sf_assets::curated_textures::grounds_from_levels_only`], shared with the setup
    /// and the converter; `drives` names the ground stems the install ships a `.dds` for.
    pub fn grounds_from_levels_only<'a>(
        &self,
        drives: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        if self.dir.is_none() {
            return Vec::new();
        }
        sf_assets::curated_textures::grounds_from_levels_only(&self.hd, drives)
    }

    /// The texture named `name` (file name, path or stem) as the GPU's own blocks, from the
    /// HD folder first when the setting is on, then the converted one. `None` is "read the
    /// original".
    pub fn load(&self, name: &str) -> Option<(BlockImage, Source)> {
        self.load_with_verdicts(name)
            .map(|(blocks, source, _)| (blocks, source))
    }

    /// [`CuratedTextures::load`] with the texel verdicts the file carries as a key
    /// (`OFVerdicts`), read from the same bytes: the file is not read a second time for them.
    pub fn load_with_verdicts(
        &self,
        name: &str,
    ) -> Option<(BlockImage, Source, Option<sf_image::TexelVerdicts>)> {
        let (path, source) = self.path_of(name)?;
        let parsed = self
            .read_file(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                blocks_of(&bytes).map(|blocks| (blocks, sf_image::ktx2::verdicts_of(&bytes)))
            });
        match parsed {
            Ok((blocks, verdicts)) => {
                if source == Source::Hd {
                    HD_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                } else {
                    CONVERTED_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Some((blocks, source, verdicts))
            }
            Err(reason) => {
                eprintln!(
                    "curated: {} unusable ({reason}); reading the shipped texture",
                    path.display()
                );
                None
            }
        }
    }

    /// [`CuratedTextures::load`] for a consumer that reads only mip 0 (the CPU decodes): the
    /// levels below it are not inflated (PERF-01-RAM).
    pub fn load_mip0(&self, name: &str) -> Option<BlockImage> {
        let (path, source) = self.path_of(name)?;
        let blocks = self
            .read_file(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| blocks_of_mip0(&bytes))
            .ok()?;
        if source == Source::Hd {
            HD_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            CONVERTED_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Some(blocks)
    }

    /// [`CuratedTextures::load_mip0`] restricted to the HD folder (a terrain tile's upscale).
    pub fn load_hd_mip0(&self, name: &str) -> Option<BlockImage> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        if !self.hd_on || !self.hd.contains(&stem) {
            return None;
        }
        let blocks = self
            .read_file(&dir.hd_texture(&stem))
            .map_err(|e| e.to_string())
            .and_then(|bytes| blocks_of_mip0(&bytes))
            .ok()?;
        HD_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(blocks)
    }

    /// The width of the converted (shipped-size) copy of `name`, off its header; `None` when the
    /// folder has none.
    pub fn converted_width(&self, name: &str) -> Option<u32> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        if !self.converted.contains(&stem) {
            return None;
        }
        let bytes = self.read_head(&dir.converted_texture(&stem)).ok()?;
        sf_image::probe_ktx2_shape_alpha(&bytes)
            .ok()
            .map(|(_, width, _, _)| width)
    }

    /// Whether the converted copy of `name` (the shipped tier's own picture) is a black sheet
    /// (RENDER-01-07), off its header. `None` when there is no converted tier to ask (the caller
    /// then judges the install's own file); a tier that lacks the stem answers `false` (the
    /// converter leaves an opaque texture to the install).
    pub fn converted_black_sheet(&self, name: &str) -> Option<bool> {
        let dir = self.dir.as_ref()?;
        if self.converted.is_empty() {
            return None;
        }
        let stem = texture_stem(name);
        if !self.converted.contains(&stem) {
            return Some(false);
        }
        let bytes = self.read_head(&dir.converted_texture(&stem)).ok()?;
        Some(sf_image::ktx2::verdicts_of(&bytes).is_some_and(|v| v.black_sheet))
    }

    /// Whether the HD folder holds the stem of `name` and the setting is on (no file is read).
    pub fn has_hd(&self, name: &str) -> bool {
        self.dir.is_some() && self.hd_on && self.hd.contains(&texture_stem(name))
    }

    /// [`CuratedTextures::load`] restricted to the converted folder (`textures/`): the shipped
    /// tier's own file, never the HD upscale. A terrain ground's converted copy is the ground
    /// cache `sfkit assets.convert` writes (`PERF-01-GPU-61`), so the terrain can take the
    /// shipped tier's blocks while the HD setting is off - and an install converted before that
    /// cache existed simply has no such stem and answers `None`.
    pub fn load_converted(&self, name: &str) -> Option<BlockImage> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        if !self.converted.contains(&stem) {
            return None;
        }
        let blocks = self
            .read_file(&dir.converted_texture(&stem))
            .map_err(|e| e.to_string())
            .and_then(|bytes| blocks_of(&bytes))
            .ok()?;
        CONVERTED_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(blocks)
    }

    /// [`CuratedTextures::load`] restricted to the HD folder: `None` when the setting is off or the
    /// folder has no usable file for the stem of `name`.
    pub fn load_hd(&self, name: &str) -> Option<(BlockImage, Source)> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        if !self.hd_on || !self.hd.contains(&stem) {
            return None;
        }
        let blocks = self
            .read_file(&dir.hd_texture(&stem))
            .map_err(|e| e.to_string())
            .and_then(|bytes| blocks_of(&bytes))
            .ok()?;
        HD_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some((blocks, Source::Hd))
    }

    /// The file that serves `name` and the folder it is in: the HD copy first when the setting
    /// is on, then the converted one. `None` when neither folder has the stem.
    pub fn path_of(&self, name: &str) -> Option<(std::path::PathBuf, Source)> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        let attempts = [
            (self.hd_on && self.hd.contains(&stem), Source::Hd),
            (self.converted.contains(&stem), Source::Converted),
        ];
        attempts
            .into_iter()
            .find(|(present, _)| *present)
            .map(|(_, source)| match source {
                Source::Hd => (dir.hd_texture(&stem), Source::Hd),
                Source::Converted => (dir.converted_texture(&stem), Source::Converted),
            })
    }

    /// The HD counter, for a read that went through [`CuratedTextures::path_of`].
    pub fn count_hd() {
        HD_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// The converted counter, for a read that went through [`CuratedTextures::path_of`] and
    /// resolved to the `textures/` tier.
    pub fn count_converted() {
        CONVERTED_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// The raw counter, for a read that found no usable curated copy and fell back to the
    /// install's own file.
    pub fn count_raw() {
        RAW_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// The shape of the file that serves `name` (the HD copy first when the setting is on, then
    /// the converted one), read off its header: no level is inflated. `None` when neither
    /// folder has the stem or the file is unusable.
    pub fn shape(&self, name: &str) -> Option<(sf_image::PixelFormat, u32, u32)> {
        self.shape_alpha(name)
            .map(|(format, width, height, _)| (format, width, height))
    }

    /// [`CuratedTextures::shape`] with the alpha class the file's key/value data declares (a
    /// streamed texture's verdicts are exact for a converted file; PERF-01-RAM).
    pub fn shape_alpha(
        &self,
        name: &str,
    ) -> Option<(sf_image::PixelFormat, u32, u32, sf_image::ktx2::AlphaClass)> {
        let (path, _) = self.path_of(name)?;
        let bytes = self.read_head(&path).ok()?;
        sf_image::probe_ktx2_shape_alpha(&bytes).ok()
    }

    /// [`CuratedTextures::shape`] restricted to the HD folder (a terrain tile's upscale).
    pub fn hd_shape(&self, name: &str) -> Option<(sf_image::PixelFormat, u32, u32)> {
        self.hd_shape_alpha(name)
            .map(|(format, width, height, _)| (format, width, height))
    }

    /// [`CuratedTextures::shape_alpha`] (`hd_only`: [`CuratedTextures::hd_shape_alpha`]) with
    /// the file's `OFVerdicts` key, all from one read of the file.
    pub fn shape_key(&self, name: &str, hd_only: bool) -> Option<ShapeKey> {
        let path = if hd_only {
            let stem = texture_stem(name);
            if !self.hd_on || !self.hd.contains(&stem) {
                return None;
            }
            self.dir.as_ref()?.hd_texture(&stem)
        } else {
            self.path_of(name)?.0
        };
        let bytes = self.read_head(&path).ok()?;
        let (format, width, height, alpha) = sf_image::probe_ktx2_shape_alpha(&bytes).ok()?;
        Some(ShapeKey {
            format,
            width,
            height,
            alpha,
            verdicts: sf_image::ktx2::verdicts_of(&bytes),
        })
    }

    /// [`CuratedTextures::hd_shape`] with the alpha class the file declares.
    pub fn hd_shape_alpha(
        &self,
        name: &str,
    ) -> Option<(sf_image::PixelFormat, u32, u32, sf_image::ktx2::AlphaClass)> {
        let dir = self.dir.as_ref()?;
        let stem = texture_stem(name);
        if !self.hd_on || !self.hd.contains(&stem) {
            return None;
        }
        let bytes = self.read_head(&dir.hd_texture(&stem)).ok()?;
        sf_image::probe_ktx2_shape_alpha(&bytes).ok()
    }
}

/// How much of a curated KTX2 file [`CuratedTextures::read_head`] asks for: its header, level
/// index and key/value block take a few hundred bytes.
const HEAD_BYTES: usize = 4096;

/// Whether `head` holds the whole of a KTX2 file's key/value block.
fn holds_ktx2_keys(head: &[u8]) -> bool {
    let word = |at: usize| {
        head.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(|b| u32::from_le_bytes(b) as usize)
    };
    match (Ktx2Image::is_ktx2(head), word(56), word(60)) {
        (true, Some(at), Some(len)) => at.checked_add(len).is_some_and(|end| end <= head.len()),
        _ => false,
    }
}

/// What a curated file's header and keys say ([`CuratedTextures::shape_key`]).
pub struct ShapeKey {
    pub format: sf_image::PixelFormat,
    pub width: u32,
    pub height: u32,
    pub alpha: sf_image::ktx2::AlphaClass,
    pub verdicts: Option<sf_image::TexelVerdicts>,
}

/// A curated KTX2 file's bytes as the GPU's blocks (the zstd levels inflated, the levels
/// sliced). The parse is the same for a read made here and one made ahead of the build, so a
/// prefetched texture is the texture the build would have read.
pub fn blocks_of(bytes: &[u8]) -> Result<BlockImage, String> {
    let image = Ktx2Image::parse(bytes).map_err(|e| e.to_string())?;
    let blocks = image.into_block_image();
    if blocks.levels.is_empty() {
        return Err("no mip surface".to_string());
    }
    Ok(blocks)
}

/// [`blocks_of`] for a consumer that reads only mip 0 (the effect layers, the CPU decodes): the
/// levels below it are not inflated (PERF-01-RAM).
pub fn blocks_of_mip0(bytes: &[u8]) -> Result<BlockImage, String> {
    let image = Ktx2Image::parse_mip0(bytes).map_err(|e| e.to_string())?;
    let blocks = image.into_block_image();
    if blocks.levels.is_empty() {
        return Err("no mip surface".to_string());
    }
    Ok(blocks)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sf_image::ktx2::{full_level_count, level_side, AlphaClass, Ktx2Format};

    fn write_ktx2_keyed(path: &std::path::Path, verdicts: Option<(bool, bool)>) {
        write_ktx2(path, 1);
        let mut image = Ktx2Image::parse(&std::fs::read(path).unwrap()).unwrap();
        image.verdicts = verdicts;
        std::fs::write(path, image.write(1).unwrap()).unwrap();
    }

    fn write_ktx2(path: &std::path::Path, fill: u8) {
        let (w, h) = (8, 8);
        let levels = (0..full_level_count(w, h))
            .map(|i| {
                let n = Ktx2Format::Bc7Srgb
                    .level_bytes(level_side(w, i), level_side(h, i))
                    .unwrap_or(0);
                vec![fill; n]
            })
            .collect();
        let image = Ktx2Image {
            format: Ktx2Format::Bc7Srgb,
            width: w,
            height: h,
            levels,
            alpha: AlphaClass::Opaque,
            verdicts: None,
        };
        std::fs::write(path, image.write(1).unwrap()).unwrap();
    }

    // The fixture writes one level per file, so `levels[0]` and its first byte are what it asserts.
    #[allow(clippy::indexing_slicing)]
    #[test]
    fn hd_wins_only_when_the_setting_is_on_and_a_miss_is_silent() {
        let root = std::env::temp_dir().join(format!("of-curated-{}", std::process::id()));
        let gd = GamedataDir::at(&root);
        std::fs::create_dir_all(gd.textures_dir()).unwrap();
        std::fs::create_dir_all(gd.textures_hd_dir()).unwrap();
        write_ktx2(&gd.converted_texture("grass"), 1);
        write_ktx2(&gd.hd_texture("grass"), 2);
        write_ktx2(&gd.converted_texture("rock"), 3);
        std::fs::write(gd.converted_texture("broken"), b"not a ktx2").unwrap();

        let mut lookup = CuratedTextures::at(Some(gd));
        assert!(lookup.is_active());
        let (blocks, source) = lookup.load("texture/Grass.dds").unwrap();
        assert_eq!(source, Source::Converted);
        assert_eq!(blocks.levels[0].data[0], 1);
        lookup.set_hd(true);
        let (blocks, source) = lookup.load("grass.tga").unwrap();
        assert_eq!(source, Source::Hd);
        assert_eq!(blocks.levels[0].data[0], 2);
        assert_eq!(lookup.load("rock").unwrap().1, Source::Converted);
        assert!(lookup.load("broken").is_none(), "a damaged file falls back");
        assert!(lookup.load("absent").is_none());
        assert!(CuratedTextures::at(None).load("grass").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ASSETS-02-6: the verdict an HD copy takes from its shipped picture is the converted
    /// copy's own key.
    #[test]
    fn the_converted_copy_says_whether_the_shipped_picture_is_a_black_sheet() {
        let root = std::env::temp_dir().join(format!("of-curated-sheet-{}", std::process::id()));
        let gd = GamedataDir::at(&root);
        std::fs::create_dir_all(gd.textures_dir()).unwrap();
        std::fs::create_dir_all(gd.textures_hd_dir()).unwrap();
        assert_eq!(
            CuratedTextures::at(Some(gd.clone())).converted_black_sheet("thorn"),
            None,
            "no converted tier: the caller judges the shipped file"
        );
        write_ktx2_keyed(&gd.converted_texture("thorn"), Some((true, false)));
        write_ktx2_keyed(&gd.converted_texture("leaf"), Some((false, false)));
        let lookup = CuratedTextures::at(Some(gd));
        assert_eq!(lookup.converted_black_sheet("thorn.dds"), Some(true));
        assert_eq!(lookup.converted_black_sheet("leaf"), Some(false));
        assert_eq!(lookup.converted_black_sheet("opaque"), Some(false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hd_only_lookup_serves_a_terrain_tile_stem_and_never_the_converted_tier() {
        let root = std::env::temp_dir().join(format!("of-curated-hd-{}", std::process::id()));
        let gd = GamedataDir::at(&root);
        std::fs::create_dir_all(gd.textures_dir()).unwrap();
        std::fs::create_dir_all(gd.textures_hd_dir()).unwrap();
        write_ktx2(&gd.hd_texture("landscape_island_002_grass_l8"), 2);
        write_ktx2(&gd.converted_texture("rock_l8"), 3);
        let mut lookup = CuratedTextures::at(Some(gd));
        assert!(
            lookup
                .load_hd("landscape_island_002_grass_l8.tga")
                .is_none(),
            "setting off"
        );
        lookup.set_hd(true);
        let (_, source) = lookup.load_hd("landscape_island_002_grass_l8.tga").unwrap();
        assert_eq!(source, Source::Hd);
        assert!(
            lookup.load_hd("rock_l8.tga").is_none(),
            "converted tier excluded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
