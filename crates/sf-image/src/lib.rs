// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-image — texture decoding for the engine's own formats (WP-05b).
//!
//! Layer 2 (`docs/ARCHITECTURE.md` §2): depends on `sf-core` only, touches no filesystem
//! and no clock, and returns a `Result` for every fallible read (`AGENTS.md`, rule "No panics on input").
//! The engine uses two containers — `.dds` (DirectDraw Surface) and `.tga` (Targa) — and
//! this crate decodes both to RGBA8, handcrafted rather than delegated, so a variant the
//! corpus actually contains can never be silently unhandled. PNG is recognised but not
//! decoded here: it is a standard container and will be handled by the `image` crate in the
//! renderer layer.
//!
//! **What the corpus holds** (measured against `unpacked\texture` + `unpacked\cursor`,
//! `SPELLFORCE_CORPUS` set; the counts below are asserted by `tests/corpus.rs`):
//!
//! | container | population | formats |
//! |---|---|---|
//! | `.dds` | 4,421 | DXT1 2,531 · DXT3 1,563 · DXT5 256 · 32-bit true colour 71 (64 without an alpha mask) |
//! | `.tga` | 2,200 | image type 2 only: 32-bit 2,181 · 24-bit 19 |
//!
//! Every decoded image carries the original bytes in [`DecodedImage::raw`], and the
//! container readers keep every header word, so a re-encode is byte-identical for the
//! variants above (`tests/textures.rs`).
//!
//! **Decoding conventions** (no reference decode exists to arbitrate them): 5:6:5 endpoints
//! expand by bit replication; interpolation is in 8-bit space, rounding half up; DXT1's
//! `colour₀ <= colour₁` form puts transparent black at index 3; alpha the format does not
//! carry decodes to 255.

pub mod blocks;
pub mod bytes;
pub mod dds;
pub mod dds_write;
pub mod dxt;
pub mod ktx2;
pub mod tga;

use sf_core::error::{Error, ErrorKind, R};

pub use blocks::{blocks_to_ktx2, AlphaCoverage, BlockImage, BlockSurface, LevelBytes};
pub use dds_write::{choose_format, encode_dds, mip_chain, write_dds, DdsWriteFormat};

/// What a texture's texels say about it, read once from a converted file's `OFVerdicts` key
/// (PERF-01-RAM): the alpha class's verdicts and the texel-only two. `sf-render`'s
/// `scene::TexelVerdicts` converts from this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TexelVerdicts {
    pub fully_opaque: bool,
    pub translucent_sheet: bool,
    pub cut_out: bool,
    pub ground_decal: bool,
    pub black_sheet: bool,
}
pub use dds::{decode_dds, Dds, DdsHeader, DdsPixelFormat, Dx10Header};
pub use tga::{decode_tga, Tga, TgaHeader};

/// The signature that opens a PNG file.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Which container a byte stream is, as far as its first bytes can say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// DirectDraw Surface.
    Dds,
    /// Targa.
    Tga,
    /// PNG — recognised, decoded elsewhere.
    Png,
}

/// The pixel encoding the source declared.
///
/// The renderer needs this for the upload path: the three block-compressed forms can go
/// straight to a compressed texture format, the uncompressed ones need the RGBA8 buffer in
/// [`DecodedImage::pixels`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// BC1 (`DXT1`): 8 bytes per 4×4 block, RGB with an optional 1-bit alpha.
    Bc1,
    /// BC2 (`DXT3`): 16 bytes per block, RGB plus explicit 4-bit alpha.
    Bc2,
    /// BC3 (`DXT5`): 16 bytes per block, RGB plus interpolated alpha.
    Bc3,
    /// BC4: 8 bytes per block, one channel (curated KTX2 only, never in a shipped `.dds`).
    Bc4,
    /// BC5: 16 bytes per block, two channels (curated KTX2 only).
    Bc5,
    /// BC7: 16 bytes per block, RGBA (curated KTX2 only).
    Bc7,
    /// Uncompressed DDS true colour: `bits` per pixel, channels through the header masks.
    Masked { bits: u32 },
    /// Uncompressed Targa true colour: 24 or 32 bits per pixel, BGR(A) byte order.
    TgaTrueColour { bits: u32 },
    /// Targa greyscale: 8 bits per pixel.
    TgaGreyscale,
}

impl PixelFormat {
    /// Whether the payload is block-compressed (and can be uploaded compressed).
    pub fn is_block_compressed(&self) -> bool {
        matches!(
            self,
            PixelFormat::Bc1
                | PixelFormat::Bc2
                | PixelFormat::Bc3
                | PixelFormat::Bc4
                | PixelFormat::Bc5
                | PixelFormat::Bc7
        )
    }

