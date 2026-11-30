// SPDX-License-Identifier: GPL-3.0-or-later
//! Replacing and restoring one UI texture in a mod (`UI-SKINS-05`).
//!
//! A replacement keeps the **same relative path** as the file the engine opens
//! (`texture/ui_cnt16.dds`, `texture/ui_mainmenu0_l8.tga`), because the UI's probe only finds a
//! file at a candidate path and the install's own file wins any tie at a later candidate
//! (`sf_ui::assets::texture_candidates`, `UI-01-03`). It also keeps the **container**: a `.tga`
//! file behind a `.dds` name would be read with the DDS row flip the loader applies by extension
//! (`sf_ui::assets`), so the picture would stand on its head.
//!
//! The picture is decoded through the import path's decoder ([`crate::import::texture::decode`]:
//! PNG, DDS or TGA to RGBA8), so a modder may supply any of the three whatever the shipped file
//! is. A different size is a warning, not a refusal: the UI samples by UV, and a larger or smaller
//! sheet is a legitimate choice.

use std::path::Path;

use sf_image::{DdsWriteFormat, PixelFormat};

use crate::import::{texture::decode, Error};
use crate::uiskin::inventory::SkinTexture;

/// What a replacement did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceReport {
    /// The path inside the mod, the same one the shipped file has.
    pub target: String,
    /// The new picture's size.
    pub width: u32,
    pub height: u32,
    /// The shipped file's size and format, when it could be read.
    pub original: Option<(u32, u32)>,
    pub original_format: Option<String>,
    /// Bytes written.
    pub bytes: usize,
    /// What the modder should know that did not stop the replacement.
    pub warnings: Vec<String>,
}

/// The format label of a file's pixel layout.
fn format_label(format: &PixelFormat) -> String {
    format.label().to_string()
}

/// Replace `texture`'s file in `mod_dir` with the picture in `source`.
///
/// `shipped` is the install's own copy of the file (its bytes), read before the mod's copy: it
/// gives the size the replacement is compared against.
pub fn replace(
    mod_dir: &Path,
    texture: &SkinTexture,
    shipped: Option<&[u8]>,
    source: &Path,
) -> Result<ReplaceReport, Error> {
    if !is_inside_texture(&texture.path) {
        return Err(Error::Invalid(format!(
            "{} is not a texture/ file of the install",
            texture.path
        )));
    }
    let name = crate::import::file_name(source);
    let bytes = crate::import::read_source(source)?;
    let picture = decode(&name, &bytes)?;
    let encoded = encode_like(&texture.path, &picture.rgba, picture.width, picture.height)?;
    let mut warnings: Vec<String> = Vec::new();
    if !picture.width.is_power_of_two() || !picture.height.is_power_of_two() {
        warnings.push(format!(
            "{}x{} is not a power of two: the UI draws it by UV, so it still fits, but the art it \
             replaced had an even size",
            picture.width, picture.height
        ));
    }
    // The shipped file's shape and layout, for the size warning and the panel's line.
    let (original, original_format) = match shipped.map(sf_image::probe_shape) {
        Some(Ok((format, width, height))) => {
            if (width, height) != (picture.width, picture.height) {
                warnings.push(format!(
                    "the shipped file is {width}x{height}; this picture is {}x{}",
                    picture.width, picture.height
                ));
            }
            (Some((width, height)), Some(format_label(&format)))
        }
        _ => (None, None),
    };
    let written = encoded.len();
    // The replacement waits for the one Save inside the project's mod folder, so Discard takes it
    // back and the mod gets the picture when everything else is written (B5). With no project
    // folder named, the staging store writes it now.
    crate::staged::write(&mod_dir.join(&texture.path), &encoded).map_err(Error::Invalid)?;
    Ok(ReplaceReport {
        target: texture.path.clone(),
        width: picture.width,
        height: picture.height,
        original,
        original_format,
        bytes: written,
        warnings,
    })
}

/// Remove the mod's copy of `texture`: the install's own file is the one the game reads again.
/// The removal waits for the one Save like a replacement does (B5). `false` when the mod held no
/// copy (Restore on an untouched texture).
pub fn restore(mod_dir: &Path, texture: &SkinTexture) -> Result<bool, Error> {
    if !is_inside_texture(&texture.path) {
        return Err(Error::Invalid(format!(
            "{} is not a texture/ file of the install",
            texture.path
        )));
    }
    let path = mod_dir.join(&texture.path);
    if !crate::staged::is_file(&path) {
        return Ok(false);
    }
    crate::staged::remove(&path).map_err(Error::Invalid)?;
    Ok(true)
}

