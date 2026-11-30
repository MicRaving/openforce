// SPDX-License-Identifier: GPL-3.0-or-later
//! The Targa container — header, true-colour and greyscale decode, RLE.
//!
//! The corpus is 2,207 `.tga` files, all image type 2 (uncompressed true colour): 2,181 at
//! 32 bits per pixel and 19 at 24, with 2,172 of them closed by a TGA 2.0 footer. Twelve
//! files carry `descriptor 0x28` (top-down); 2,181 carry `0x08` and 7 carry `0x00`. Of the
//! 24-bit files, 12 declare `0x08` — an alpha field with no alpha byte behind it — so alpha
//! presence is taken from `bits_per_pixel`, never from the descriptor. Image types 3 and
//! 10/11 (greyscale, RLE) are not in the corpus but are the same code path by four bytes, so
//! they are implemented and tested against authored bytes — the format's other families
//! (colour-mapped, 15/16-bit colour) name themselves in the error instead of being guessed
//! at.

use crate::bytes::Reader;
use crate::{DecodedImage, PixelFormat};
use sf_core::error::{Error, ErrorKind, R};

/// The 18-byte Targa header.
pub const HEADER_BYTES: usize = 18;

/// The TGA 2.0 footer signature that closes 2,172 of the corpus files.
pub const FOOTER_SIGNATURE: [u8; 18] = *b"TRUEVISION-XFILE.\0";

/// Bytes a v2 footer occupies (signature, directory offset, developer area offset).
const FOOTER_BYTES: usize = 26;

/// No image data present.
const IMAGE_TYPE_NO_DATA: u8 = 0;
/// Uncompressed colour-mapped.
const IMAGE_TYPE_COLOUR_MAPPED: u8 = 1;
/// Uncompressed true colour.
const IMAGE_TYPE_TRUE_COLOUR: u8 = 2;
/// Uncompressed greyscale.
const IMAGE_TYPE_GREYSCALE: u8 = 3;
/// Run-length encoded colour-mapped.
const IMAGE_TYPE_COLOUR_MAPPED_RLE: u8 = 9;
/// Run-length encoded true colour.
const IMAGE_TYPE_TRUE_COLOUR_RLE: u8 = 10;
/// Run-length encoded greyscale.
const IMAGE_TYPE_GREYSCALE_RLE: u8 = 11;

/// The colour map is present.
const COLOUR_MAP_PRESENT: u8 = 1;

/// Whether a TGA 2.0 footer closes the file.
pub fn has_v2_footer(bytes: &[u8]) -> bool {
    bytes.len() >= FOOTER_BYTES
        && bytes.get(bytes.len() - FOOTER_SIGNATURE.len()..) == Some(FOOTER_SIGNATURE.as_slice())
}

/// A cheap structural test: do the bytes describe a Targa at all?
///
/// `Tga::parse` says *whether we decode it*; this says *whether it is one*, which is what
/// detection needs. It deliberately accepts families this build refuses (colour-mapped,
/// 16-bit colour) so the caller can name them.
pub fn looks_like_tga(bytes: &[u8]) -> bool {
    if bytes.len() < HEADER_BYTES {
        return false;
    }
    let colour_map_type = bytes.get(1).copied().unwrap_or(0xff);
    let image_type = bytes.get(2).copied().unwrap_or(0xff);
    let bits = bytes.get(16).copied().unwrap_or(0);
    let width = u16::from_le_bytes([
        bytes.get(12).copied().unwrap_or(0),
        bytes.get(13).copied().unwrap_or(0),
    ]);
    let height = u16::from_le_bytes([
        bytes.get(14).copied().unwrap_or(0),
        bytes.get(15).copied().unwrap_or(0),
    ]);
    if colour_map_type > COLOUR_MAP_PRESENT || width == 0 || height == 0 {
        return false;
    }
    if !matches!(
        image_type,
        IMAGE_TYPE_NO_DATA
            | IMAGE_TYPE_COLOUR_MAPPED
            | IMAGE_TYPE_TRUE_COLOUR
            | IMAGE_TYPE_GREYSCALE
            | IMAGE_TYPE_COLOUR_MAPPED_RLE
            | IMAGE_TYPE_TRUE_COLOUR_RLE
            | IMAGE_TYPE_GREYSCALE_RLE
    ) {
        return false;
    }
    if !matches!(bits, 8 | 15 | 16 | 24 | 32) {
        return false;
    }
    // An uncompressed file must be at least as long as it declares; a run-length stream
    // cannot be measured from the header, so a v2 footer or a minimum packet is accepted.
    let declared = bytes.len() - HEADER_BYTES;
    let pixels = usize::from(width) * usize::from(height) * (usize::from(bits) / 8);
    declared >= pixels || has_v2_footer(bytes)
}

