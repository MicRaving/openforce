// SPDX-License-Identifier: GPL-3.0-or-later
//! The DirectDraw Surface container — header, format selection, decode to RGBA8.
//!
//! The corpus is 4,421 `.dds` files, all with a plain 128-byte header and one of four pixel
//! formats: `DXT1` (2,531), `DXT3` (1,563), `DXT5` (256) and uncompressed 32-bit true colour
//! (71 — the masks are `R=0x00ff0000, G=0x0000ff00, B=0x000000ff`, with the alpha mask
//! present in 7 of them). Every header word is kept verbatim so the container re-encodes
//! byte-identically, including the writer quirks the census found:
//!
//! * 1,223 files carry `caps3 = "DDSX"` with `caps4`/`reserved2` set to `0xffffffff`;
//! * 446 `DXT3` files carry `rgb_bit_count = 256`, which the format leaves unused;
//! * `pitch_or_linear_size` is **not** the mip-0 size and must not be trusted for sizing —
//!   a 256×256 DXT1 declares 128 where the surface needs 32,768;
//! * `mip_map_count = 0` means one surface (320 files), as in the DirectX convention;
//! * two files (`landscape_lake_cube.dds`, `water\cube.dds`) set `DDSCAPS2_CUBEMAP` and
//!   store six faces.

use crate::bytes::Reader;
use crate::{DecodedImage, PixelFormat};
use sf_core::error::{Error, ErrorKind, R};

/// The magic every DirectDraw Surface file starts with.
pub const MAGIC: [u8; 4] = *b"DDS ";

/// Bytes before the first pixel: the magic plus the 124-byte header.
pub const HEADER_BYTES: usize = 128;

/// The DX10 extended header, present when the pixel format FourCC is `DX10`.
pub const DX10_HEADER_BYTES: usize = 20;

/// The header size the format requires (`dwSize`).
const HEADER_SIZE_FIELD: u32 = 124;

/// `DDPF_FOURCC`.
const DDPF_FOURCC: u32 = 0x0000_0004;
/// `DDPF_RGB`.
const DDPF_RGB: u32 = 0x0000_0040;
/// `DDPF_LUMINANCE` / `DDPF_PALETTEINDEXED`, neither of which this build decodes.
const DDPF_NOT_TRUE_COLOUR: u32 = 0x0002_0002;
/// `DDSCAPS2_CUBEMAP`.
const DDSCAPS2_CUBEMAP: u32 = 0x0000_0200;

/// Faces stored when `DDSCAPS2_CUBEMAP` is set.
const CUBE_FACES: u32 = 6;

/// A sanity bound, not a format limit: the largest the corpus carries is 2048 and the
/// renderer needs far less head room than this.
const MAX_DIMENSION: u32 = 1 << 15;

/// A sanity bound on the mip chain; the corpus maximum is 12.
pub(crate) const MAX_MIP_LEVELS: u32 = 32;

/// A sanity bound on one decoded surface: 2^28 texels is 1 GiB of RGBA8. The payload check
/// in [`Dds::decode`] is what normally bounds allocation; this is the second line.
const MAX_SURFACE_TEXELS: usize = 1 << 28;

/// Bytes per DXT block, by codec.
fn block_bytes(format: PixelFormat) -> Option<usize> {
    match format {
        PixelFormat::Bc1 => Some(8),
        PixelFormat::Bc2 | PixelFormat::Bc3 => Some(16),
        _ => None,
    }
}

/// The 32-byte pixel-format block: what the texels actually are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DdsPixelFormat {
    pub size: u32,
    pub flags: u32,
    pub four_cc: [u8; 4],
    pub rgb_bit_count: u32,
    /// R, G, B, A masks; a zero mask means the channel is absent.
    pub masks: [u32; 4],
}