    /// A short name for logs, tooling and the census histogram.
    pub fn label(&self) -> &'static str {
        match self {
            PixelFormat::Bc1 => "DXT1",
            PixelFormat::Bc2 => "DXT3",
            PixelFormat::Bc3 => "DXT5",
            PixelFormat::Bc4 => "BC4",
            PixelFormat::Bc5 => "BC5",
            PixelFormat::Bc7 => "BC7",
            PixelFormat::Masked { bits: 32 } => "RGBA8",
            PixelFormat::Masked { .. } => "masked",
            PixelFormat::TgaTrueColour { bits: 32 } => "BGRA8",
            PixelFormat::TgaTrueColour { bits: 24 } => "BGR8",
            PixelFormat::TgaTrueColour { .. } => "truecolour",
            PixelFormat::TgaGreyscale => "grey8",
        }
    }
}

/// One decoded texture: mip 0 as RGBA8, plus everything the container knew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    /// The encoding the source declared.
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    /// The mip levels the container stores; 1 when it declares none.
    pub mip_levels: u32,
    /// Faces stored: 1 for a plain surface, 6 for a cube map.
    pub faces: u32,
    /// RGBA8, `width * height * 4` bytes, mip 0 of the first face.
    pub pixels: Vec<u8>,
    /// The complete original payload, verbatim, so nothing is lost.
    pub raw: Vec<u8>,
}

impl DecodedImage {
    /// Whether the payload is block-compressed.
    pub fn is_block_compressed(&self) -> bool {
        self.format.is_block_compressed()
    }
}

/// Which container these bytes are, or `None` when they are none of the ones we know.
///
/// Targa has no magic, so its test is structural — see [`tga::looks_like_tga`].
pub fn detect(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.get(..4) == Some(dds::MAGIC.as_slice()) {
        return Some(ImageFormat::Dds);
    }
    if bytes.get(..8) == Some(PNG_SIGNATURE.as_slice()) {
        return Some(ImageFormat::Png);
    }
    if tga::looks_like_tga(bytes) {
        return Some(ImageFormat::Tga);
    }
    None
}

/// Decode whichever of the engine's two containers this is.
pub fn decode(bytes: &[u8]) -> R<DecodedImage> {
    match detect(bytes) {
        Some(ImageFormat::Dds) => decode_dds(bytes),
        Some(ImageFormat::Tga) => decode_tga(bytes),
        Some(ImageFormat::Png) => Err(Error::new(ErrorKind::Unsupported)
            .context("png")
            .context("recognised but not decoded by sf-image")),
        None => Err(Error::new(ErrorKind::Parse)
            .context("image")
            .context("no known texture signature")),
    }
}

/// The pixel format a `.dds` declares, without decoding a surface.
pub fn probe_pixel_format(bytes: &[u8]) -> R<PixelFormat> {
    dds::probe_pixel_format(bytes)
}

/// The shape of a texture as the GPU will take it, from its file alone: the pixel format and
/// the mip 0 size. Nothing is decoded (PERF-01-RAM: a load that streams its textures to the GPU
/// needs each file's shape before it reads it).
pub fn probe_shape(bytes: &[u8]) -> R<(PixelFormat, u32, u32)> {
    match detect(bytes) {
        Some(ImageFormat::Dds) => {
            let dds = Dds::parse(bytes)?;
            let format = dds.pixel_format()?;
            let (width, height) = dds.mip_dimensions(0).ok_or_else(|| {
                Error::new(ErrorKind::Parse)
                    .context("dds")
                    .context("no mip 0")
            })?;
            Ok((format, width, height))
        }
        Some(ImageFormat::Tga) => {
            let tga = Tga::parse(bytes)?;
            let header = &tga.header;
            let format = if header.is_greyscale() {
                PixelFormat::TgaGreyscale
            } else {
                PixelFormat::TgaTrueColour {
                    bits: u32::from(header.bits_per_pixel),
                }
            };
            Ok((format, u32::from(header.width), u32::from(header.height)))
        }
        Some(ImageFormat::Png) => Err(Error::new(ErrorKind::Unsupported)
            .context("png")
            .context("recognised but not decoded by sf-image")),
        None => Err(Error::new(ErrorKind::Parse)
            .context("image")
            .context("no known texture signature")),
    }
}

/// [`probe_shape`] for a curated KTX2 file: its pixel format and mip 0 size, nothing inflated.
/// [probe_ktx2_shape] with the alpha class the file declares (a streamed texture's verdicts).
pub fn probe_ktx2_shape_alpha(bytes: &[u8]) -> R<(PixelFormat, u32, u32, ktx2::AlphaClass)> {
    ktx2::Ktx2Image::shape_with_alpha(bytes)
        .map(|(format, width, height, alpha)| (format.pixel_format(), width, height, alpha))
}

pub fn probe_ktx2_shape(bytes: &[u8]) -> R<(PixelFormat, u32, u32)> {
    ktx2::Ktx2Image::shape(bytes)
        .map(|(format, width, height)| (format.pixel_format(), width, height))
}