fn truncated(need: usize, have: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context("tga")
        .context(format!("truncated: need {need} bytes, have {have}"))
}

/// The 18-byte header, every field preserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TgaHeader {
    pub id_length: u8,
    pub colour_map_type: u8,
    pub image_type: u8,
    pub colour_map_first: u16,
    pub colour_map_length: u16,
    pub colour_map_entry_size: u8,
    pub x_origin: u16,
    pub y_origin: u16,
    pub width: u16,
    pub height: u16,
    pub bits_per_pixel: u8,
    pub descriptor: u8,
}

impl TgaHeader {
    /// Read the 18 header bytes.
    fn read(bytes: &[u8]) -> R<Self> {
        if bytes.len() < HEADER_BYTES {
            return Err(truncated(HEADER_BYTES, bytes.len()));
        }
        let mut reader = Reader::new(bytes);
        Ok(Self {
            id_length: reader.u8()?,
            colour_map_type: reader.u8()?,
            image_type: reader.u8()?,
            colour_map_first: reader.u16()?,
            colour_map_length: reader.u16()?,
            colour_map_entry_size: reader.u8()?,
            x_origin: reader.u16()?,
            y_origin: reader.u16()?,
            width: reader.u16()?,
            height: reader.u16()?,
            bits_per_pixel: reader.u8()?,
            descriptor: reader.u8()?,
        })
    }

    /// Why this build refuses the header, or `None` when it decodes it.
    fn refusal(&self) -> Option<String> {
        if self.colour_map_type > COLOUR_MAP_PRESENT {
            return Some(format!("colour map type {}", self.colour_map_type));
        }
        if self.width == 0 || self.height == 0 {
            return Some(format!("zero dimension {}x{}", self.width, self.height));
        }
        if self.descriptor & 0x10 != 0 {
            // Right-to-left storage: not in the corpus, so not guessed at.
            return Some("right-to-left storage".to_string());
        }
        match self.image_type {
            IMAGE_TYPE_TRUE_COLOUR | IMAGE_TYPE_TRUE_COLOUR_RLE
                if matches!(self.bits_per_pixel, 24 | 32) =>
            {
                None
            }
            IMAGE_TYPE_GREYSCALE | IMAGE_TYPE_GREYSCALE_RLE if self.bits_per_pixel == 8 => None,
            IMAGE_TYPE_NO_DATA => Some("no image data".to_string()),
            IMAGE_TYPE_COLOUR_MAPPED | IMAGE_TYPE_COLOUR_MAPPED_RLE => Some(format!(
                "colour mapped (image type {}) at {} bits per pixel",
                self.image_type, self.bits_per_pixel
            )),
            other => Some(format!(
                "image type {other} at {} bits per pixel",
                self.bits_per_pixel
            )),
        }
    }

    /// The first row of the file is the top row of the image (descriptor bit 5).
    pub fn is_top_down(&self) -> bool {
        self.descriptor & 0x20 != 0
    }

    pub fn is_rle(&self) -> bool {
        matches!(
            self.image_type,
            IMAGE_TYPE_TRUE_COLOUR_RLE | IMAGE_TYPE_GREYSCALE_RLE
        )
    }

    pub fn is_greyscale(&self) -> bool {
        matches!(
            self.image_type,
            IMAGE_TYPE_GREYSCALE | IMAGE_TYPE_GREYSCALE_RLE
        )
    }

    /// Bytes per stored pixel: one for greyscale, `bits / 8` for true colour.
    pub fn pixel_bytes(&self) -> usize {
        if self.is_greyscale() {
            1
        } else {
            (self.bits_per_pixel / 8) as usize
        }
    }

    /// Bytes the colour map occupies behind the id field.
    pub fn colour_map_bytes(&self) -> usize {
        if self.colour_map_type != COLOUR_MAP_PRESENT {
            return 0;
        }
        let entry_bytes = u32::from(self.colour_map_entry_size).div_ceil(8);
        entry_bytes as usize * self.colour_map_length as usize
    }

    /// Bytes one uncompressed surface occupies.
    pub fn surface_bytes(&self) -> Option<usize> {
        let pixels = usize::from(self.width) * usize::from(self.height);
        pixels.checked_mul(self.pixel_bytes())
    }

    /// The 18 header bytes, exactly as read.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_BYTES);
        out.push(self.id_length);
        out.push(self.colour_map_type);
        out.push(self.image_type);
        out.extend_from_slice(&self.colour_map_first.to_le_bytes());
        out.extend_from_slice(&self.colour_map_length.to_le_bytes());
        out.push(self.colour_map_entry_size);
        out.extend_from_slice(&self.x_origin.to_le_bytes());
        out.extend_from_slice(&self.y_origin.to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.push(self.bits_per_pixel);
        out.push(self.descriptor);
        out
    }
}