impl DdsPixelFormat {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.four_cc);
        out.extend_from_slice(&self.rgb_bit_count.to_le_bytes());
        for mask in self.masks {
            out.extend_from_slice(&mask.to_le_bytes());
        }
        out
    }

    /// The FourCC as text when it is printable, else as hex.
    pub fn four_cc_label(&self) -> String {
        label_four_cc(&self.four_cc)
    }
}

/// The DX10 extended header, carried verbatim (this build does not decode it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dx10Header {
    pub dxgi_format: u32,
    pub resource_dimension: u32,
    pub misc_flags: u32,
    pub array_size: u32,
    pub misc_flags2: u32,
}

impl Dx10Header {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader::new(bytes);
        Some(Self {
            dxgi_format: reader.u32().ok()?,
            resource_dimension: reader.u32().ok()?,
            misc_flags: reader.u32().ok()?,
            array_size: reader.u32().ok()?,
            misc_flags2: reader.u32().ok()?,
        })
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(DX10_HEADER_BYTES);
        out.extend_from_slice(&self.dxgi_format.to_le_bytes());
        out.extend_from_slice(&self.resource_dimension.to_le_bytes());
        out.extend_from_slice(&self.misc_flags.to_le_bytes());
        out.extend_from_slice(&self.array_size.to_le_bytes());
        out.extend_from_slice(&self.misc_flags2.to_le_bytes());
        out
    }
}

/// The whole 124-byte header, every word preserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DdsHeader {
    pub size: u32,
    pub flags: u32,
    pub height: u32,
    pub width: u32,
    pub pitch_or_linear_size: u32,
    pub depth: u32,
    pub mip_map_count: u32,
    pub reserved1: [u32; 11],
    pub pixel_format: DdsPixelFormat,
    pub caps: u32,
    pub caps2: u32,
    pub caps3: u32,
    pub caps4: u32,
    pub reserved2: u32,
    /// Present only when the pixel format FourCC is `DX10`.
    pub dx10: Option<Dx10Header>,
}

impl DdsHeader {
    /// The number of mip surfaces: the declared count, or one when the field is zero.
    pub fn mip_levels(&self) -> u32 {
        if self.mip_map_count == 0 {
            1
        } else {
            self.mip_map_count
        }
    }

    /// Whether the header declares a cube map.
    pub fn is_cube_map(&self) -> bool {
        self.caps2 & DDSCAPS2_CUBEMAP != 0
    }

    /// Faces stored: six for a cube map, one otherwise.
    pub fn faces(&self) -> u32 {
        if self.is_cube_map() {
            CUBE_FACES
        } else {
            1
        }
    }

    /// The nonstandard marker the corpus writer leaves in `caps3`.
    pub fn has_ddsx_marker(&self) -> bool {
        self.caps3.to_le_bytes() == *b"DDSX"
    }

    /// The 124 bytes (144 with a DX10 header), exactly as read.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_BYTES + DX10_HEADER_BYTES);
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.pitch_or_linear_size.to_le_bytes());
        out.extend_from_slice(&self.depth.to_le_bytes());
        out.extend_from_slice(&self.mip_map_count.to_le_bytes());
        for word in self.reserved1 {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&self.pixel_format.encode());
        out.extend_from_slice(&self.caps.to_le_bytes());
        out.extend_from_slice(&self.caps2.to_le_bytes());
        out.extend_from_slice(&self.caps3.to_le_bytes());
        out.extend_from_slice(&self.caps4.to_le_bytes());
        out.extend_from_slice(&self.reserved2.to_le_bytes());
        if let Some(dx10) = &self.dx10 {
            out.extend_from_slice(&dx10.encode());
        }
        out
    }
}

/// A parsed `.dds`: the header, the pixel payload and the original bytes.
///
/// `payload` is everything after the header, verbatim — the mip chain plus any trailing
/// bytes — so re-encoding loses nothing.
#[derive(Clone, Copy, Debug)]
pub struct Dds<'a> {
    pub raw: &'a [u8],
    pub header: DdsHeader,
    pub payload: &'a [u8],
}

