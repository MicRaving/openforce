// SPDX-License-Identifier: GPL-3.0-or-later
//! Texture import: PNG, DDS or TGA in, a KTX2 texture out.
//!
//! The output is the file the curated pipeline (`sfkit assets.convert`, `ASSETS-02-CURATED`)
//! writes: BC7 sRGB blocks, the full mip chain the renderer would build (cut at the last level
//! with a whole 4x4 block), zstd level 3, the alpha class in the `OFAlpha` key and the texel
//! verdicts (`black_sheet`, `ground_decal`) in `OFVerdicts`. The mip chain and the cut-out edge
//! rules are the renderer's own (`sf_render::texprep`), so an imported texture is drawn like a
//! curated one.
//!
//! # What the curated pipeline shares
//!
//! The encoders are `sf_assets::bc_encode` (BC7 colour and alpha blocks, the BC4/BC5 sidecar
//! encoders, the content class and the alpha repair), the same functions `sfkit assets.convert`
//! calls, so an imported translucent texture gets the curated alpha rules. The mip chain is
//! `sf_render::texprep`. Two parts stay in the curated pipeline and are not written here:
//!
//! * the manifest, which keys an import by its source hash, not by the curated folder's entries.
//!
//! The BC4/BC5 sidecars of grey and normal-map textures are written here too
//! (`texture/<stem>.r.ktx2`, `texture/<stem>.rg.ktx2`, [`Converted::sidecar`]), from the same mip
//! levels as the colour file, with `sf_assets::bc_encode::encode_bc4` / `encode_bc5`.
//!
//! # Size rule
//!
//! Both sides must be a multiple of 4 (the block size), at least 4 and at most [`MAX_SIDE`]. The
//! curated pipeline leaves an odd-sized original in use; an import has no original, so it is
//! refused with the reason. A side that is not a power of two imports with a warning: the mip
//! chain stops at the last even level.

use sf_assets::bc_encode::{self, classify, Class};
use sf_image::ktx2::{AlphaClass, Ktx2Format, Ktx2Image};

use super::{target_stem, Error, Kind, Prepared, TEXTURE_DIR};

/// The longest side an import may have, in texels (a 4096 square is 64 MiB of RGBA8).
pub const MAX_SIDE: u32 = 4096;

/// The zstd level the curated pipeline writes with.
const ZSTD_LEVEL: i32 = 3;

/// The word for a texture class.
pub fn class_label(class: Class) -> &'static str {
    match class {
        Class::Colour => "colour",
        Class::Grey => "grey",
        Class::Normal => "normal",
    }
}

/// The word for an alpha class.
pub fn alpha_label(alpha: AlphaClass) -> &'static str {
    match alpha {
        AlphaClass::Opaque => "opaque",
        AlphaClass::CutOut => "cut-out",
        AlphaClass::Translucent => "translucent",
        AlphaClass::Sheet => "sheet",
    }
}

/// A source picture as RGBA8.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// The source's own format (`PNG RGBA8`, `BC3`, …).
    pub source: String,
}

fn invalid(name: &str, why: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("{name}: {why}"))
}

fn decode_png(name: &str, bytes: &[u8]) -> Result<Decoded, Error> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| invalid(name, e))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| invalid(name, "the picture is too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| invalid(name, e))?;
    let px = buf.get(..info.buffer_size()).unwrap_or(&[]);
    let (rgba, label): (Vec<u8>, &str) = match info.color_type {
        png::ColorType::Rgba => (px.to_vec(), "PNG RGBA8"),
        png::ColorType::Rgb => (
            px.as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            "PNG RGB8",
        ),
        png::ColorType::GrayscaleAlpha => (
            px.as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            "PNG grey+alpha",
        ),
        png::ColorType::Grayscale => (
            px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            "PNG grey",
        ),
        png::ColorType::Indexed => return Err(invalid(name, "the palette was not expanded")),
    };
    Ok(Decoded {
        width: info.width,
        height: info.height,
        rgba,
        source: label.to_string(),
    })
}