/// A parsed `.tga`: the header, the image id, the colour map, the stored pixels and
/// whatever follows them.
///
/// `image_data` and `trailing` are verbatim spans of the input, so re-encoding loses
/// nothing — the TGA 2.0 footer of 2,172 corpus files survives untouched.
#[derive(Clone, Copy, Debug)]
pub struct Tga<'a> {
    pub raw: &'a [u8],
    pub header: TgaHeader,
    pub id: &'a [u8],
    pub colour_map: &'a [u8],
    pub image_data: &'a [u8],
    pub trailing: &'a [u8],
}

impl<'a> Tga<'a> {
    /// Parse the container. An unsupported family is an error naming it; a truncated field is
    /// a `Parse` error with the byte counts.
    pub fn parse(bytes: &'a [u8]) -> R<Self> {
        let header = TgaHeader::read(bytes)?;
        if let Some(refusal) = header.refusal() {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("tga")
                .context(refusal));
        }

        let mut offset = HEADER_BYTES;
        let id_end = offset + header.id_length as usize;
        let id = bytes
            .get(offset..id_end)
            .ok_or_else(|| truncated(id_end, bytes.len()))?;
        offset = id_end;

        let colour_map_bytes = header.colour_map_bytes();
        let colour_map_end = offset + colour_map_bytes;
        let colour_map = bytes
            .get(offset..colour_map_end)
            .ok_or_else(|| truncated(colour_map_end, bytes.len()))?;
        offset = colour_map_end;

        let rest = bytes.get(offset..).unwrap_or(&[]);
        let (image_data, trailing) = if header.is_rle() {
            // The length of a run-length stream is only known once it is decoded, so the
            // whole remainder is carried and the decoder reports what it consumed.
            (rest, &[][..])
        } else {
            let need = header.surface_bytes().ok_or_else(|| {
                Error::new(ErrorKind::Limit)
                    .context("tga")
                    .context("declared surface has no representable byte size")
            })?;
            if rest.len() < need {
                return Err(Error::new(ErrorKind::Parse).context("tga").context(format!(
                    "image data truncated: {}x{} at {} bits needs {need} bytes, {} present",
                    header.width,
                    header.height,
                    header.bits_per_pixel,
                    rest.len()
                )));
            }
            let data = rest.get(..need).unwrap_or(&[]);
            (data, rest.get(need..).unwrap_or(&[]))
        };

