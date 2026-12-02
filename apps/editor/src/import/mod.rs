// SPDX-License-Identifier: GPL-3.0-or-later
//! The import manager (`docs/EDITOR-PLAN.md` §4.6): bring a texture, a sound or a model into a
//! mod.
//!
//! A modder points the editor at a file (PNG, DDS or TGA for a texture; WAV, MP3 or AAC for a
//! sound; a glTF 2.0 binary `.glb` for a model). The import checks it, converts a texture to the
//! KTX2 file the curated pipeline writes and a model to the game's own mesh (`model`), copies a
//! sound unchanged, places the result in the mod folder and records where it came from.
//!
//! # Rules this module keeps
//!
//! * **Provenance first.** No file is imported without a licence and an author. They are recorded
//!   in `imports.json` ([`manifest`]) next to the mod, together with the source file's name, its
//!   hash, the target path and the date.
//! * **Nothing outside the mod folder.** A target is `texture/<name>.ktx2`, `sound/<name>.<ext>`,
//!   `skinning/b20/<name>.msb` (with its `.bsi`) or `mesh/<name>.msb` under the mod directory,
//!   plus the images an imported model's materials name (`texture/<stem>.dds`, [`modeltex`]); the
//!   name is the source's file stem reduced to `a-z 0-9 _ -`.
//! * **Re-import replaces.** Importing a source that maps to an existing target overwrites the
//!   file and replaces its record (one record per target path).
//! * **One Save.** Inside the project's mod folder the imported files, their sidecars and the
//!   `imports.json` record wait for the one Save (the staging store, `EDITOR-SHELL-12`): Discard
//!   takes a batch back and nothing half-imported stays in the mod (B6).
//! * **Nothing is removed without the record.** [`remove_import`] takes a target's file, its
//!   sidecar and its record together, so the manifest always names what the mod holds.
//! * **No panics on input.** A bad file, a bad size or a missing field is an [`Error`].
//! * **Bounded.** A source over [`MAX_SOURCE_BYTES`] is refused before it is read.

// The panel is wired into `app.rs` (Section::Import); the crate's helpers are complete and some
// are only reached from tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub mod audio;
pub mod manifest;
pub mod model;
pub mod modeltex;
pub mod texture;
pub mod view;

use manifest::{ImportManifest, ImportRecord};

/// The largest source file the importer reads, in bytes.
pub const MAX_SOURCE_BYTES: u64 = 128 * 1024 * 1024;

/// The longest licence or author text, in bytes.
pub const MAX_FIELD_BYTES: usize = 1024;

/// The longest attribution text, in bytes.
pub const MAX_ATTRIBUTION_BYTES: usize = 4096;

/// The folder (inside the mod) textures go to.
pub const TEXTURE_DIR: &str = "texture";

/// The folder (inside the mod) sounds go to.
pub const SOUND_DIR: &str = "sound";

/// What went wrong importing.
#[derive(Debug)]
pub enum Error {
    /// A file could not be read or written.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file is not a kind the importer takes.
    Unsupported(String),
    /// The file is a known kind but not usable (bad size, undecodable, empty).
    Invalid(String),
    /// A required field is missing or too long.
    Refused(String),
    /// `imports.json` could not be read or is not a manifest.
    Manifest(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Error::Unsupported(m) | Error::Invalid(m) | Error::Refused(m) | Error::Manifest(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for Error {}

/// What an import brings in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A picture, converted to KTX2.
    Texture,
    /// A sound, copied as it is.
    Audio,
    /// A model: a glTF 2.0 binary mesh converted to the game's `.msb` (and its `.bsi` when
    /// skinned).
    Model,
}

impl Kind {
    /// The word shown to the modder and written to the manifest.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Texture => "texture",
            Kind::Audio => "audio",
            Kind::Model => "model",
        }
    }

    /// The reverse of [`Kind::label`].
    pub fn from_label(label: &str) -> Option<Kind> {
        [Kind::Texture, Kind::Audio, Kind::Model]
            .into_iter()
            .find(|k| k.label() == label)
    }
}

