// SPDX-License-Identifier: GPL-3.0-or-later
//! Which entries of the install's **base pack** a converted twin serves, so the setup can leave
//! them out (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-9).
//!
//! The base pack (`base.ofpak`) mirrors the original's mounted tree: `texture/...`, `sound/...`,
//! `mesh/...`, `script/...` (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-7). Most of the
//! texture and MP3 entries are **shadowed** by a file the conversions wrote: the curated textures
//! (`textures/<stem>.ktx2`) win for every reader that goes through the curated lookup, and the
//! `.opus` twin (`audio/sound/<name>.opus`) wins for every cue (`sf-audio/src/cues.rs`,
//! `opus_twin`). Those entries need not be stored.
//!
//! # The exceptions, derived from the readers
//!
//! Some readers open the **install's own file** and never the curated copy, so an entry they name
//! must stay even when a converted twin exists:
//!
//! * [`DIRECT_TEXTURE_CLASSES`] - the UI's skins and font sheets (`sf-ui`'s `AssetLoader` over
//!   `InstallArt`, `apps/openforce/src/shell/ui_art.rs`), the editor's art, the effect atlas
//!   (`sf-render/src/effects/draw.rs`, `Art::decoded_texture`), the sky/water/lake art
//!   (`sf-render/src/water.rs`, the `NORMAL_TEXTURES` / `SKY_*` / `LAVA_TEXTURE` constants), and
//!   the minimap's ground colours (`apps/openforce/src/ingame/minimap.rs`, `landscape_texture` ->
//!   `decoded_texture_at`).
//! * [`Converted::atlas`] - the material bitmaps of the meshes the effect atlas loads. The atlas
//!   decodes its meshes' material bitmaps through `Art::decoded_texture`, and an effect can name
//!   **any** mesh (the read audit of `reads_session19` found it loading building, figure and
//!   world-item meshes), so a texture named by one of those material blocks is read from the
//!   install. The caller passes the effect library's own mesh set (`EffectLibrary::meshes_of`);
//!   without it, the bitmaps of every `mesh/*.msb`/`.msh` stay. `Art::decoded_texture` also
//!   falls back to a stem's shipped mip levels (`<stem>_l<n>`), so a material named
//!   `playerdecal` keeps `texture/playerdecal_l7.tga`.
//! * `texture/terrain/*` - the ground tier probes a level's **name**, and two readers open the
//!   bytes of the level that exists: the shipped tier (`Art::terrain_texture_in_tier` with
//!   `hd == false`, `crates/sf-render/src/live.rs`, `terrain_image`) and the minimap's ground
//!   colours (`decoded_texture_at`). Kept whole; there is no name-only entry.
//! * every `.wav` (the audio converter writes nothing for a WAV, `audio_convert.rs`) and every
//!   `.mp3` without an `.opus` twin (stereo non-music tracks, `dummy`, `s0`/`s1`). A speech clip
//!   with a twin goes like any other MP3: the face lip-sync reads the clip's `.opus` twin when the
//!   MP3 is absent and finds its converted `.lip` track by the clip's bank and tag
//!   (`apps/openforce/src/play/face.rs`, `face_speak`; `sf_face::library::FaceLibrary::track`).
//!
//! Everything else in the families the base pack holds - meshes, animations, skinning, figure
//! templates, objects, scripts, cursors, data - has no converted form and is kept.
//!
//! # The row choices
//!
//! The answer is read off the install **as it stands**: the `textures.ofpak` and `audio.ofpak`
//! that are there. A run that changes a row (Audio from Convert to Copy, so no `audio.ofpak`) or
//! a player who deletes one plans the full base again, and the setup rewrites the pack from the
//! original install. Nothing is baked into a manifest.

use std::collections::BTreeSet;
use std::path::Path;

use sf_pack::Archive;

use crate::gamedata::{base_pack_path, GamedataDir};
use crate::msb::MsbDocument;
use crate::msh::MshDocument;