/// Decode a PNG, DDS or TGA to RGBA8.
pub fn decode(name: &str, bytes: &[u8]) -> Result<Decoded, Error> {
    let decoded = match sf_image::detect(bytes) {
        Some(sf_image::ImageFormat::Png) => decode_png(name, bytes)?,
        Some(_) => {
            let image = sf_image::decode(bytes).map_err(|e| invalid(name, e))?;
            if image.faces > 1 {
                return Err(invalid(name, "a cube map is not a texture the mod can use"));
            }
            Decoded {
                width: image.width,
                height: image.height,
                rgba: image.pixels,
                source: image.format.label().to_string(),
            }
        }
        None => {
            return Err(Error::Unsupported(format!(
                "{name}: not a PNG, DDS or TGA picture"
            )));
        }
    };
    let want = (decoded.width as usize)
        .checked_mul(decoded.height as usize)
        .and_then(|n| n.checked_mul(4));
    if decoded.width == 0 || decoded.height == 0 || want != Some(decoded.rgba.len()) {
        return Err(invalid(name, "the picture has no usable pixels"));
    }
    Ok(decoded)
}

/// The size rule: both sides a multiple of 4, at least 4, at most [`MAX_SIDE`].
pub fn check_size(name: &str, width: u32, height: u32) -> Result<(), Error> {
    if width < 4 || height < 4 || !width.is_multiple_of(4) || !height.is_multiple_of(4) {
        return Err(invalid(
            name,
            format!(
                "{width}x{height}: both sides must be a multiple of 4 (the block size) and at least 4"
            ),
        ));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(invalid(
            name,
            format!("{width}x{height}: a side may not exceed {MAX_SIDE}"),
        ));
    }
    Ok(())
}

/// The mip chain the renderer would build, cut at the last level with a whole block. A terrain
/// ground level keeps its pixels and gets a plain chain (its alpha is the blend strip); a black
/// cut-out sheet keeps its black under the edge; any other cut-out gets its colour bled into
/// the holes and its edge band decontaminated (effects keep their soft edge).
fn chain(stem: &str, rgba: &[u8], w: u32, h: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut base = rgba.to_vec();
    let (wu, hu) = (w as usize, h as usize);
    let rest = if sf_render::texprep::is_terrain_level(stem) {
        sf_render::texprep::mip_chain_plain(&base, w, h)
    } else {
        if sf_render::texprep::is_black_sheet_cut_out(&base, wu, hu) {
            sf_render::texprep::blacken_cut_out_colour(&mut base);
        } else {
            sf_render::texprep::bleed_cut_out_colour(&mut base, wu, hu);
            if !stem.starts_with("effect_") {
                sf_render::texprep::decontaminate_cut_out_edge(&mut base, wu, hu);
            }
        }
        sf_render::texprep::mip_chain(&base, w, h)
    };
    let mut levels = vec![(w, h, base)];
    levels.extend(
        rest.into_iter()
            .take_while(|(lw, lh, _)| *lw >= 4 && *lh >= 4),
    );
    levels
}