/// Which kind a file is, from its bytes (never its extension, which can lie).
///
/// A PNG or DDS signature is a texture; a WAV, MPEG or ADTS signature is audio; a glTF 2.0
/// binary container (`glTF` magic) is a model; TGA has no magic and is a texture only when
/// nothing else matches.
///
/// **A TGA is decided before the audio scan.** The audio scan looks for a run of MPEG frames
/// anywhere in the buffer (`sf_audio::decode::detect`), and a 32-bit TGA's pixel and alpha bytes
/// can carry bytes that chain like frames, so a real texture was offered as an MP3 (EDT-10). A
/// TGA whose header *and* pixel extent both read back (`sf_image::Tga::parse`, stricter than the
/// signature test) is a texture here.
pub fn detect_kind(bytes: &[u8]) -> Option<Kind> {
    let image = sf_image::detect(bytes);
    if matches!(
        image,
        Some(sf_image::ImageFormat::Png) | Some(sf_image::ImageFormat::Dds)
    ) {
        return Some(Kind::Texture);
    }
    if bytes.get(..4) == Some(&b"glTF"[..]) {
        return Some(Kind::Model);
    }
    if matches!(image, Some(sf_image::ImageFormat::Tga)) && sf_image::Tga::parse(bytes).is_ok() {
        return Some(Kind::Texture);
    }
    if sf_audio::decode::detect(bytes) != sf_audio::decode::AudioFormat::Unknown {
        return Some(Kind::Audio);
    }
    if image.is_some() {
        return Some(Kind::Texture);
    }
    None
}

/// [`detect_kind`] for a source whose file name is known: an extension that names an image
/// settles a tie the loose audio scan could otherwise win. `.tga` is the one image kind with no
/// magic; a TGA whose header reads back but whose strict parse fails (a damaged file) still goes
/// to the texture path, so the importer reports the TGA's own error rather than calling it audio.
pub fn detect_kind_named(name: &str, bytes: &[u8]) -> Option<Kind> {
    let is_tga = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tga"));
    if is_tga && sf_image::tga::looks_like_tga(bytes) {
        return Some(Kind::Texture);
    }
    detect_kind(bytes)
}

/// Who made a file and under what terms it may be used. Required before an import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provenance {
    /// The licence (`CC0`, `CC-BY-4.0`, `own work`, …). Required.
    pub licence: String,
    /// The author. Required.
    pub author: String,
    /// The credit line the mod shows, if the licence asks for one. Optional.
    pub attribution: String,
}