/// Whether a path is a `texture/` file with no folder trick in it: the only place a UI
/// replacement may write.
fn is_inside_texture(path: &str) -> bool {
    path.starts_with("texture/")
        && path.len() > "texture/".len()
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Encode RGBA8 in the container `path` names (`UI-SKINS-05`).
fn encode_like(path: &str, rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, Error> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".tga") {
        return encode_tga(rgba, width, height);
    }
    if lower.ends_with(".dds") {
        // The DDS decoder returns the file's rows as stored and the UI loader flips them into
        // display order (`sf_ui::assets`), so a picture written from display-order rows is stored
        // flipped: the flip cancels on the way back in.
        let stored = flip_rows(rgba, width, height);
        return sf_image::write_dds(&stored, width, height, DdsWriteFormat::Bgra8, true)
            .map_err(|e| Error::Invalid(format!("{path}: {e}")));
    }
    Err(Error::Unsupported(format!(
        "{path}: the UI reads .tga and .dds art; this file is neither"
    )))
}

/// An uncompressed 32-bit true-colour TGA (image type 2, bottom-up rows, 8 alpha bits), the form
/// 2,181 of the corpus's 2,207 `.tga` files use.
fn encode_tga(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, Error> {
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(Error::Invalid(format!(
            "{width}x{height} is larger than a TGA file can describe"
        )));
    };
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if expected != Some(rgba.len()) || width == 0 || height == 0 {
        return Err(Error::Invalid(format!(
            "{width}x{height} does not hold {} bytes of RGBA8",
            rgba.len()
        )));
    }
    let header = sf_image::TgaHeader {
        id_length: 0,
        colour_map_type: 0,
        image_type: 2,
        colour_map_first: 0,
        colour_map_length: 0,
        colour_map_entry_size: 0,
        x_origin: 0,
        y_origin: 0,
        width: w,
        height: h,
        bits_per_pixel: 32,
        // Eight alpha bits, bottom-up: the shipped orientation (UI-01-03).
        descriptor: 8,
    };
    let mut out = Vec::with_capacity(18 + rgba.len());
    out.extend_from_slice(&header.encode());
    let row = (width as usize).saturating_mul(4);
    for source_row in (0..height as usize).rev() {
        let start = source_row.saturating_mul(row);
        let Some(line) = rgba.get(start..start.saturating_add(row)) else {
            return Err(Error::Invalid(
                "the picture is shorter than it declares".into(),
            ));
        };
        for texel in line.as_chunks::<4>().0 {
            out.extend_from_slice(&[texel[2], texel[1], texel[0], texel[3]]);
        }
    }
    Ok(out)
}

