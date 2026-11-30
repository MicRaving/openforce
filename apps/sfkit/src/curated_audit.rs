// SPDX-License-Identifier: GPL-3.0-or-later
//! The curated-folder alpha check (ASSETS-02): flags every curated texture whose source has
//! alpha but whose output lost it, or whose alpha class (the blend rule's input: cut-out,
//! translucent, sheet) differs from its source's.
//!
//! The sources are the install's DDS files (`textures`) and the HD PNGs next to their KTX2
//! (`textures_hd`); the outputs are the KTX2 files, read through their `OFAlpha` class.

use sf_image::ktx2::{AlphaClass, Ktx2Image};
use std::path::Path;

/// One flagged texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub texture: String,
    pub source: AlphaClass,
    pub output: AlphaClass,
}

fn png_rgba(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let px = buf.get(..info.buffer_size())?;
    Some(match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        _ => return Some(vec![0, 0, 0, 255]),
    })
}

/// Whether the output's class lost what the source has: the source draws partial or hole alpha
/// and the output class differs.
fn lost(source: AlphaClass, output: AlphaClass) -> bool {
    match (source, output) {
        (AlphaClass::Opaque, _) => false,
        (_, AlphaClass::Opaque) => true,
        (AlphaClass::Sheet, o) => o != AlphaClass::Sheet,
        _ => false,
    }
}

/// Check every `*.ktx2` of `dir` against `<stem>.png` beside it, or against the install DDS of the
/// same stem under `corpus_texture_dir` when there is no PNG.
pub fn audit_dir(dir: &Path, corpus_texture_dir: Option<&Path>) -> Vec<Finding> {
    let mut out = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ktx2") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // Ground decals always draw alpha-blended whatever their class (RENDER-01-29).
        if stem.ends_with(".r") || stem.ends_with(".rg") || stem.ends_with("_decal") {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(output) = Ktx2Image::parse(&bytes).map(|k| k.alpha) else {
            continue;
        };
        let png = std::fs::read(path.with_extension("png"))
            .ok()
            .and_then(|b| png_rgba(&b));
        // The shipped DDS is the truth when it is there: an upscaler's PNG can lose the alpha
        // class (a cobweb sheet that gains an opaque texel) before the converter sees it.
        let dds_class = corpus_texture_dir
            .and_then(|d| std::fs::read(d.join(format!("{stem}.dds"))).ok())
            .and_then(|dds| sf_image::decode(&dds).ok())
            .filter(|img| img.faces <= 1)
            .map(|img| AlphaClass::of_rgba(&img.pixels));
        let source = match (dds_class, png) {
            (Some(c), _) => c,
            (None, Some(rgba)) => AlphaClass::of_rgba(&rgba),
            (None, None) => continue,
        };
        if lost(source, output) {
            out.push(Finding {
                texture: stem.to_string(),
                source,
                output,
            });
        }
    }
    out.sort_by(|a, b| a.texture.cmp(&b.texture));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn only_a_changed_alpha_class_is_flagged() {
        assert!(!lost(AlphaClass::Opaque, AlphaClass::Opaque));
        assert!(!lost(AlphaClass::Sheet, AlphaClass::Sheet));
        assert!(lost(AlphaClass::Sheet, AlphaClass::Opaque));
        assert!(lost(AlphaClass::CutOut, AlphaClass::Opaque));
        assert!(lost(AlphaClass::Sheet, AlphaClass::Translucent));
        assert!(!lost(AlphaClass::CutOut, AlphaClass::Translucent));
    }

    /// Corpus check: `OPENFORCE_GAMEDATA` (or the shard's own conversion) and
    /// `SPELLFORCE_CORPUS`. The player's per-user cache is never read, and the test skips when
    /// neither names a folder (owner row 2026-11-25: a test routine works in its shard).
    #[test]
    #[ignore = "reads the curated folder"]
    fn curated_folder_keeps_its_alpha() {
        let Some(root) = sf_assets::GamedataDir::resolve_shard().map(|d| d.root().to_path_buf())
        else {
            eprintln!(
                "skipped: no curated game folder ({})",
                sf_assets::SHARD_HINT
            );
            return;
        };
        let corpus = std::env::var("SPELLFORCE_CORPUS")
            .ok()
            .map(|c| Path::new(&c).join("texture"));
        let mut all = Vec::new();
        for sub in ["textures", "textures_hd"] {
            all.extend(audit_dir(&root.join(sub), corpus.as_deref()));
        }
        for f in &all {
            eprintln!(
                "{} source {:?} -> output {:?}",
                f.texture, f.source, f.output
            );
        }
        eprintln!("{} flagged", all.len());
        assert!(all.is_empty());
    }
}
