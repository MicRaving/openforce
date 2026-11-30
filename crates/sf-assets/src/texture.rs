// SPDX-License-Identifier: GPL-3.0-or-later
//! The texture **name** convention: the `_l<level>` mip suffix.
//!
//! This module is about *names*, not pixels — the decoders live in `sf-image`
//! (`docs/FORMATS.md` §10). It exists because a material block (and a `.msh` `Bitmap`) names a
//! texture **stem**, and the shipped file for that stem is frequently not `<stem>.dds` but
//! `<stem>_l<level>.dds`/`.tga`: the engine's texture cache stores one file per mip level, and
//! the shipped asset set keeps whichever levels the exporter wrote.
//!
//! # The rule, and where it comes from
//!
//! `<level>` is the **mip level**, and a level-`<level>` file is a square texture of
//! `2^<level>` pixels on a side. Measured over the whole `texture\` tree (2,169 `_l<d>` files):
//! `width == height == 2^d` in **2,167** of them, with exactly two shipped exceptions
//! (`landscape_lake_ripples_l7.tga` and `landscape_lake_ripples_bright1_l7.tga` are 256×256,
//! i.e. labelled one level low). The level histogram is `_l1` 2×2 … `_l8` 256×256, `_l9`
//! 512×512, `_l10` 1024×1024.
//!
//! The engine's own loader agrees, and is the second source:
//!
//! * `DSP_Texture::TGA_AppendTextureLevelNameExtension` (RVA `0x5DB060`) writes `_l` followed
//!   by the level's decimal digits and refuses past level 11 with `"illegal texture level"`;
//! * `DSP_Texture::CheckTGA` (RVA `0x5DB430`) asserts `GetWidth() == 2^(level & 31)` and the
//!   same for the height;
//! * `Eng_Render_LightmapTga` (RVA `0x5D4D80`) probes `<name>.tga`, then `<name>.dds`, then
//!   `sprintf(s, "_l%d.tga", i)` for `i` from 12 down to 0, taking the **first that exists** —
//!   i.e. the **highest** level, the largest file, which is the closest to the source texture.
//!
//! The disassembly citations are the `sfreslo` rewrite's (`rewrite/docs/plan/P07_textures_and_bindings.md`
//! §3.6), which is this project's strongest evidence layer (`Rust/AGENTS.md` §2); the level↔size
//! rule is re-measured here against the corpus bytes, so it is load-bearing on its own.
//!
//! # What this is not
//!
//! It is **not** a page, layer, language or animation-frame index — the four candidates this
//! convention was mistaken for. A level is a *resolution*: `ui_splashscreen4_l8.tga` is the
//! 256×256 level of `ui_splashscreen4`, and a material that names `ui_splashscreen4` is naming
//! the same texture, not a different page of it.

/// The engine's highest texture level (`DSP_Texture::TGA_AppendTextureLevelNameExtension`
/// refuses past level 11; the lightmap probe starts at 12). Levels above this are not this
/// convention and are refused rather than guessed.
pub const MAX_TEXTURE_MIP_LEVEL: u32 = 12;

/// The engine's lowest level: `2^0` = a 1×1 texture.
pub const MIN_TEXTURE_MIP_LEVEL: u32 = 0;

/// The most decimal digits a level suffix can have (`_l10`, `_l12`).
pub const MAX_TEXTURE_MIP_LEVEL_DIGITS: usize = 2;

/// The mip level a texture **stem** names, if it ends in `_l<digits>`.
///
/// `"ui_splashscreen4_l8"` → `Some(8)`; `"building_darkelf_arcanum_id1"` → `None`;
/// `"effect_spell_runes_02_l8"` → `Some(8)`; `"foo_l99"` → `None` (past
/// [`MAX_TEXTURE_MIP_LEVEL`], so it is a name that merely looks like one).
///
/// The suffix is only a level when the whole tail is `_l` + 1..=[`MAX_TEXTURE_MIP_LEVEL_DIGITS`]
/// decimal digits: a stem that ends in `_l` with anything else after it is not a level name.
pub fn mip_level_of_stem(stem: &str) -> Option<u32> {
    let (base, digits) = stem.rsplit_once("_l")?;
    if base.is_empty() || digits.is_empty() {
        return None;
    }
    if digits.len() > MAX_TEXTURE_MIP_LEVEL_DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let level = digits.parse::<u32>().ok()?;
    (level <= MAX_TEXTURE_MIP_LEVEL).then_some(level)
}

/// The square dimension a mip level names: `2^level`, or `None` past the engine's cap.
///
/// `mip_level_dimension(8) == Some(256)`; `mip_level_dimension(13) == None`.
pub fn mip_level_dimension(level: u32) -> Option<u32> {
    if level > MAX_TEXTURE_MIP_LEVEL {
        return None;
    }
    Some(1u32 << level)
}

/// The file stem of a texture's level: `stem_with_mip_level("glow", 1) == "glow_l1"`.
///
/// A `level` past the cap still produces a name (the caller is asking for a *string*, not for a
/// claim that the file exists); use [`mip_level_dimension`] to check the level first when the
/// question is whether the name can be a real one.
pub fn stem_with_mip_level(base: &str, level: u32) -> String {
    format!("{base}_l{level}")
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn a_level_suffix_is_read_and_bounded() {
        assert_eq!(mip_level_of_stem("ui_splashscreen4_l8"), Some(8));
        assert_eq!(mip_level_of_stem("effect_spell_runes_02_l8"), Some(8));
        assert_eq!(mip_level_of_stem("font_fonttable_1024_18px_l10"), Some(10));
        assert_eq!(mip_level_of_stem("glow_l0"), Some(0));
        // A stem with no suffix, or with a suffix that is not a level, is not one.
        assert_eq!(mip_level_of_stem("building_darkelf_arcanum_id1"), None);
        assert_eq!(
            mip_level_of_stem("building_darkelf_foodstore_l10 kopie"),
            None
        );
        assert_eq!(mip_level_of_stem("foo_l"), None);
        assert_eq!(mip_level_of_stem("foo_lx"), None);
        assert_eq!(mip_level_of_stem("_l8"), None);
        // Past the engine's cap: a name that merely looks like one.
        assert_eq!(mip_level_of_stem("foo_l13"), None);
        assert_eq!(mip_level_of_stem("foo_l99"), None);
        assert_eq!(mip_level_of_stem("foo_l123"), None);
    }

    #[test]
    fn a_level_names_a_square_dimension() {
        assert_eq!(mip_level_dimension(0), Some(1));
        assert_eq!(mip_level_dimension(1), Some(2));
        assert_eq!(mip_level_dimension(8), Some(256));
        assert_eq!(mip_level_dimension(9), Some(512));
        assert_eq!(mip_level_dimension(10), Some(1024));
        assert_eq!(mip_level_dimension(12), Some(4096));
        // The cap is what keeps the shift from overflowing.
        assert_eq!(mip_level_dimension(13), None);
        assert_eq!(mip_level_dimension(u32::MAX), None);
    }

    #[test]
    fn a_level_stem_round_trips() {
        for level in 0..=MAX_TEXTURE_MIP_LEVEL {
            let stem = stem_with_mip_level("effect_spell_runes_02", level);
            assert_eq!(mip_level_of_stem(&stem), Some(level), "{stem}");
        }
    }
}