/// The rows of an RGBA8 picture in reverse order (and nothing else).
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

    /// The game's read path: `sf_image::decode`, then the row flip the UI loader applies to a
    /// `.dds` (`sf_ui::assets`), then the texture the skin samples.
    fn as_the_game_reads(path: &str, bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let image = sf_image::decode(bytes).expect("decodes");
        let pixels = if path.to_ascii_lowercase().ends_with(".dds") {
            flip_rows(&image.pixels, image.width, image.height)
        } else {
            image.pixels
        };
        (image.width, image.height, pixels)
    }

    fn solid(w: u32, h: u32, texel: [u8; 4]) -> Vec<u8> {
        (0..w * h).flat_map(|_| texel).collect()
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sfedit-uiskin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A `w` x `h` RGBA PNG.
    fn png(w: u32, h: u32, texel: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            let data: Vec<u8> = (0..w * h).flat_map(|_| texel).collect();
            writer.write_image_data(&data).expect("data");
        }
        buf
    }

    #[test]
    fn a_tga_replacement_reads_back_as_the_game_reads_it() {
        let root = temp("tga");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        let texture = SkinTexture {
            stem: "ui_cnt16".into(),
            path: "texture/ui_cnt16.tga".into(),
        };
        // Two rows, each a different colour: a flip would be visible.
        let mut rgba = solid(4, 2, [10, 20, 30, 255]);
        if let Some(row) = rgba.get_mut(0..16) {
            for (i, byte) in row.iter_mut().enumerate() {
                // The top row is red-ish, the bottom row blue-ish.
                *byte = [200, 30, 40, 255][i % 4];
            }
        }
        let source = root.join("new.png");
        std::fs::write(&source, png(4, 2, [10, 20, 30, 255])).expect("write");
        // The shipped file: 8x8, so the size differs and is a warning, not a refusal.
        let shipped = encode_tga(&solid(8, 8, [1, 2, 3, 255]), 8, 8).expect("tga");
        let report = replace(&mod_dir, &texture, Some(&shipped), &source).expect("replaced");
        assert_eq!(report.target, "texture/ui_cnt16.tga");
        assert_eq!((report.width, report.height), (4, 2));
        assert_eq!(report.original, Some((8, 8)));
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(report.warnings[0].contains("8x8"));
        let written = std::fs::read(mod_dir.join("texture/ui_cnt16.tga")).expect("written");
        let (w, h, pixels) = as_the_game_reads("texture/ui_cnt16.tga", &written);
        assert_eq!((w, h), (4, 2));
        assert_eq!(pixels, solid(4, 2, [10, 20, 30, 255]));
        assert_eq!(report.bytes, written.len());
        // Nothing outside the mod folder was touched.
        assert!(!root.join("texture").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dds_replacement_keeps_the_orientation_the_ui_loader_expects() {
        let root = temp("dds");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        let texture = SkinTexture {
            stem: "ui_cnt16".into(),
            path: "texture/ui_cnt16.dds".into(),
        };
        // A gradient down the picture: row 0 is the top and darkest; a wrong flip swaps the ends.
        let (w, h) = (8u32, 8u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let shade = (y * 32) as u8;
            for _ in 0..w {
                rgba.extend_from_slice(&[shade, shade, shade, 255]);
            }
        }
        let source = root.join("new.png");
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            writer.write_image_data(&rgba).expect("data");
        }
        std::fs::write(&source, &buf).expect("write");
        let shipped =
            sf_image::write_dds(&flip_rows(&rgba, w, h), w, h, DdsWriteFormat::Bgra8, false)
                .expect("shipped dds");
        let report = replace(&mod_dir, &texture, Some(&shipped), &source).expect("replaced");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let written = std::fs::read(mod_dir.join("texture/ui_cnt16.dds")).expect("written");
        let (rw, rh, pixels) = as_the_game_reads("texture/ui_cnt16.dds", &written);
        assert_eq!((rw, rh), (w, h));
        assert_eq!(
            pixels, rgba,
            "the picture is upright after the loader's flip"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_removes_only_the_mods_copy() {
        let root = temp("restore");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(mod_dir.join("texture")).expect("texture dir");
        let texture = SkinTexture {
            stem: "ui_cnt16".into(),
            path: "texture/ui_cnt16.dds".into(),
        };
        assert!(!restore(&mod_dir, &texture).expect("nothing to remove"));
        std::fs::write(mod_dir.join(&texture.path), b"copy").expect("write");
        assert!(restore(&mod_dir, &texture).expect("removed"));
        assert!(!mod_dir.join(&texture.path).exists());
        assert!(!restore(&mod_dir, &texture).expect("gone"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_outside_texture_is_refused() {
        let root = temp("outside");
        let texture = SkinTexture {
            stem: "x".into(),
            path: "../evil.tga".into(),
        };
        assert!(restore(&root, &texture).is_err());
        assert!(replace(&root, &texture, None, &root.join("x.png")).is_err());
        assert!(!is_inside_texture("texture/../evil.tga"));
        assert!(!is_inside_texture("mesh/x.tga"));
        assert!(!is_inside_texture("texture/"));
        assert!(is_inside_texture("texture/ui_cnt16.dds"));
    }

    #[test]
    fn an_undecodable_source_is_an_error_and_writes_nothing() {
        let root = temp("junk");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        let texture = SkinTexture {
            stem: "ui_cnt16".into(),
            path: "texture/ui_cnt16.tga".into(),
        };
        let source = root.join("junk.bin");
        std::fs::write(&source, b"nothing to see").expect("write");
        assert!(replace(&mod_dir, &texture, None, &source).is_err());
        assert!(!mod_dir.join(&texture.path).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// B5: a replacement and a restore wait for the one Save inside the project's folder, so
    /// Discard takes both back and the mod's texture changes when everything else is written.
    #[test]
    fn a_replacement_and_a_restore_wait_for_save() {
        let root = temp("staged");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        let texture = SkinTexture {
            stem: "ui_cnt16".into(),
            path: "texture/ui_cnt16.tga".into(),
        };
        let target = mod_dir.join(&texture.path);
        let source = root.join("new.png");
        std::fs::write(&source, png(4, 2, [10, 20, 30, 255])).expect("write");
        crate::staged::set_root(Some(mod_dir.clone()));
        crate::staged::discard();
        replace(&mod_dir, &texture, None, &source).expect("replaced");
        assert!(!target.is_file(), "nothing reaches the mod before Save");
        assert!(crate::staged::is_pending(&target));
        let held = crate::staged::read(&target).expect("staged bytes");
        let (w, h, pixels) = as_the_game_reads("texture/ui_cnt16.tga", &held);
        assert_eq!((w, h), (4, 2));
        assert_eq!(pixels, solid(4, 2, [10, 20, 30, 255]));
        // Save writes it once; Discard would have left the mod untouched.
        assert_eq!(crate::staged::flush().expect("flush"), 1);
        assert!(target.is_file());
        // Restore is held too: the disk keeps the copy until the Save removes it.
        assert!(restore(&mod_dir, &texture).expect("removed"));
        assert!(target.is_file(), "the disk keeps the copy until Save");
        assert!(crate::staged::is_pending(&target));
        crate::staged::flush().expect("flush");
        assert!(!target.is_file());
        assert!(!restore(&mod_dir, &texture).expect("gone"));
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