/// The FourCC as text when printable, else as two hex words.
pub fn label_four_cc(four_cc: &[u8]) -> String {
    let printable = four_cc.iter().all(|b| b.is_ascii_graphic());
    if printable && !four_cc.is_empty() {
        String::from_utf8_lossy(four_cc).into_owned()
    } else {
        four_cc.iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn truncated(need: usize, have: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context("dds")
        .context(format!("truncated: need {need} bytes, have {have}"))
}

impl<'a> Dds<'a> {
    /// Parse the container. The header is validated as far as the format allows; the pixel
    /// format is only resolved by [`Dds::pixel_format`], because an unknown FourCC is a
    /// decode error that must name the format rather than a parse failure.
    pub fn parse(bytes: &'a [u8]) -> R<Self> {
        if bytes.len() < HEADER_BYTES {
            return Err(truncated(HEADER_BYTES, bytes.len()));
        }
        if bytes.get(..4) != Some(MAGIC.as_slice()) {
            return Err(Error::new(ErrorKind::Parse)
                .context("dds")
                .context(format!("bad magic: expected {:02x?}", MAGIC)));
        }
        let header = Self::parse_header(bytes)?;
        let data_start = HEADER_BYTES
            + if header.dx10.is_some() {
                DX10_HEADER_BYTES
            } else {
                0
            };
        let payload = bytes.get(data_start..).unwrap_or(&[]);
        Ok(Self {
            raw: bytes,
            header,
            payload,
        })
    }

    fn parse_header(bytes: &[u8]) -> R<DdsHeader> {
        let mut reader = Reader::new(bytes);
        reader.bytes(4)?; // magic
        let size = reader.u32()?;
        if size != HEADER_SIZE_FIELD {
            return Err(Error::new(ErrorKind::Parse).context("dds").context(format!(
                "bad header size {size}, expected {HEADER_SIZE_FIELD}"
            )));
        }
        let flags = reader.u32()?;
        let height = reader.u32()?;
        let width = reader.u32()?;
        let pitch_or_linear_size = reader.u32()?;
        let depth = reader.u32()?;
        let mip_map_count = reader.u32()?;
        let mut reserved1 = [0u32; 11];
        for slot in reserved1.iter_mut() {
            *slot = reader.u32()?;
        }

        let pf_size = reader.u32()?;
        let pf_flags = reader.u32()?;
        let mut four_cc = [0u8; 4];
        for slot in four_cc.iter_mut() {
            *slot = reader.u8()?;
        }
        let rgb_bit_count = reader.u32()?;
        let mut masks = [0u32; 4];
        for slot in masks.iter_mut() {
            *slot = reader.u32()?;
        }
        let caps = reader.u32()?;
        let caps2 = reader.u32()?;
        let caps3 = reader.u32()?;
        let caps4 = reader.u32()?;
        let reserved2 = reader.u32()?;

        let dx10 = if pf_flags & DDPF_FOURCC != 0 && four_cc == *b"DX10" {
            Some(
                Dx10Header::parse(reader.bytes(DX10_HEADER_BYTES)?)
                    .ok_or_else(|| truncated(DX10_HEADER_BYTES, DX10_HEADER_BYTES))?,
            )
        } else {
            None
        };

        Ok(DdsHeader {
            size,
            flags,
            height,
            width,
            pitch_or_linear_size,
            depth,
            mip_map_count,
            reserved1,
            pixel_format: DdsPixelFormat {
                size: pf_size,
                flags: pf_flags,
                four_cc,
                rgb_bit_count,
                masks,
            },
            caps,
            caps2,
            caps3,
            caps4,
            reserved2,
            dx10,
        })
    }

    /// The pixel encoding, or an error naming what the header declared.
    pub fn pixel_format(&self) -> R<PixelFormat> {
        let pf = &self.header.pixel_format;
        if pf.flags & DDPF_FOURCC != 0 {
            match pf.four_cc {
                [b'D', b'X', b'T', b'1'] => Ok(PixelFormat::Bc1),
                [b'D', b'X', b'T', b'3'] => Ok(PixelFormat::Bc2),
                [b'D', b'X', b'T', b'5'] => Ok(PixelFormat::Bc3),
                [b'D', b'X', b'1', b'0'] => {
                    match &self.header.dx10 {
                        Some(dx10) => Err(Error::new(ErrorKind::Unsupported)
                            .context("dds")
                            .context(format!(
                                "DX10 header (dxgi format 0x{:08x}) is not decoded by this build",
                                dx10.dxgi_format
                            ))),
                        None => Err(Error::new(ErrorKind::Parse)
                            .context("dds")
                            .context("DX10 FourCC without a DX10 header")),
                    }
                }
                _ => Err(Error::new(ErrorKind::Unsupported)
                    .context("dds")
                    .context(format!("unknown FourCC '{}'", label_four_cc(&pf.four_cc)))),
            }
        } else if pf.flags & DDPF_RGB != 0 && pf.flags & DDPF_NOT_TRUE_COLOUR == 0 {
            match pf.rgb_bit_count {
                16 | 24 | 32 => Ok(PixelFormat::Masked {
                    bits: pf.rgb_bit_count,
                }),
                other => Err(Error::new(ErrorKind::Unsupported)
                    .context("dds")
                    .context(format!(
                        "uncompressed true colour of {other} bits per pixel"
                    ))),
            }
        } else {
            Err(Error::new(ErrorKind::Unsupported)
                .context("dds")
                .context(format!(
                    "pixel format flags 0x{:08x} (FourCC 0x{:08x}) are not true colour",
                    pf.flags,
                    u32::from_le_bytes(pf.four_cc)
                )))
        }
    }

    /// Dimensions of one mip level, clamped as the format requires.
    pub fn mip_dimensions(&self, level: u32) -> Option<(u32, u32)> {
        if level >= self.header.mip_levels() {
            return None;
        }
        let width = (self.header.width >> level).max(1);
        let height = (self.header.height >> level).max(1);
        Some((width, height))
    }

    /// Bytes one surface (one mip level of one face) occupies in the payload.
    pub fn surface_bytes(&self, level: u32) -> Option<usize> {
        let (width, height) = self.mip_dimensions(level)?;
        surface_bytes_for(width, height, self.pixel_format().ok()?)
    }

    /// Bytes the whole mip chain of every face occupies.
    pub fn total_surface_bytes(&self) -> R<u64> {
        let format = self.pixel_format()?;
        let mut total: u64 = 0;
        for level in 0..self.header.mip_levels() {
            let (width, height) = self
                .mip_dimensions(level)
                .ok_or_else(|| missing_level(level))?;
            let bytes = surface_bytes_for(width, height, format)
                .ok_or_else(|| surface_overflow(width, height))?;
            total = total.saturating_add(bytes as u64);
        }
        Ok(total.saturating_mul(u64::from(self.header.faces())))
    }

    /// Re-encode the container: the header byte-for-byte, then the payload byte-for-byte.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_BYTES + self.payload.len());
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(self.payload);
        out
    }

    /// Decode mip 0 of the first face to RGBA8, keeping the original bytes.
    pub fn decode(&self) -> R<DecodedImage> {
        let format = self.pixel_format()?;
        let width = self.header.width;
        let height = self.header.height;
        if width == 0 || height == 0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("dds")
                .context(format!("zero dimension {width}x{height}")));
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(Error::new(ErrorKind::Limit).context("dds").context(format!(
                "dimension {width}x{height} exceeds the {MAX_DIMENSION}-texel bound"
            )));
        }
        let levels = self.header.mip_levels();
        if levels > MAX_MIP_LEVELS {
            return Err(Error::new(ErrorKind::Limit).context("dds").context(format!(
                "{levels} mip levels exceeds the {MAX_MIP_LEVELS}-level bound"
            )));
        }
        if self.header.depth > 1 {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("dds")
                .context(format!("volume texture (depth {})", self.header.depth)));
        }

        let needed = self.total_surface_bytes()?;
        if needed > self.payload.len() as u64 {
            return Err(Error::new(ErrorKind::Parse).context("dds").context(format!(
                "pixel data truncated: {width}x{height} with {levels} level(s) needs \
                     {needed} bytes, {} present",
                self.payload.len()
            )));
        }

        let mut pixels = surface_buffer(width, height).ok_or_else(|| {
            Error::new(ErrorKind::Limit)
                .context("dds")
                .context(format!("surface {width}x{height} exceeds the texel bound"))
        })?;
        let surface = surface_bytes_for(width, height, format)
            .ok_or_else(|| surface_overflow(width, height))?;
        let data = self
            .payload
            .get(..surface)
            .ok_or_else(|| truncated(surface, self.payload.len()))?;

        match format {
            PixelFormat::Bc1 => {
                decode_blocks(data, width, height, 8, crate::dxt::bc1_block, &mut pixels)?
            }
            PixelFormat::Bc2 => {
                decode_blocks(data, width, height, 16, crate::dxt::bc2_block, &mut pixels)?
            }
            PixelFormat::Bc3 => {
                decode_blocks(data, width, height, 16, crate::dxt::bc3_block, &mut pixels)?
            }
            PixelFormat::Masked { bits } => decode_masked(
                data,
                width,
                height,
                bits,
                &self.header.pixel_format.masks,
                &mut pixels,
            )?,
            _ => {
                return Err(Error::new(ErrorKind::Unsupported)
                    .context("dds")
                    .context("pixel format is not a DDS one"))
            }
        }

        Ok(DecodedImage {
            format,
            width,
            height,
            mip_levels: levels,
            faces: self.header.faces(),
            pixels,
            raw: self.raw.to_vec(),
        })
    }
}