impl Provenance {
    /// Refuse a missing licence or author, and over-long fields.
    pub fn check(&self) -> Result<(), Error> {
        if self.licence.trim().is_empty() {
            return Err(Error::Refused("a licence is required".to_string()));
        }
        if self.author.trim().is_empty() {
            return Err(Error::Refused("an author is required".to_string()));
        }
        if self.licence.len() > MAX_FIELD_BYTES || self.author.len() > MAX_FIELD_BYTES {
            return Err(Error::Refused(format!(
                "licence and author are limited to {MAX_FIELD_BYTES} bytes"
            )));
        }
        if self.attribution.len() > MAX_ATTRIBUTION_BYTES {
            return Err(Error::Refused(format!(
                "the attribution is limited to {MAX_ATTRIBUTION_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

/// A checked and converted file, ready to be placed in the mod.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub kind: Kind,
    /// Where it goes, relative to the mod folder, `/` separated.
    pub target: String,
    /// The bytes to write there.
    pub bytes: Vec<u8>,
    /// A second file the import writes beside the main one: a BC4 or BC5 sidecar of a
    /// grey or normal-map texture, or a skinned model's `.bsi` palette, as `(target, bytes)`.
    /// `None` when the file has none.
    pub sidecar: Option<(String, Vec<u8>)>,
    /// Further files a model's materials name, written beside the mesh: its own textures as
    /// `texture/<stem>.dds`, as `(target, bytes)`. Empty for the other kinds.
    pub textures: Vec<(String, Vec<u8>)>,
    /// One line describing the result (format, size, duration).
    pub summary: String,
    /// Things the modder should know that did not stop the import.
    pub warnings: Vec<String>,
}

/// What one import did.
#[derive(Clone, Debug)]
pub struct ImportReport {
    pub kind: Kind,
    pub source_name: String,
    /// The target, relative to the mod folder.
    pub target: String,
    pub source_bytes: u64,
    /// Bytes written to the target.
    pub bytes: u64,
    /// The sidecar written beside the target, relative to the mod folder, when the class has one.
    pub sidecar: Option<String>,
    /// The model's own textures written beside the mesh (`texture/<stem>.dds`), relative to the
    /// mod folder; empty for the other kinds.
    pub textures: Vec<String>,
    pub summary: String,
    pub warnings: Vec<String>,
    /// Whether an earlier import of the same target was replaced.
    pub replaced: bool,
}

/// The target name for a source: its file stem with every character outside `a-z 0-9 _ -`
/// replaced by `_`, lower-cased, at most 96 bytes.
pub fn target_stem(source_name: &str) -> Result<String, Error> {
    let stem = Path::new(source_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut out: String = stem
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    out.truncate(96);
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        return Err(Error::Invalid(format!(
            "'{source_name}' has no usable file name"
        )));
    }
    Ok(out)
}

/// FNV-1a over the bytes, the hash the curated texture manifest keeps for its sources (the one
/// `sf_assets::bc_encode` defines, shared with `sfkit assets.convert`).
pub use sf_assets::bc_encode::fnv1a64;

/// Read a source file, refusing one over [`MAX_SOURCE_BYTES`] before reading it.
pub fn read_source(path: &Path) -> Result<Vec<u8>, Error> {
    let io = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let meta = std::fs::metadata(path).map_err(io)?;
    if !meta.is_file() {
        return Err(Error::Invalid(format!("{} is not a file", path.display())));
    }
    if meta.len() > MAX_SOURCE_BYTES {
        return Err(Error::Invalid(format!(
            "{} is {} bytes, over the {MAX_SOURCE_BYTES}-byte import limit",
            path.display(),
            meta.len()
        )));
    }
    std::fs::read(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// The file name of a path, as text.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

/// Write `bytes` to `path` as the editor sees it: inside the project's mod folder the write waits
/// for the one Save, so Discard takes it back and the Save writes it once (B6); everywhere else it
/// lands now, through a temporary file beside it so a failed write leaves the old file whole.
pub fn write_staged(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    crate::staged::write(path, bytes).map_err(|message| Error::Io {
        path: path.to_path_buf(),
        source: std::io::Error::other(message),
    })
}

/// What one import runs with.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Force the kind; `None` detects it from the bytes.
    pub kind: Option<Kind>,
    /// A model's skeleton bone names and the file they came from, when one was found
    /// (`model::skeleton_bones`). Ignored for the other kinds.
    pub skeleton: Option<(PathBuf, Vec<String>)>,
}

/// Check, convert and place one file in the mod at `mod_dir`, and record it in `imports.json`.
///
/// `options` forces the kind (else it is detected from the bytes) and names a model's skeleton.
/// `date` is the `YYYY-MM-DD` written to the record ([`manifest::today`] for the real one).
pub fn import_file(
    mod_dir: &Path,
    source: &Path,
    provenance: &Provenance,
    options: &Options,
    date: &str,
) -> Result<ImportReport, Error> {
    provenance.check()?;
    let bytes = read_source(source)?;
    let name = file_name(source);
    let kind = options
        .kind
        .or_else(|| detect_kind_named(&name, &bytes))
        .ok_or_else(|| {
            Error::Unsupported(format!(
            "{name}: neither a texture (PNG, DDS, TGA), a sound (WAV, MP3, AAC, Ogg Vorbis, Opus, \
             FLAC) nor a model (glTF 2.0 binary, .glb)"
        ))
        })?;
    let prepared = match kind {
        Kind::Texture => texture::prepare(&name, &bytes)?,
        Kind::Audio => audio::prepare(&name, &bytes)?,
        Kind::Model => model::prepare(&name, &bytes, options.skeleton.as_ref(), source.parent())?,
    };
    // Load the manifest before touching the mod: a corrupt imports.json stops the import with
    // nothing written.
    let mut manifest = ImportManifest::load(mod_dir)?;
    // The files the record held before this import: a replacement that no longer has one (a
    // colour texture over a grey one, a model whose picture changed) must not leave it behind.
    let old = manifest.find(&prepared.target).cloned();
    let old_sidecar = old.as_ref().and_then(|r| r.sidecar.clone());
    let old_textures = old.as_ref().map(|r| r.textures.clone()).unwrap_or_default();
    let target_path = mod_dir.join(&prepared.target);
    write_staged(&target_path, &prepared.bytes)?;
    let sidecar = match &prepared.sidecar {
        Some((target, bytes)) => {
            write_staged(&mod_dir.join(target), bytes)?;
            Some(target.clone())
        }
        None => None,
    };
    if let Some(old) = old_sidecar {
        if sidecar.as_deref() != Some(old.as_str()) {
            remove_file_if_present(&mod_dir.join(&old))?;
        }
    }
    let mut warnings = prepared.warnings.clone();
    // A model's own textures. The manifest keeps one record per target, so a texture an earlier
    // record listed moves to this one: the newest import owns the file it wrote.
    let mut textures: Vec<String> = Vec::new();
    for (target, bytes) in &prepared.textures {
        write_staged(&mod_dir.join(target), bytes)?;
        match claimed_by_other(&manifest, target, &prepared.target) {
            Some(owner) => {
                let movable = manifest.imports.iter().any(|r| {
                    r.target == owner
                        && r.target != *target
                        && r.sidecar.as_deref() != Some(target.as_str())
                });
                if movable {
                    warnings.push(format!(
                        "{target} was recorded for {owner}; this import now owns it"
                    ));
                    for record in manifest.imports.iter_mut() {
                        if record.target == owner {
                            record.textures.retain(|t| t != target);
                        }
                    }
                    textures.push(target.clone());
                } else {
                    warnings.push(format!(
                        "{target} is {owner}'s own file; it keeps that record"
                    ));
                }
            }
            None => textures.push(target.clone()),
        }
    }
    // The textures this import no longer writes leave with it, unless another record names them.
    for target in old_textures {
        if prepared.textures.iter().any(|(fresh, _)| *fresh == target) {
            continue;
        }
        if claimed_by_other(&manifest, &target, &prepared.target).is_some() {
            continue;
        }
        remove_file_if_present(&mod_dir.join(&target))?;
    }
    let replaced = manifest.record(ImportRecord {
        source_name: name.clone(),
        source_hash: format!("{:016x}", fnv1a64(&bytes)),
        target: prepared.target.clone(),
        kind: kind.label().to_string(),
        licence: provenance.licence.trim().to_string(),
        author: provenance.author.trim().to_string(),
        attribution: provenance.attribution.trim().to_string(),
        date: date.to_string(),
        sidecar: sidecar.clone(),
        textures: textures.clone(),
    })?;
    manifest.save(mod_dir)?;
    Ok(ImportReport {
        kind,
        source_name: name,
        target: prepared.target,
        source_bytes: bytes.len() as u64,
        bytes: prepared.bytes.len() as u64,
        sidecar,
        textures,
        summary: prepared.summary,
        warnings,
        replaced,
    })
}

/// The target of the record that names `target` and is not `own`: as its file, its sidecar or
/// one of its textures. `None` when no other record names it.
fn claimed_by_other(manifest: &ImportManifest, target: &str, own: &str) -> Option<String> {
    manifest
        .imports
        .iter()
        .find(|r| {
            r.target != own
                && (r.target == target
                    || r.sidecar.as_deref() == Some(target)
                    || r.textures.iter().any(|t| t == target))
        })
        .map(|r| r.target.clone())
}

/// Remove an import from the mod: its target file, its sidecar and its own textures (the ones no
/// other record names) and its record in `imports.json`. A target with no record is an error; a
/// file already gone is not.
pub fn remove_import(mod_dir: &Path, target: &str) -> Result<ImportRecord, Error> {
    let mut manifest = ImportManifest::load(mod_dir)?;
    let record = manifest
        .take(target)
        .ok_or_else(|| Error::Invalid(format!("{target} is not in {}", manifest::FILE_NAME)))?;
    remove_file_if_present(&mod_dir.join(&record.target))?;
    if let Some(sidecar) = &record.sidecar {
        remove_file_if_present(&mod_dir.join(sidecar))?;
    }
    for texture in &record.textures {
        if claimed_by_other(&manifest, texture, target).is_some() {
            continue;
        }
        remove_file_if_present(&mod_dir.join(texture))?;
    }
    manifest.save(mod_dir)?;
    Ok(record)
}

/// Delete a file as the editor sees it: inside the project's mod folder the removal waits for the
/// one Save (Discard keeps the file, B6); a file that is not there is not an error.
fn remove_file_if_present(path: &Path) -> Result<(), Error> {
    crate::staged::remove(path).map_err(|message| Error::Io {
        path: path.to_path_buf(),
        source: std::io::Error::other(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sidecar is written beside the texture when the class has one, and not when it has none.
    #[test]
    fn a_grey_import_writes_its_sidecar_and_a_colour_import_writes_none() {
        let root =
            std::env::temp_dir().join(format!("sfedit-import-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&root).unwrap();
        let grey = root.join("mask.png");
        let colour = root.join("tile.png");
        std::fs::write(&grey, texture::tests::solid_png(8, 8, [90, 90, 90, 255])).unwrap();
        std::fs::write(&colour, texture::tests::synthetic_png(4, 4, false)).unwrap();
        let provenance = Provenance {
            licence: "CC0".to_string(),
            author: "tester".to_string(),
            ..Provenance::default()
        };

        let report = import_file(
            &mod_dir,
            &grey,
            &provenance,
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        assert_eq!(report.sidecar.as_deref(), Some("texture/mask.r.ktx2"));
        let side_bytes = std::fs::read(mod_dir.join("texture/mask.r.ktx2")).unwrap();
        let side = sf_image::ktx2::Ktx2Image::parse(&side_bytes).unwrap();
        assert_eq!(side.format, sf_image::ktx2::Ktx2Format::Bc4);
        assert_eq!(
            report.bytes as usize,
            std::fs::read(mod_dir.join("texture/mask.ktx2"))
                .unwrap()
                .len()
        );

        let report = import_file(
            &mod_dir,
            &colour,
            &provenance,
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        assert_eq!(report.sidecar, None);
        assert!(!mod_dir.join("texture/tile.r.ktx2").exists());
        assert!(!mod_dir.join("texture/tile.rg.ktx2").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The record names its sidecar; replacing the texture by a colour one removes the old sidecar;
    /// removing the import deletes the texture and its sidecar and drops both from the manifest.
    #[test]
    fn the_record_names_the_sidecar_and_removal_deletes_both_files() {
        let root =
            std::env::temp_dir().join(format!("sfedit-import-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mod_dir = root.join("mod");
        let grey_dir = root.join("grey");
        let colour_dir = root.join("colour");
        for dir in [&mod_dir, &grey_dir, &colour_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let grey = grey_dir.join("mask.png");
        let colour = colour_dir.join("mask.png");
        std::fs::write(&grey, texture::tests::solid_png(8, 8, [90, 90, 90, 255])).unwrap();
        std::fs::write(&colour, texture::tests::synthetic_png(8, 8, false)).unwrap();
        let provenance = Provenance {
            licence: "CC0".to_string(),
            author: "tester".to_string(),
            ..Provenance::default()
        };
        let main = mod_dir.join("texture/mask.ktx2");
        let side = mod_dir.join("texture/mask.r.ktx2");

        import_file(
            &mod_dir,
            &grey,
            &provenance,
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        let record = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(
            record.find("texture/mask.ktx2").unwrap().sidecar.as_deref(),
            Some("texture/mask.r.ktx2")
        );
        assert!(side.is_file());

        // A colour import over the same target: the sidecar it no longer has is removed.
        import_file(
            &mod_dir,
            &colour,
            &provenance,
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        assert!(
            !side.exists(),
            "the stale sidecar is removed on replacement"
        );
        assert!(main.is_file());
        let record = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(record.find("texture/mask.ktx2").unwrap().sidecar, None);

        // Grey again, then remove: both files and the record go.
        import_file(
            &mod_dir,
            &grey,
            &provenance,
            &Options::default(),
            "2026-11-09",
        )
        .unwrap();
        assert!(side.is_file());
        let removed = remove_import(&mod_dir, "texture/mask.ktx2").unwrap();
        assert_eq!(removed.sidecar.as_deref(), Some("texture/mask.r.ktx2"));
        assert!(!main.exists(), "the texture is removed");
        assert!(!side.exists(), "the sidecar is removed");
        assert!(ImportManifest::load(&mod_dir)
            .unwrap()
            .find("texture/mask.ktx2")
            .is_none());
        assert!(
            remove_import(&mod_dir, "texture/mask.ktx2").is_err(),
            "nothing left to remove"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stems_are_reduced_to_safe_names() {
        assert_eq!(target_stem("My Tree (1).PNG").unwrap(), "my_tree__1");
        assert_eq!(target_stem("dir/a-b_c.wav").unwrap(), "a-b_c");
        assert!(target_stem("....").is_err());
        assert!(target_stem("").is_err());
    }

    #[test]
    fn provenance_requires_licence_and_author() {
        let mut p = Provenance::default();
        assert!(p.check().is_err());
        p.licence = "CC0".to_string();
        assert!(p.check().is_err());
        p.author = "someone".to_string();
        assert!(p.check().is_ok());
        p.attribution = "x".repeat(MAX_ATTRIBUTION_BYTES + 1);
        assert!(p.check().is_err());
    }

    #[test]
    fn kind_labels_round_trip() {
        for k in [Kind::Texture, Kind::Audio, Kind::Model] {
            assert_eq!(Kind::from_label(k.label()), Some(k));
        }
        assert_eq!(Kind::from_label("mesh"), None);
    }

    #[test]
    fn unknown_bytes_have_no_kind() {
        assert_eq!(detect_kind(b"hello world, not a media file"), None);
        assert_eq!(detect_kind(&[]), None);
    }

    #[test]
    fn png_bytes_are_a_texture() {
        let png = texture::tests::synthetic_png(4, 4, false);
        assert_eq!(detect_kind(&png), Some(Kind::Texture));
    }

    /// A 32-bit uncompressed TGA (40 x 40) whose pixel bytes carry two chained MPEG-1 Layer III
    /// frames (128 kbps at 44100 Hz, 417 bytes each): the loose audio scan confirms them, so the
    /// kind must come from the image header (EDT-10).
    fn tga_with_an_mpeg_run() -> Vec<u8> {
        const W: u16 = 40;
        const H: u16 = 40;
        let mut tga = vec![0u8; 18 + usize::from(W) * usize::from(H) * 4];
        tga[2] = 2; // uncompressed true colour
        tga[12..14].copy_from_slice(&W.to_le_bytes());
        tga[14..16].copy_from_slice(&H.to_le_bytes());
        tga[16] = 32; // 32 bits per pixel
                      // The alpha bytes a real 32-bit TGA writes.
        for pixel in tga[18..].as_chunks_mut::<4>().0 {
            pixel[3] = 0xFF;
        }
        // Two MPEG frames, the second exactly one frame length (417 bytes) after the first.
        for at in [20usize, 437] {
            tga[at..at + 4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        }
        tga
    }

    /// A colour-mapped 8-bit TGA (4 x 4, a 256-entry 24-bit palette) whose palette bytes carry the
    /// same two-frame MPEG chain. This build refuses the colour-mapped family, so its strict parse
    /// fails while the loose audio scan confirms the frames - the one case the `.tga` extension
    /// guard settles.
    fn tga_colour_mapped_with_an_mpeg_run() -> Vec<u8> {
        const W: u16 = 4;
        const H: u16 = 4;
        let mut tga = vec![0u8; 18 + 768 + usize::from(W) * usize::from(H)];
        tga[1] = 1; // colour map present
        tga[2] = 1; // colour-mapped image
        tga[5..7].copy_from_slice(&256u16.to_le_bytes()); // colour map length
        tga[7] = 24; // colour map entry size
        tga[12..14].copy_from_slice(&W.to_le_bytes());
        tga[14..16].copy_from_slice(&H.to_le_bytes());
        tga[16] = 8; // index bits
        for at in [20usize, 437] {
            tga[at..at + 4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        }
        tga
    }

    #[test]
    fn a_tga_with_an_mpeg_looking_run_is_a_texture() {
        let tga = tga_with_an_mpeg_run();
        // The run is real: the audio scan on its own calls this an MP3.
        assert_eq!(
            sf_audio::decode::detect(&tga),
            sf_audio::decode::AudioFormat::Mp3
        );
        assert_eq!(detect_kind(&tga), Some(Kind::Texture));
        // The extension guard carries a `.tga` whose strict parse refuses it (a colour-mapped
        // family this build does not decode) to the texture path, so the importer reports the
        // TGA's own refusal instead of calling it audio.
        let colour_mapped = tga_colour_mapped_with_an_mpeg_run();
        assert_eq!(
            sf_audio::decode::detect(&colour_mapped),
            sf_audio::decode::AudioFormat::Mp3
        );
        assert_eq!(detect_kind(&colour_mapped), Some(Kind::Audio));
        assert_eq!(
            detect_kind_named("art.tga", &colour_mapped),
            Some(Kind::Texture)
        );
    }

    /// B6: an import inside the project's mod folder waits for the one Save — the files and the
    /// `imports.json` record — so Discard leaves the mod exactly as it was.
    #[test]
    fn an_import_waits_for_save_and_discard_takes_it_back() {
        let root =
            std::env::temp_dir().join(format!("sfedit-import-staged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let first = root.join("tile.png");
        let second = root.join("tile2.png");
        std::fs::write(&first, texture::tests::synthetic_png(4, 4, false)).unwrap();
        std::fs::write(&second, texture::tests::synthetic_png(8, 8, true)).unwrap();
        let provenance = Provenance {
            licence: "CC0".to_string(),
            author: "tester".to_string(),
            ..Provenance::default()
        };
        crate::staged::set_root(Some(mod_dir.clone()));
        crate::staged::discard();
        let report = import_file(
            &mod_dir,
            &first,
            &provenance,
            &Options::default(),
            "2026-11-29",
        )
        .unwrap();
        let target = mod_dir.join(&report.target);
        assert!(!target.is_file(), "the target waits for Save");
        assert!(
            !mod_dir.join(manifest::FILE_NAME).is_file(),
            "the record waits too"
        );
        // A second import of this session reads the staged record: the Save writes one manifest.
        let again = import_file(
            &mod_dir,
            &first,
            &provenance,
            &Options::default(),
            "2026-11-29",
        )
        .unwrap();
        assert!(again.replaced, "the staged record was found");
        // The Assets hub lists the file before Save (a modder sees what was imported).
        let assets = crate::assets::browse::scan(None, Some(&mod_dir), None);
        assert!(
            assets.iter().any(|asset| asset.name == report.target),
            "the hub lists {:?}",
            report.target
        );
        // Save writes both once; a later import is dropped by Discard.
        crate::staged::flush().unwrap();
        assert!(target.is_file());
        let saved = ImportManifest::load(&mod_dir).unwrap();
        assert!(saved.find(&report.target).is_some());
        let later = import_file(
            &mod_dir,
            &second,
            &provenance,
            &Options::default(),
            "2026-11-29",
        )
        .unwrap();
        crate::staged::discard();
        assert!(
            !mod_dir.join(&later.target).is_file(),
            "Discard takes it back"
        );
        let after = ImportManifest::load(&mod_dir).unwrap();
        assert!(after.find(&later.target).is_none(), "and its record");
        assert!(
            after.find(&report.target).is_some(),
            "the saved record stays"
        );
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