/// BC7 blocks of one RGBA8 level with the curated settings: `sf_assets::bc_encode` encodes and
/// repairs the alpha; this gives the repair its decode, through `sf-image`'s BC7 decoder.
fn encode_bc7(rgba: &[u8], w: u32, h: u32, alpha: bool) -> Vec<u8> {
    bc_encode::encode_bc7(rgba, w, h, alpha, |blocks, w, h| {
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

/// One converted texture: its KTX2 bytes, what the conversion found out about it, and the sidecar
/// the curated pipeline writes beside it when its class has one.
#[derive(Clone, Debug)]
pub struct Converted {
    pub bytes: Vec<u8>,
    pub class: Class,
    pub alpha: AlphaClass,
    /// How many mip levels the file holds.
    pub levels: usize,
    /// The sidecar's target (`texture/<stem>.r.ktx2`, `texture/<stem>.rg.ktx2`) and its bytes.
    pub sidecar: Option<(String, Vec<u8>)>,
}

/// The BC4 or BC5 sidecar the curated pipeline writes beside a texture of its class
/// (`docs/spec/ASSETS-02-CURATED.md`): BC4 of the red channel for a grey texture, BC5 of red and
/// green for a normal map, one block per 4x4 texels over the same mip levels as the colour file.
/// A colour texture has none.
fn sidecar_of(
    name: &str,
    stem: &str,
    class: Class,
    levels: &[(u32, u32, Vec<u8>)],
) -> Result<Option<(String, Vec<u8>)>, Error> {
    let (format, ext) = match class {
        Class::Colour => return Ok(None),
        Class::Grey => (Ktx2Format::Bc4, "r"),
        Class::Normal => (Ktx2Format::Bc5, "rg"),
    };
    let encoded: Vec<Vec<u8>> = levels
        .iter()
        .map(|(lw, lh, px)| match format {
            Ktx2Format::Bc4 => bc_encode::encode_bc4(px, *lw, *lh, 0),
            _ => bc_encode::encode_bc5(px, *lw, *lh),
        })
        .collect();
    let (width, height) = levels.first().map_or((0, 0), |l| (l.0, l.1));
    let image = Ktx2Image {
        format,
        width,
        height,
        levels: encoded,
        alpha: AlphaClass::Opaque,
        verdicts: None,
    };
    let bytes = image.write(ZSTD_LEVEL).map_err(|e| invalid(name, e))?;
    Ok(Some((format!("{TEXTURE_DIR}/{stem}.{ext}.ktx2"), bytes)))
}

/// Convert RGBA8 to KTX2 bytes and describe the result.
pub fn convert_rgba(
    name: &str,
    stem: &str,
    rgba: &[u8],
    w: u32,
    h: u32,
) -> Result<Converted, Error> {
    check_size(name, w, h)?;
    let class = classify(stem, rgba);
    let alpha = AlphaClass::of_rgba(rgba);
    let levels = chain(stem, rgba, w, h);
    let has_alpha = alpha != AlphaClass::Opaque;
    let mut image = Ktx2Image {
        format: Ktx2Format::Bc7Srgb,
        width: w,
        height: h,
        levels: levels
            .iter()
            .map(|(lw, lh, px)| encode_bc7(px, *lw, *lh, has_alpha))
            .collect(),
        alpha,
        verdicts: None,
    };
    let count = image.levels.len();
    // The texel-only verdicts come from the decoded copy's mip 0, the texels the renderer draws.
    let decoded = image
        .clone()
        .into_block_image()
        .decode_mip0()
        .map_err(|e| invalid(name, e))?;
    image.verdicts = Some((
        sf_render::black_sheet::is_black_sheet_texels(&decoded.pixels, w as usize, h as usize),
        sf_render::black_sheet::is_ground_decal_sheet_texels(
            &decoded.pixels,
            w as usize,
            h as usize,
        ),
    ));
    let bytes = image.write(ZSTD_LEVEL).map_err(|e| invalid(name, e))?;
    let sidecar = sidecar_of(name, stem, class, &levels)?;
    Ok(Converted {
        bytes,
        class,
        alpha,
        levels: count,
        sidecar,
    })
}

/// Check and convert one picture: the target is `texture/<stem>.ktx2`.
pub fn prepare(name: &str, bytes: &[u8]) -> Result<Prepared, Error> {
    let picture = decode(name, bytes)?;
    check_size(name, picture.width, picture.height)?;
    let stem = target_stem(name)?;
    let converted = convert_rgba(name, &stem, &picture.rgba, picture.width, picture.height)?;
    let (ktx, class, alpha, levels, sidecar) = (
        converted.bytes,
        converted.class,
        converted.alpha,
        converted.levels,
        converted.sidecar,
    );
    let mut warnings = Vec::new();
    if !picture.width.is_power_of_two() || !picture.height.is_power_of_two() {
        warnings.push(format!(
            "{}x{} is not a power of two: the mip chain stops at the last even level ({levels} levels)",
            picture.width, picture.height
        ));
    }
    let summary = format!(
        "{} {}x{} -> BC7 KTX2, {levels} levels, {} alpha, {} class, {} bytes",
        picture.source,
        picture.width,
        picture.height,
        alpha_label(alpha),
        class_label(class),
        ktx.len()
    );
    Ok(Prepared {
        kind: Kind::Texture,
        target: format!("{TEXTURE_DIR}/{stem}.ktx2"),
        bytes: ktx,
        sidecar,
        textures: Vec::new(),
        summary,
        warnings,
    })
}

/// A small picture for the import queue.
#[derive(Clone, Debug)]
pub struct Thumbnail {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes of RGBA8 (not premultiplied).
    pub rgba: Vec<u8>,
    pub source_width: u32,
    pub source_height: u32,
    pub source: String,
    pub class: Class,
    pub alpha: AlphaClass,
    /// Why the picture cannot be imported (the size rule), if it cannot.
    pub problem: Option<String>,
}

/// Decode a picture and shrink it (nearest texel) to fit `max_side`.
pub fn thumbnail(name: &str, bytes: &[u8], max_side: usize) -> Result<Thumbnail, Error> {
    let picture = decode(name, bytes)?;
    let (sw, sh) = (picture.width as usize, picture.height as usize);
    let step = sw.max(sh).div_ceil(max_side.max(1)).max(1);
    let (tw, th) = ((sw / step).max(1), (sh / step).max(1));
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let i = ((y * step) * sw + x * step) * 4;
            rgba.extend_from_slice(picture.rgba.get(i..i + 4).unwrap_or(&[0, 0, 0, 255]));
        }
    }
    let stem = target_stem(name).unwrap_or_default();
    Ok(Thumbnail {
        width: tw,
        height: th,
        rgba,
        source_width: picture.width,
        source_height: picture.height,
        class: classify(&stem, &picture.rgba),
        alpha: AlphaClass::of_rgba(&picture.rgba),
        problem: check_size(name, picture.width, picture.height)
            .err()
            .map(|e| e.to_string()),
        source: picture.source,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `w x h` PNG of one colour, RGBA when `alpha` else RGB.
    pub(crate) fn synthetic_png(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(if alpha {
                png::ColorType::Rgba
            } else {
                png::ColorType::Rgb
            });
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let texel: &[u8] = if alpha {
                &[200, 100, 50, 255]
            } else {
                &[200, 100, 50]
            };
            let data: Vec<u8> = (0..w * h).flat_map(|_| texel.iter().copied()).collect();
            writer.write_image_data(&data).unwrap();
        }
        buf
    }

    #[test]
    fn a_4x4_png_converts_and_reads_back() {
        let png = synthetic_png(4, 4, false);
        let prepared = prepare("Tile One.png", &png).unwrap();
        assert_eq!(prepared.target, "texture/tile_one.ktx2");
        assert_eq!(prepared.kind, Kind::Texture);
        assert!(prepared.warnings.is_empty(), "{:?}", prepared.warnings);
        let ktx = Ktx2Image::parse(&prepared.bytes).unwrap();
        assert_eq!(ktx.format, Ktx2Format::Bc7Srgb);
        assert_eq!((ktx.width, ktx.height), (4, 4));
        assert_eq!(ktx.alpha, AlphaClass::Opaque);
        assert_eq!(ktx.levels.len(), 1);
        let pixels = ktx.into_block_image().decode_mip0().unwrap().pixels;
        assert_eq!(pixels.len(), 4 * 4 * 4);
        for p in pixels.as_chunks::<4>().0 {
            assert!(p[0].abs_diff(200) <= 4 && p[1].abs_diff(100) <= 4 && p[2].abs_diff(50) <= 4);
            assert_eq!(p[3], 255);
        }
    }

    #[test]
    fn an_rgba_png_keeps_its_alpha_class() {
        let prepared = prepare("leaf.png", &synthetic_png(8, 8, true)).unwrap();
        let ktx = Ktx2Image::parse(&prepared.bytes).unwrap();
        assert_eq!(ktx.alpha, AlphaClass::Opaque);
        assert_eq!(ktx.levels.len(), 2);
    }

    #[test]
    fn odd_sizes_and_garbage_are_refused() {
        assert!(prepare("odd.png", &synthetic_png(5, 4, false)).is_err());
        assert!(prepare("small.png", &synthetic_png(2, 2, false)).is_err());
        assert!(prepare("junk.png", b"not a picture at all").is_err());
        assert!(prepare("cut.png", &synthetic_png(4, 4, false)[..20]).is_err());
        assert!(check_size("big", MAX_SIDE + 4, 4).is_err());
        assert!(check_size("ok", MAX_SIDE, 4).is_ok());
    }

    #[test]
    fn non_power_of_two_warns() {
        let prepared = prepare("wide.png", &synthetic_png(12, 8, false)).unwrap();
        assert_eq!(prepared.warnings.len(), 1);
    }

    #[test]
    fn classes_follow_the_content() {
        let grey = [90, 90, 90, 255].repeat(16);
        assert_eq!(classify("a", &grey), Class::Grey);
        let colour = [200, 100, 50, 255].repeat(16);
        assert_eq!(classify("a", &colour), Class::Colour);
        let normal = [128, 128, 255, 255].repeat(15);
        let mut normal = normal;
        normal.extend_from_slice(&[140, 120, 250, 255]);
        assert_eq!(classify("rock_normal", &normal), Class::Normal);
        assert_eq!(classify("rock", &normal), Class::Colour);
        let alpha = [10, 20, 30, 0].repeat(16);
        assert_eq!(classify("a", &alpha), Class::Colour);
    }

    /// A `w x h` opaque RGBA PNG of one texel.
    pub(crate) fn solid_png(w: u32, h: u32, texel: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = (0..w * h).flat_map(|_| texel).collect();
            writer.write_image_data(&data).unwrap();
        }
        buf
    }

    #[test]
    fn a_grey_texture_writes_a_bc4_sidecar_over_the_same_levels() {
        let prepared = prepare("mask.png", &solid_png(8, 8, [90, 90, 90, 255])).unwrap();
        let main = Ktx2Image::parse(&prepared.bytes).unwrap();
        let (target, bytes) = prepared.sidecar.expect("a grey texture has a sidecar");
        assert_eq!(target, "texture/mask.r.ktx2");
        let side = Ktx2Image::parse(&bytes).unwrap();
        assert_eq!(side.format, Ktx2Format::Bc4);
        assert_eq!((side.width, side.height), (8, 8));
        assert_eq!(side.alpha, AlphaClass::Opaque);
        // The same two levels as the colour file. BC4 is 8 bytes per 4x4 block: 2x2 blocks on
        // level 0 (32 bytes), one block on level 1 (8 bytes).
        assert_eq!(side.levels.len(), main.levels.len());
        assert_eq!(side.levels.len(), 2);
        assert_eq!(side.levels.first().map(Vec::len), Some(32));
        assert_eq!(side.levels.get(1).map(Vec::len), Some(8));
    }

    #[test]
    fn a_normal_map_writes_a_bc5_sidecar() {
        let prepared = prepare("rock_normal.png", &solid_png(8, 8, [128, 128, 255, 255])).unwrap();
        assert_eq!(prepared.kind, Kind::Texture);
        let (target, bytes) = prepared.sidecar.expect("a normal map has a sidecar");
        assert_eq!(target, "texture/rock_normal.rg.ktx2");
        let side = Ktx2Image::parse(&bytes).unwrap();
        assert_eq!(side.format, Ktx2Format::Bc5);
        // BC5 is 16 bytes per block: 4 blocks on level 0, one on level 1.
        assert_eq!(side.levels.first().map(Vec::len), Some(64));
        assert_eq!(side.levels.get(1).map(Vec::len), Some(16));
    }

    #[test]
    fn a_colour_texture_writes_no_sidecar() {
        let prepared = prepare("tile.png", &synthetic_png(4, 4, false)).unwrap();
        assert!(prepared.sidecar.is_none());
    }

    #[test]
    fn thumbnails_shrink() {
        let t = thumbnail("a.png", &synthetic_png(64, 32, false), 16).unwrap();
        assert_eq!((t.width, t.height), (16, 8));
        assert_eq!(t.rgba.len(), 16 * 8 * 4);
        assert!(t.problem.is_none());
        let t = thumbnail("b.png", &synthetic_png(6, 6, false), 128).unwrap();
        assert!(t.problem.is_some());
    }
}