/// Decode a `.dds` file to mip 0 of the first face, as RGBA8.
pub fn decode_dds(bytes: &[u8]) -> R<DecodedImage> {
    Dds::parse(bytes)?.decode()
}

fn missing_level(level: u32) -> Error {
    Error::new(ErrorKind::Internal)
        .context("dds")
        .context(format!("mip level {level} is not in range"))
}

fn surface_overflow(width: u32, height: u32) -> Error {
    Error::new(ErrorKind::Limit).context("dds").context(format!(
        "surface {width}x{height} has no representable byte size"
    ))
}

/// Bytes one uncompressed surface of `bits` bits per pixel occupies.
fn bytes_per_pixel(bits: u32) -> Option<usize> {
    match bits {
        16 | 24 | 32 => Some((bits / 8) as usize),
        _ => None,
    }
}

/// Bytes one surface of a format occupies.
fn surface_bytes_for(width: u32, height: u32, format: PixelFormat) -> Option<usize> {
    match format {
        PixelFormat::Bc1 | PixelFormat::Bc2 | PixelFormat::Bc3 => {
            let blocks_x = width.div_ceil(crate::dxt::BLOCK_WIDTH);
            let blocks_y = height.div_ceil(crate::dxt::BLOCK_WIDTH);
            usize::try_from(blocks_x)
                .ok()?
                .checked_mul(usize::try_from(blocks_y).ok()?)?
                .checked_mul(block_bytes(format)?)
        }
        PixelFormat::Masked { bits } => usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?
            .checked_mul(bytes_per_pixel(bits)?),
        _ => None,
    }
}