/// The texture name classes a reader opens from the install's own `texture/` tree (see the module
/// docs for each one's reader).
pub const DIRECT_TEXTURE_CLASSES: [(&str, &str); 7] = [
    (
        "texture/ui_",
        "`sf-ui`'s AssetLoader reads a skin's texture from the install (ui_art.rs, InstallArt)",
    ),
    (
        "texture/font_",
        "the UI font sheets are read from the install (ui_art.rs; the large faces exist only loose)",
    ),
    (
        "texture/editor/",
        "the editor's own art is read from the install",
    ),
    (
        "texture/effect",
        "the effect atlas decodes a bitmap through Art::decoded_texture (effects/draw.rs)",
    ),
    (
        "texture/sky_",
        "the sky/water art decodes its layers through Art::decoded_texture (water.rs, shafts.rs)",
    ),
    (
        "texture/water",
        "the lake's bump frames are water/wm_<nnnn>, decoded directly (water.rs)",
    ),
    (
        "texture/landscape_",
        "the minimap averages landscape_island_*.dds directly (ingame/minimap.rs)",
    ),
];

/// What a name in the base pack should be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No converted twin serves it; the entry keeps its bytes.
    Keep(&'static str),
    /// A converted twin serves every reader; the entry can leave the pack.
    Drop(&'static str),
}

impl Verdict {
    /// Whether the entry keeps its bytes.
    pub fn keep(self) -> bool {
        matches!(self, Verdict::Keep(_))
    }

    /// Why, for the log and the report.
    pub fn reason(self) -> &'static str {
        match self {
            Verdict::Keep(reason) | Verdict::Drop(reason) => reason,
        }
    }
}

/// The converted forms an install holds, read from its own packs and loose folders.
#[derive(Clone, Debug, Default)]
pub struct Converted {
    /// The flat stems of `textures/<stem>.ktx2` (the curated lookup's key).
    textures: BTreeSet<String>,
    /// The keys below `sound/` that have an `.opus` twin in `audio.ofpak`.
    opus: BTreeSet<String>,
    /// The material bitmaps of the install's meshes (the effect atlas reads them directly).
    atlas: BTreeSet<String>,
}

impl Converted {
    /// How many converted texture stems were found.
    pub fn textures(&self) -> usize {
        self.textures.len()
    }

    /// How many `sound/...opus` keys `audio.ofpak` holds.
    pub fn opus(&self) -> usize {
        self.opus.len()
    }

    /// How many effect-mesh bitmap stems were found.
    pub fn atlas(&self) -> usize {
        self.atlas.len()
    }

    /// Whether `stem` has a converted texture.
    pub fn has_texture(&self, stem: &str) -> bool {
        self.textures.contains(&stem.to_ascii_lowercase())
    }

    /// Whether a `sound/...opus` key exists for the MP3 `name`.
    pub fn has_opus_twin(&self, name: &str) -> bool {
        opus_twin(name).is_some_and(|twin| self.opus.contains(&twin))
    }

    /// Whether a mesh the effect atlas loads names `stem` in a material block. `Art::decoded_texture`
    /// also falls back to the stem's shipped mip levels (`<stem>_l<n>`), so a material named
    /// `playerdecal` reads `texture/playerdecal_l7.tga`.
    pub fn named_by_effect_mesh(&self, stem: &str) -> bool {
        let stem = stem.to_ascii_lowercase();
        if self.atlas.contains(&stem) {
            return true;
        }
        match stem.rsplit_once("_l") {
            Some((base, level))
                if !base.is_empty() && level.chars().all(|c| c.is_ascii_digit()) =>
            {
                self.atlas.contains(base)
            }
            _ => false,
        }
    }

    /// Add a texture stem (a test seam and the loose-folder walk).
    pub fn add_texture(&mut self, stem: &str) {
        self.textures.insert(stem.to_ascii_lowercase());
    }

    /// Add a `sound/...opus` key.
    pub fn add_opus(&mut self, key: &str) {
        self.opus.insert(key.to_ascii_lowercase());
    }

    /// Add an effect-mesh bitmap stem.
    pub fn add_atlas(&mut self, stem: &str) {
        self.atlas.insert(stem.to_ascii_lowercase());
    }
}

/// The `.opus` twin of a `sound/x.mp3` name, `None` for any other extension.
pub fn opus_twin(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".mp3")?;
    Some(format!("{stem}.opus"))
}

/// The lookup stem of a texture name: the file name, lower case, without its extension
/// (`sf_assets::curated_textures::texture_stem`).
pub fn texture_stem(name: &str) -> String {
    crate::curated_textures::texture_stem(name)
}