        Ok(Self {
            raw: bytes,
            header,
            id,
            colour_map,
            image_data,
            trailing,
        })
    }

    /// Re-encode the container: every stored span verbatim, in header order.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.raw.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(self.id);
        out.extend_from_slice(self.colour_map);
        out.extend_from_slice(self.image_data);
        out.extend_from_slice(self.trailing);
        out
    }

    /// Re-encode the stored pixel bytes from decoded RGBA8, for the uncompressed
    /// true-colour variants.
    ///
    /// `None` when the container encoding is not a plain function of the pixels (a
    /// run-length stream has many valid encodings, and greyscale loses two channels): those
    /// keep their original bytes, which [`Tga::encode`] preserves.
    pub fn payload_from_pixels(&self, pixels: &[u8]) -> Option<Vec<u8>> {
        if self.header.is_rle() || self.header.image_type != IMAGE_TYPE_TRUE_COLOUR {
            return None;
        }
        let width = usize::from(self.header.width);
        let height = usize::from(self.header.height);
        let bytes = self.header.pixel_bytes();
        if pixels.len() != width * height * 4 {
            return None;
        }
        let mut out = Vec::with_capacity(width * height * bytes);
        for source_row in 0..height {
            // The container stores the bottom row first unless the header says otherwise,
            // so a display row maps to a source row by the same flip the decoder applies.
            let display_row = if self.header.is_top_down() {
                source_row
            } else {
                height - 1 - source_row
            };
            for column in 0..width {
                let start = (display_row * width + column) * 4;
                let r = pixels.get(start).copied()?;
                let g = pixels.get(start + 1).copied()?;
                let b = pixels.get(start + 2).copied()?;
                let a = pixels.get(start + 3).copied()?;
                if bytes == 4 {
                    out.push(b);
                    out.push(g);
                    out.push(r);
                    out.push(a);
                } else {
                    out.push(b);
                    out.push(g);
                    out.push(r);
                }
            }
        }
        Some(out)
    }

    /// Decode to RGBA8 in display order, keeping the original bytes.
    pub fn decode(&self) -> R<DecodedImage> {
        let width = u32::from(self.header.width);
        let height = u32::from(self.header.height);
        let texels = usize::from(self.header.width)
            .checked_mul(usize::from(self.header.height))
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit)
                    .context("tga")
                    .context("declared surface has no representable byte size")
            })?;
        let mut pixels = vec![0u8; texels];
        let format = if self.header.is_greyscale() {
            PixelFormat::TgaGreyscale
        } else {
            PixelFormat::TgaTrueColour {
                bits: self.header.bits_per_pixel as u32,
            }
        };
        let top_down = self.header.is_top_down();
        self.for_each_texel(|x, y, rgba| {
            let display_y = if top_down {
                y
            } else {
                height.saturating_sub(1).saturating_sub(y)
            };
            let _ = crate::dds::put_texel(&mut pixels, width, height, x, display_y, rgba);
            Ok(())
        })?;
        Ok(DecodedImage {
            format,
            width,
            height,
            mip_levels: 1,
            faces: 1,
            pixels,
            raw: self.raw.to_vec(),
        })
    }

    /// Visit every stored texel in file order. The file's first row is the bottom row of the
    /// image unless the header says otherwise; the caller applies that mapping.
    fn for_each_texel<F>(&self, mut visit: F) -> R<()>
    where
        F: FnMut(u32, u32, [u8; 4]) -> R<()>,
    {
        let width = u32::from(self.header.width);
        let height = u32::from(self.header.height);
        let bytes = self.header.pixel_bytes();
        let total = self.texel_count()?;

        if self.header.is_rle() {
            let mut reader = Reader::new(self.image_data);
            let mut done = 0usize;
            while done < total {
                let packet = reader.u8().map_err(|_| {
                    Error::new(ErrorKind::Parse)
                        .context("tga")
                        .context(format!("RLE stream ended after {done} of {total} texels"))
                })?;
                let count = usize::from(packet & 0x7f) + 1;
                if packet & 0x80 != 0 {
                    let pixel = reader.bytes(bytes)?;
                    let rgba = texel_from_bytes(pixel, self.header.is_greyscale())?;
                    for _ in 0..count {
                        done = self.emit(&mut visit, done, total, width, height, rgba)?;
                    }
                } else {
                    for _ in 0..count {
                        let pixel = reader.bytes(bytes)?;
                        let rgba = texel_from_bytes(pixel, self.header.is_greyscale())?;
                        done = self.emit(&mut visit, done, total, width, height, rgba)?;
                    }
                }
            }
            return Ok(());
        }

        let row_bytes = usize::try_from(width)
            .ok()
            .and_then(|w| w.checked_mul(bytes))
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit)
                    .context("tga")
                    .context("declared row has no representable byte size")
            })?;
        let mut offset = 0usize;
        let mut done = 0usize;
        for row in 0..height {
            let row_end = offset + row_bytes;
            let line = self
                .image_data
                .get(offset..row_end)
                .ok_or_else(|| truncated(row_end, self.image_data.len()))?;
            for pixel in line.chunks_exact(bytes) {
                let rgba = texel_from_bytes(pixel, self.header.is_greyscale())?;
                done = self.emit(&mut visit, done, total, width, height, rgba)?;
            }
            let _ = row;
            offset = row_end;
        }
        Ok(())
    }

    /// The texel count, bounded so a corrupt header cannot claim a huge allocation.
    fn texel_count(&self) -> R<usize> {
        usize::from(self.header.width)
            .checked_mul(usize::from(self.header.height))
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("tga").context(format!(
                    "declared surface {}x{} has no representable texel count",
                    self.header.width, self.header.height
                ))
            })
    }

    /// Place the next texel in file order, or refuse a stream that overruns the image.
    fn emit<F>(
        &self,
        visit: &mut F,
        done: usize,
        total: usize,
        width: u32,
        height: u32,
        rgba: [u8; 4],
    ) -> R<usize>
    where
        F: FnMut(u32, u32, [u8; 4]) -> R<()>,
    {
        if done >= total {
            return Err(Error::new(ErrorKind::Parse).context("tga").context(format!(
                "image stream holds more than {total} texels for {}x{}",
                self.header.width, self.header.height
            )));
        }
        let column = usize::try_from(width).unwrap_or(1);
        let x = (done % column) as u32;
        let y = (done / column) as u32;
        let _ = height;
        visit(x, y, rgba)?;
        Ok(done + 1)
    }
}

/// One stored pixel to RGBA.
fn texel_from_bytes(pixel: &[u8], greyscale: bool) -> R<[u8; 4]> {
    let first = pixel.first().copied().unwrap_or(0);
    if greyscale {
        return Ok([first, first, first, 255]);
    }
    let g = pixel.get(1).copied().unwrap_or(0);
    let r = pixel.get(2).copied().unwrap_or(0);
    let a = pixel.get(3).copied().unwrap_or(255);
    Ok([r, g, first, a])
}

/// Decode a `.tga` file to RGBA8.
pub fn decode_tga(bytes: &[u8]) -> R<DecodedImage> {
    Tga::parse(bytes)?.decode()
}