/// A zeroed RGBA8 surface, bounded so a corrupt header cannot claim a huge allocation.
fn surface_buffer(width: u32, height: u32) -> Option<Vec<u8>> {
    let texels = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?;
    if texels > MAX_SURFACE_TEXELS {
        return None;
    }
    Some(vec![0u8; texels.checked_mul(4)?])
}

/// Write one RGBA texel, clipped to the surface. Returns whether it landed.
///
/// The arithmetic cannot overflow: every caller has validated the dimensions against
/// [`MAX_DIMENSION`] and allocated exactly `width * height * 4` bytes, so on any platform
/// that could hold the buffer `y * width + x` is a valid texel index.
pub(crate) fn put_texel(
    out: &mut [u8],
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    rgba: [u8; 4],
) -> bool {
    if x >= width || y >= height {
        return false;
    }
    let start = ((y as usize) * (width as usize) + x as usize) * 4;
    match out.get_mut(start..start + 4) {
        Some(slot) => {
            slot.copy_from_slice(&rgba);
            true
        }
        None => false,
    }
}

/// Place one decoded block's texels, clipped to the surface.
fn put_block(
    out: &mut [u8],
    width: u32,
    height: u32,
    origin_x: u32,
    origin_y: u32,
    texels: &[[u8; 4]; crate::dxt::BLOCK_PIXELS],
) {
    for ty in 0..crate::dxt::BLOCK_WIDTH {
        let y = origin_y + ty;
        if y >= height {
            break;
        }
        let row = (y as usize) * (width as usize);
        for tx in 0..crate::dxt::BLOCK_WIDTH {
            let x = origin_x + tx;
            if x >= width {
                break;
            }
            let index = (ty as usize) * 4 + tx as usize;
            let start = (row + x as usize) * 4;
            if let (Some(rgba), Some(slot)) = (texels.get(index), out.get_mut(start..start + 4)) {
                slot.copy_from_slice(rgba);
            }
        }
    }
}