/// Whether `name` is one of the texture classes a reader opens from the install itself.
pub fn direct_texture(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    DIRECT_TEXTURE_CLASSES
        .iter()
        .find(|(prefix, _)| lower.starts_with(prefix))
        .map(|(_, why)| *why)
}

/// What should happen to the base-pack entry `name`.
pub fn verdict(name: &str, converted: &Converted) -> Verdict {
    let lower = name.to_ascii_lowercase().replace('\\', "/");
    if lower.starts_with("texture/") {
        if lower.starts_with("texture/terrain/") {
            return Verdict::Keep(
                "a terrain level's bytes: the shipped ground tier decodes it and the minimap \
                 averages it (both read the install file)",
            );
        }
        if let Some(why) = direct_texture(&lower) {
            return Verdict::Keep(why);
        }
        if converted.named_by_effect_mesh(&texture_stem(&lower)) {
            return Verdict::Keep(
                "an effect mesh's material bitmap, decoded through Art::decoded_texture",
            );
        }
        if converted.has_texture(&texture_stem(&lower)) {
            return Verdict::Drop(
                "textures/<stem>.ktx2 serves every curated-lookup reader (hd_textures on and off)",
            );
        }
        return Verdict::Keep(
            "no converted twin: with hd_textures off the install file is the only copy",
        );
    }
    if lower.starts_with("sound/") {
        if lower.ends_with(".mp3") && converted.has_opus_twin(&lower) {
            return Verdict::Drop(
                "audio.ofpak holds the .opus twin every reader tries first (cues::opus_twin, \
                 face_speak), and a speech clip's lip track is keyed by its bank and tag",
            );
        }
        return Verdict::Keep("a .wav or a twinless .mp3 is the only form a cue can play");
    }
    Verdict::Keep("read by name from the pack; an original asset with no converted form")
}

/// Read the converted forms of the install at `root`: its `textures.ofpak` and `audio.ofpak`
/// (and the loose folders a run may not have packed yet), and the material bitmaps of the meshes
/// the effect atlas loads.
///
/// `atlas_meshes` is the set of mesh names the effect library draws (`EffectLibrary::meshes_of`
/// over every object, `sf-render/src/effects/draw.rs`; the caller derives it from the install's
/// own effect scripts). `None` - the library could not be built, or a test - keeps the bitmaps of
/// **every** mesh in the base pack, the safe superset.
///
/// A missing pack is not an error: it means the row produced no converted form, and every entry
/// that pack would have served is kept.
pub fn converted(root: &Path, atlas_meshes: Option<&BTreeSet<String>>) -> Converted {
    let mut converted = Converted::default();
    for name in names_of(root, "textures") {
        if let Some(stem) = name
            .strip_prefix("textures/")
            .filter(|rest| !rest.contains('/'))
            .and_then(|rest| rest.strip_suffix(".ktx2"))
        {
            converted.add_texture(stem);
        }
    }
    for name in names_of(root, "audio") {
        // The audio pack's entries are `audio/sound/<path>.opus`: the folder's name is cut off
        // when it is mounted, so the key a cue resolves is `sound/<path>.opus`.
        if let Some(rest) = name.strip_prefix("audio/") {
            if rest.ends_with(".opus") {
                converted.add_opus(rest);
            }
        }
    }
    if let Ok(archive) = Archive::open(base_pack_path(root)) {
        // The effect atlas loads `mesh/<name>.msb` (or `.msh`) for every mesh an effect element
        // names and decodes each material bitmap through `Art::decoded_texture`
        // (`sf-render/src/effects/draw.rs`, `EffectArt::load`/`load_mesh`). An effect can name any
        // mesh - the read audit of `reads_session19` found it loading `mesh/building_elf_lantern`,
        // `mesh/figure_animal_fish2` and `mesh/worlditem_...` - so those meshes' bitmaps stay.
        // Without the library's set, every mesh's bitmaps stay.
        for entry in archive.entries() {
            let name = entry.name.as_str();
            let Some(rest) = name.strip_prefix("mesh/") else {
                continue;
            };
            let stem = rest
                .strip_suffix(".msb")
                .or_else(|| rest.strip_suffix(".msh"))
                .unwrap_or(rest);
            if let Some(meshes) = atlas_meshes {
                if !meshes.contains(stem) && !meshes.contains(rest) {
                    continue;
                }
            }
            let Ok(bytes) = archive.read_entry(entry) else {
                continue;
            };
            for stem in mesh_bitmaps(name, &bytes) {
                converted.add_atlas(&stem);
            }
        }
    }
    converted
}