/// Walk a compressed surface's block grid, decoding each block into `out`.
pub(crate) fn decode_blocks<F>(
    data: &[u8],
    width: u32,
    height: u32,
    bytes: usize,
    mut block: F,
    out: &mut [u8],
) -> R<()>
where
    F: FnMut(&[u8]) -> Option<[[u8; 4]; crate::dxt::BLOCK_PIXELS]>,
{
    let blocks_x = width.div_ceil(crate::dxt::BLOCK_WIDTH);
    let blocks_y = height.div_ceil(crate::dxt::BLOCK_WIDTH);
    let mut offset = 0usize;
    for block_y in 0..blocks_y {
        for block_x in 0..blocks_x {
            let end = offset.saturating_add(bytes);
            let raw = data
                .get(offset..end)
                .ok_or_else(|| truncated(end, data.len()))?;
            let texels = block(raw).ok_or_else(|| truncated(end, data.len()))?;
            put_block(
                out,
                width,
                height,
                block_x * crate::dxt::BLOCK_WIDTH,
                block_y * crate::dxt::BLOCK_WIDTH,
                &texels,
            );
            offset = end;
        }
    }
    Ok(())
}

/// Where a channel sits in a pixel and how many bits it uses.
fn channel_layout(mask: u32, pixel_bits: u32) -> Option<(u32, u32)> {
    if mask == 0 {
        return None;
    }
    let shift = mask.trailing_zeros();
    let width = mask.count_ones();
    if shift + width > pixel_bits || width > 8 {
        return None;
    }
    Some((shift, width))
}

/// Scale an extracted channel to 8 bits, rounding half up.
fn expand_channel(value: u32, width: u32) -> u8 {
    if width == 0 {
        return 0;
    }
    let max = (1u32 << width) - 1;
    ((value * 255 + max / 2) / max) as u8
}

/// The inverse of [`decode_masked`] for the 8-bit-wide masks the corpus uses.
///
/// Returns `None` when a channel is not a whole byte wide, because then the quantisation is
/// lossy and the container bytes cannot be reproduced from pixels alone.
pub fn encode_masked_surface(pixels: &[u8], masks: [u32; 4], bits: u32) -> Option<Vec<u8>> {
    let bytes = bytes_per_pixel(bits)?;
    let mut layouts = [(0u32, 0u32); 4];
    for (i, layout) in layouts.iter_mut().enumerate() {
        let mask = masks.get(i).copied()?;
        if mask != 0 {
            let (shift, width) = channel_layout(mask, bits)?;
            if width != 8 {
                return None;
            }
            *layout = (shift, 255);
        }
    }
    let mut out = Vec::with_capacity(pixels.len() / 4 * bytes);
    for texel in pixels.as_chunks::<4>().0 {
        let [r, g, b, a] = *texel;
        let mut pixel: u32 = 0;
        for (channel, value) in [r, g, b, a].iter().enumerate() {
            let (shift, scale) = layouts.get(channel).copied()?;
            if scale == 0 {
                continue;
            }
            pixel |= u32::from(*value) << shift;
        }
        for i in 0..bytes {
            out.push((pixel >> (8 * i)) as u8);
        }
    }
    Some(out)
}

/// Decode an uncompressed true-colour surface through the header's channel masks.
fn decode_masked(
    data: &[u8],
    width: u32,
    height: u32,
    bits: u32,
    masks: &[u32; 4],
    out: &mut [u8],
) -> R<()> {
    let bytes = bytes_per_pixel(bits).ok_or_else(|| {
        Error::new(ErrorKind::Unsupported)
            .context("dds")
            .context(format!("uncompressed true colour of {bits} bits per pixel"))
    })?;
    let mut layouts: [(u32, u32); 4] = [(0, 0); 4];
    for (i, mask) in masks.iter().enumerate() {
        match channel_layout(*mask, bits) {
            Some((shift, width)) => {
                if let Some(slot) = layouts.get_mut(i) {
                    *slot = (shift, width);
                }
            }
            None => {
                if *mask != 0 {
                    return Err(Error::new(ErrorKind::Schema)
                        .context("dds")
                        .context(format!(
                            "channel mask 0x{mask:08x} does not fit {bits} bits per pixel"
                        )));
                }
            }
        }
    }
    // R, G and B must be present; a missing A means opaque (the DirectX convention).
    for required in 0..3 {
        if layouts.get(required).copied().unwrap_or((0, 0)).1 == 0 {
            let names = ["R", "G", "B", "A"];
            let name = names.get(required).copied().unwrap_or("channel");
            return Err(Error::new(ErrorKind::Schema)
                .context("dds")
                .context(format!("no {name} channel mask")));
        }
    }

    let row_bytes = usize::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(bytes))
        .ok_or_else(|| surface_overflow(width, height))?;
    let mut offset = 0usize;
    for y in 0..height {
        let line = data
            .get(offset..offset + row_bytes)
            .ok_or_else(|| truncated(offset + row_bytes, data.len()))?;
        for (x, chunk) in line.chunks_exact(bytes).enumerate() {
            let mut pixel: u32 = 0;
            for (i, byte) in chunk.iter().enumerate() {
                pixel |= u32::from(*byte) << (8 * i);
            }
            let mut rgba = [0u8; 4];
            for (channel, slot) in rgba.iter_mut().enumerate() {
                let (shift, width) = layouts.get(channel).copied().unwrap_or((0, 0));
                if channel == 3 && width == 0 {
                    *slot = 255;
                    continue;
                }
                let value = (pixel >> shift) & ((1u32 << width) - 1);
                *slot = expand_channel(value, width);
            }
            put_texel(out, width, height, x as u32, y, rgba);
        }
        offset += row_bytes;
    }
    Ok(())
}

/// The pixel format of a DDS file, without decoding it (for tooling and the census).
pub fn probe_pixel_format(bytes: &[u8]) -> R<PixelFormat> {
    Dds::parse(bytes)?.pixel_format()
}