/// The entry names under `folder/` of `<root>/<folder>.ofpak` and of the loose `<root>/<folder>`,
/// lower case. The loose folder is walked because a run can have written a file whose pack is
/// not sealed yet.
fn names_of(root: &Path, folder: &str) -> Vec<String> {
    use std::collections::BTreeSet;
    let mut out: BTreeSet<String> = BTreeSet::new();
    let prefix = format!("{folder}/");
    if let Ok(archive) = Archive::open(GamedataDir::at(root).folder_pack_path(folder)) {
        for entry in archive.entries() {
            if entry.name.starts_with(&prefix) {
                out.insert(entry.name.to_ascii_lowercase());
            }
        }
    }
    let dir = root.join(folder);
    let mut files = Vec::new();
    walk(&dir, &mut files);
    for path in files {
        if let Ok(rel) = path.strip_prefix(root) {
            out.insert(
                rel.to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase(),
            );
        }
    }
    out.into_iter().collect()
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// The texture stems a mesh's material blocks name, by the mesh's own format: `.msb` material
/// blocks and `.msh` `[Material]` bitmaps. Text that does not parse as its format yields nothing
/// (the name is still kept by its class, if it has one).
pub fn mesh_bitmaps(name: &str, bytes: &[u8]) -> Vec<String> {
    let lower = name.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    if lower.ends_with(".msb") {
        if let Ok(doc) = MsbDocument::parse(bytes) {
            for submesh in &doc.submeshes {
                if let Some(bitmap) = submesh.material_texture_name() {
                    out.push(texture_stem(&bitmap));
                }
            }
        }
    } else if lower.ends_with(".msh") {
        if let Ok(doc) = MshDocument::parse(bytes) {
            for material in doc.materials() {
                for map in material.maps {
                    if let Some(bitmap) = map.bitmap {
                        out.push(texture_stem(&bitmap));
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn converted_with(textures: &[&str], opus: &[&str]) -> Converted {
        let mut converted = Converted::default();
        for stem in textures {
            converted.add_texture(stem);
        }
        for key in opus {
            converted.add_opus(key);
        }
        converted
    }

    #[test]
    fn a_converted_texture_shadows_its_install_file_and_a_twinless_one_stays() {
        let converted = converted_with(&["grass", "waternormal"], &[]);
        assert_eq!(
            verdict("texture/grass.dds", &converted),
            Verdict::Drop(
                "textures/<stem>.ktx2 serves every curated-lookup reader (hd_textures on and off)"
            )
        );
        // The stem drops the folder: texture/terrain/grass_l8 is its own stem and is kept.
        assert!(verdict("texture/terrain/grass_l8.tga", &converted).keep());
        // No converted twin: with hd_textures off the install file is read.
        assert!(verdict("texture/stone.dds", &converted).keep());
        // A direct-read class keeps even a shadowed name.
        assert!(verdict("texture/ui_frame.tga", &converted).keep());
        assert!(verdict("texture/font_fonttable_1024_18px.tga", &converted).keep());
        assert!(verdict("texture/editor/brush.tga", &converted).keep());
        assert!(verdict("texture/effect_flame.tga", &converted).keep());
        assert!(verdict("texture/sky_layer1.dds", &converted).keep());
        assert!(verdict("texture/water/wm_0001.tga", &converted).keep());
        assert!(verdict("texture/waternormal2.dds", &converted).keep());
        assert!(verdict("texture/landscape_island_03_grass.dds", &converted).keep());
    }

    #[test]
    fn an_mp3_with_an_opus_twin_goes_and_every_wav_and_twinless_mp3_stays() {
        let converted = converted_with(
            &[],
            &[
                "sound/music/town.opus",
                "sound/speech/a_01.opus",
                "sound/speech/male/a_01.opus",
            ],
        );
        assert_eq!(
            verdict("sound/music/town.mp3", &converted),
            Verdict::Drop(
                "audio.ofpak holds the .opus twin every reader tries first (cues::opus_twin, \
                 face_speak), and a speech clip's lip track is keyed by its bank and tag"
            )
        );
        // A speech clip with a twin goes as well: the face reads the twin and finds the lip track
        // by the clip's bank and tag (face_speak, FaceLibrary::track).
        assert_eq!(
            verdict("sound/speech/a_01.mp3", &converted),
            verdict("sound/music/town.mp3", &converted)
        );
        assert!(!verdict("sound/speech/male/a_01.mp3", &converted).keep());
        // A twinless speech clip stays.
        assert!(verdict("sound/speech/a_02.mp3", &converted).keep());
        assert!(verdict("sound/speech/a_01.wav", &converted).keep());
        assert!(verdict("sound/music/stereo.mp3", &converted).keep());
    }

    #[test]
    fn every_other_family_is_kept() {
        let converted = converted_with(&["figure"], &["sound/x.opus"]);
        for name in [
            "mesh/figure_elf_ranger.msb",
            "animation/figure_elf_ranger_bow.bob",
            "skinning/b20/figure_elf_ranger.bsi",
            "figure_template/figure_elf_ranger.des",
            "object/orc_tent.lua",
            "script/sndtracks.lua",
            "cursor/arrow.tga",
            "data/camera.des",
            "pack-info.json",
        ] {
            assert!(verdict(name, &converted).keep(), "{name} must stay");
        }
    }

    #[test]
    fn an_effect_mesh_bitmap_outside_the_classes_is_kept() {
        let mut converted = converted_with(&["special_puff"], &[]);
        converted.add_atlas("special_puff");
        assert!(verdict("texture/special_puff.dds", &converted).keep());
        // The material's shipped level: `decoded_texture` falls back to `<stem>_l<n>`.
        converted.add_atlas("playerdecal");
        assert!(verdict("texture/playerdecal_l7.tga", &converted).keep());
        // Without the atlas rule the same names would go: the classes do not cover them.
        let plain = converted_with(&["special_puff", "playerdecal_l7"], &[]);
        assert!(!verdict("texture/special_puff.dds", &plain).keep());
        assert!(!verdict("texture/playerdecal_l7.tga", &plain).keep());
    }

    #[test]
    fn the_converted_forms_are_read_from_the_packs_and_the_loose_folders() {
        use sf_pack::{EntryInput, PackWriter};
        let root = std::env::temp_dir().join(format!("of-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("textures")).unwrap();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("textures/grass.ktx2", b"ktx2".repeat(20)));
        std::fs::write(root.join("textures.ofpak"), writer.finish().unwrap()).unwrap();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new(
            "audio/sound/music/town.opus",
            b"opus".repeat(20),
        ));
        std::fs::write(root.join("audio.ofpak"), writer.finish().unwrap()).unwrap();
        // A loose output the pack stage has not sealed yet counts as well.
        std::fs::write(root.join("textures/loose.ktx2"), b"ktx2").unwrap();

        let converted = converted(root.as_path(), None);
        assert_eq!(converted.textures(), 2);
        assert_eq!(converted.opus(), 1);
        assert!(!verdict("texture/grass.dds", &converted).keep());
        assert!(!verdict("texture/loose.dds", &converted).keep());
        assert!(!verdict("sound/music/town.mp3", &converted).keep());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_effect_meshs_material_bitmap_is_read_off_the_mesh() {
        use crate::msb::{MsbDocument, SubMesh};
        let mut block = vec![0u8; 206];
        if let Some(first) = block.get_mut(0..2) {
            first.copy_from_slice(&[0, 2]);
        }
        let name = b"special_puff";
        if let Some(slot) = block.get_mut(18..18 + name.len()) {
            slot.copy_from_slice(name);
        }
        let doc = MsbDocument {
            submeshes: vec![SubMesh {
                vertices: Vec::new(),
                triangles: Vec::new(),
                material_raw: block,
            }],
            bounding_box: ([0.0; 3], [0.0; 3]),
        };
        // The writer and the reader agree, so the block's own name comes back.
        let bytes = doc.write();
        assert_eq!(
            mesh_bitmaps("mesh/effect_puff.msb", &bytes),
            vec!["special_puff"]
        );
        assert!(mesh_bitmaps("mesh/effect_puff.msh", b"not a mesh").is_empty());
    }
}
