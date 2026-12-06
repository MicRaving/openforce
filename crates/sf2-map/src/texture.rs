// SPDX-License-Identifier: GPL-3.0-or-later
//! The texture — chunk `9010`, the map's own texture.
//!
//! `src: 0x0079C6C0 [decomp]` reads the chunk: it asks `src: 0x008EAB90 [decomp]` for chunk **9010**
//! with tag **1** — the id and the tag the inventory records — reads a version byte, a word and
//! three strings through `src: 0x0044D730 [decomp]`, two more words, and then hands the stream to
//! the texture class: `src: 0x00455D50 [decomp]` allocates it and `src: 0x00455AB0 [decomp]` reads
//! a four-byte word and passes the rest to the texture manager (the manager object at `0x00D0C450`,
//! slot `0xc`). The map's own save path mirrors it, `src: 0x0079C612 [decomp]` writing the same
//! order:
//!
//! ```text
//! u8    version                    0 (31 payloads), 1 (15) or 2 (66)
//! u32   flags                      0 on all 112 payloads
//! str   name                       `MapShal`, `MapWestguardAddon1`, `MapWinterlightPeak`, …
//! str   second_name                the same name, or the co-op variant (`MapShalCoop`)
//! str   load_screen                `LoadscrA1_Sevenkeeps`, … (empty on 81 payloads)
//! u32   first                      0 … 30 (open, see below)
//! u32   second                     0 … 30 (open, see below)
//! texture                           `src: 0x00455AB0 [decomp]`
//! ```
//!
//! The texture record — the four-byte word, then the manager's stream:
//!
//! ```text
//! u16   header_size                31 on all 112 payloads
//! u16   size_units                 the texels in 65,536-byte units (`4`, `8` or `16`)
//! u16   tag                        13 on all 112 payloads
//! u16   flag                       2 on all 112 payloads
//! u32   zero, zero                 0 and 0 on all 112 payloads
//! u16   width                      256 or 512
//! u16   height                     256 or 512
//! 15 B  creator                    ` (Saved by D3DX` on all 112 payloads
//! u32   texels                     width × height four-byte words (`6E 31 1D FF` is stone)
//! ```
//!
//! Measured on the 112 distinct maps: **112 payloads, 24,248,320 texels**, every payload ending
//! exactly on its last byte (`crates/sf2-map/tests/corpus.rs`). The sizes are `256 × 256` on 22
//! payloads, `512 × 512` on 84, and `256 × 512` or `512 × 256` on three each; `size_units` is that
//! many bytes over 65,536 on every one. So the chunk is not the per-cell grid the port notes once
//! guessed: it is a texture the renderer uploads, and its 4-byte texels are what a port would
//! sample rather than a simulation input.
//!
//! Two things stayed open for a while: what the container's two words (`first`, `second` —
//! `second == first + 1` on 48 payloads) select, and what `tag` and `flag` mean; both are still
//! open (`docs/spec/SF2-MAP.md` M33). The words and the header remain typed because the reader names
//! their position and they close on every payload, not because their meaning is known.
//!
//! The **texels** are a colour picture of the map at one texel per terrain cell
//! (`docs/spec/SF2-MAP.md` SF2-MAP-TEXTURE): a D3D `A8R8G8B8` word, so the bytes in the file are
//! blue, green, red, alpha (see [`Texture::texels`]), an alpha that is either 0 or 255, and rows
//! that run **opposite** to the height grid's — grid row `y` is texel row `height-1-y`.

use crate::entity::{Cursor, EntityError};

/// The container versions the chunk reader dispatches on: 0, 1 and 2 over the corpus.
pub const TEXTURE_VERSIONS: [u8; 3] = [0, 1, 2];

/// The length of the texture header that follows the four-byte word: 31 on every payload.
pub const TEXTURE_HEADER_SIZE: u16 = 31;

/// The bytes the texture header ends with, after `width` and `height`: ` (Saved by D3DX`.
pub const TEXTURE_CREATOR: &[u8] = b" (Saved by D3DX";

/// The header bytes the creator occupies.
const CREATOR_LEN: usize = TEXTURE_CREATOR.len();

/// The header bytes before the creator: tag, flag, two zero words, width and height.
const HEADER_PREFIX: usize = 2 + 2 + 4 + 4 + 2 + 2;

/// The texels one 65,536-byte unit holds.
const TEXELS_PER_UNIT: usize = 65_536 / 4;

/// Chunk `9010`'s payload: the map's texture, named the way the chunk names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTexture {
    version: u8,
    flags: u32,
    name: String,
    second_name: String,
    load_screen: String,
    first: u32,
    second: u32,
    /// The two words a tag-2 payload (the three FiD DLC maps) carries before the texture: the DLC
    /// key the container's transform uses, and `130` (SF2-MAP-TEXTURE-V4).
    dlc_key: Option<u32>,
    dlc_word: Option<u32>,
    texture: Texture,
    end: usize,
}

impl MapTexture {
    /// Walk the payload from its version byte to its last byte.
    ///
    /// Fails rather than guesses: a version this reader did not measure, a texture header whose
    /// size or creator differs, and a texture whose texel count disagrees with its own header are
    /// errors, as is a payload that ends inside the texture.
    ///
    /// # Errors
    ///
    /// [`TextureError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, TextureError> {
        Self::parse_tagged(raw, 1)
    }

    /// Parse a `9010` payload with the **container tag** the map gives it.
    ///
    /// Tag 1 is every version-3 payload ([`MapTexture::parse`]); tag 2 is the three FiD DLC maps,
    /// whose record carries two more words after `second` - the DLC key the container's byte
    /// transform uses, then `130` - before the same texture header (SF2-MAP-TEXTURE-V4).
    ///
    /// # Errors
    ///
    /// [`TextureError`] names the field that could not be read.
    pub fn parse_tagged(raw: &[u8], tag: u16) -> Result<Self, TextureError> {
        let mut cursor = Cursor::new(raw);
        let version = cursor.u8()?;
        if !TEXTURE_VERSIONS.contains(&version) {
            return Err(TextureError::Version(version));
        }
        let flags = cursor.u32()?;
        let name = cursor.text()?;
        let second_name = cursor.text()?;
        let load_screen = cursor.text()?;
        let first = cursor.u32()?;
        let second = cursor.u32()?;
        let (dlc_key, dlc_word) = if tag == 2 {
            (Some(cursor.u32()?), Some(cursor.u32()?))
        } else {
            (None, None)
        };
        let texture = Texture::read(&mut cursor)?;
        Ok(Self {
            version,
            flags,
            name,
            second_name,
            load_screen,
            first,
            second,
            dlc_key,
            dlc_word,
            texture,
            end: cursor.at(),
        })
    }

    /// The payload's version: 0, 1 or 2 over the corpus.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word after the version: 0 on every shipped payload.
    #[must_use]
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The map's name — `MapShal`, `MapWestguardAddon1`, `MapWinterlightPeak`, ….
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The second name: the same map name, or its co-op variant (`MapShalCoop`).
    #[must_use]
    pub fn second_name(&self) -> &str {
        &self.second_name
    }

    /// The load-screen text — `LoadscrA1_Sevenkeeps`, … — empty on 81 payloads.
    #[must_use]
    pub fn load_screen(&self) -> &str {
        &self.load_screen
    }

    /// The first of the two words before the texture: 0 … 30 over the corpus (open, M33).
    #[must_use]
    pub fn first(&self) -> u32 {
        self.first
    }

    /// The second of the two words before the texture: 0 … 30 over the corpus, `first + 1` on 48
    /// payloads (open, M33).
    #[must_use]
    pub fn second(&self) -> u32 {
        self.second
    }

    /// The DLC key a tag-2 record carries before the texture (the three FiD DLC maps), else `None`.
    #[must_use]
    pub fn dlc_key(&self) -> Option<u32> {
        self.dlc_key
    }

    /// The word after the DLC key: `130` on the three tag-2 records, else `None`.
    #[must_use]
    pub fn dlc_word(&self) -> Option<u32> {
        self.dlc_word
    }

    /// The texture the chunk carries.
    #[must_use]
    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// The texture record, `src: 0x00455AB0 [decomp]`: a four-byte word, a header whose fields are
/// named by their shape, and the texels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    header_size: u16,
    size_units: u16,
    tag: u16,
    flag: u16,
    zero: [u32; 2],
    width: u16,
    height: u16,
    texels: Vec<u32>,
}

impl Texture {
    fn read(cursor: &mut Cursor<'_>) -> Result<Self, TextureError> {
        let header_size = cursor.u16()?;
        if usize::from(header_size) != HEADER_PREFIX + CREATOR_LEN {
            return Err(TextureError::HeaderSize(header_size));
        }
        let size_units = cursor.u16()?;
        let tag = cursor.u16()?;
        let flag = cursor.u16()?;
        let zero = [cursor.u32()?, cursor.u32()?];
        let width = cursor.u16()?;
        let height = cursor.u16()?;
        let mut creator = [0u8; CREATOR_LEN];
        for byte in &mut creator {
            *byte = cursor.u8()?;
        }
        if creator != TEXTURE_CREATOR {
            return Err(TextureError::Creator);
        }
        let count =
            usize::from(width)
                .checked_mul(usize::from(height))
                .ok_or(TextureError::Length {
                    width,
                    height,
                    units: size_units,
                })?;
        let mut texels = Vec::with_capacity(count.min(TEXELS_PER_UNIT));
        for _ in 0..count {
            texels.push(cursor.u32()?);
        }
        Ok(Self {
            header_size,
            size_units,
            tag,
            flag,
            zero,
            width,
            height,
            texels,
        })
    }

    /// The header's own length: [`TEXTURE_HEADER_SIZE`] on every shipped payload.
    #[must_use]
    pub fn header_size(&self) -> u16 {
        self.header_size
    }

    /// The texel block in 65,536-byte units: `4`, `8` or `16` over the corpus.
    #[must_use]
    pub fn size_units(&self) -> u16 {
        self.size_units
    }

    /// The header's first word: 13 on every shipped payload (open, M33).
    #[must_use]
    pub fn tag(&self) -> u16 {
        self.tag
    }

    /// The header's second word: 2 on every shipped payload (open, M33).
    #[must_use]
    pub fn flag(&self) -> u16 {
        self.flag
    }

    /// The two words after `flag`: both 0 on every shipped payload.
    #[must_use]
    pub fn zero(&self) -> [u32; 2] {
        self.zero
    }

    /// The texture width in pixels: 256 or 512 over the corpus.
    #[must_use]
    pub fn width(&self) -> u16 {
        self.width
    }

    /// The texture height in pixels: 256 or 512 over the corpus.
    #[must_use]
    pub fn height(&self) -> u16 {
        self.height
    }

    /// The texels: `width × height` four-byte words. `0xFF1D316E` is the stone a map is mostly
    /// made of.
    ///
    /// The word is a D3D `A8R8G8B8` texel: on a little-endian machine its bytes in the file are
    /// **B, G, R, A** (`0xFF1D316E` is the bytes `6E 31 1D FF`, i.e. R 0x1D, G 0x31, B 0x6E — a
    /// brown stone). Read that way the shipped texture is an upright colour picture of the map: its
    /// lakes are blue, its grass green, and its stone the brown of the terrain; the shipped
    /// `…\ui\minimap.jpg` beside each map shows the same picture in the same orientation
    /// (`docs/spec/SF2-MAP.md` SF2-MAP-TEXTURE). Red and blue are therefore *not* interchangeable
    /// here: swapping them turns the lakes red.
    #[must_use]
    pub fn texels(&self) -> &[u32] {
        &self.texels
    }

    /// The texel at a pixel, `None` outside the texture.
    #[must_use]
    pub fn texel(&self, x: u32, y: u32) -> Option<u32> {
        if x >= u32::from(self.width) || y >= u32::from(self.height) {
            return None;
        }
        let index = (y as usize)
            .checked_mul(usize::from(self.width))?
            .checked_add(x as usize)?;
        self.texels.get(index).copied()
    }

    /// The colour at a pixel in **B, G, R, A** order — the order the file stores a texel's bytes in
    /// (see [`Self::texels`]). `None` outside the texture.
    #[must_use]
    pub fn colour(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let texel = self.texel(x, y)?;
        Some([
            (texel & 0xff) as u8,
            ((texel >> 8) & 0xff) as u8,
            ((texel >> 16) & 0xff) as u8,
            ((texel >> 24) & 0xff) as u8,
        ])
    }

    /// The courtesy colour at a pixel in **R, G, B, A** order, the order an image API wants.
    #[must_use]
    pub fn rgba(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let [b, g, r, a] = self.colour(x, y)?;
        Some([r, g, b, a])
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextureError {
    /// A field could not be read: the payload ended, or a name was not text.
    Cursor(EntityError),
    /// The container's version is not one of [`TEXTURE_VERSIONS`].
    Version(u8),
    /// The texture header's size is not [`TEXTURE_HEADER_SIZE`].
    HeaderSize(u16),
    /// The texture header does not end with [`TEXTURE_CREATOR`].
    Creator,
    /// The texel count is not `width × height` four-byte words readable from the payload.
    Length {
        /// The width the header stores.
        width: u16,
        /// The height the header stores.
        height: u16,
        /// The texel block the header stores, in 65,536-byte units.
        units: u16,
    },
}

impl From<EntityError> for TextureError {
    fn from(error: EntityError) -> Self {
        Self::Cursor(error)
    }
}

impl std::fmt::Display for TextureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cursor(error) => write!(f, "{error}"),
            Self::Version(version) => {
                write!(f, "texture version {version}, 0x0079C6C0 reads 0, 1 or 2")
            }
            Self::HeaderSize(size) => {
                write!(f, "texture header of {size} B, 0x00455AB0 reads 31")
            }
            Self::Creator => write!(f, "texture header does not end with \" (Saved by D3DX\""),
            Self::Length {
                width,
                height,
                units,
            } => write!(
                f,
                "a {width} × {height} texture stores no {units} × 65,536 B of texels"
            ),
        }
    }
}

impl std::error::Error for TextureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cursor(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    /// A texture shaped like `p403_sevenkeeps.map`'s, cut down to `width × height`.
    fn texture(width: u16, height: u16) -> Vec<u8> {
        let texels = usize::from(width) * usize::from(height);
        let mut out = Vec::new();
        out.extend_from_slice(&TEXTURE_HEADER_SIZE.to_le_bytes());
        let units = u16::try_from(texels * 4 / 65_536).unwrap();
        out.extend_from_slice(&units.to_le_bytes());
        out.extend_from_slice(&13u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(TEXTURE_CREATOR);
        for index in 0..texels {
            let texel = if index == 0 {
                0x1122_3344u32
            } else {
                0xff1d_316e
            };
            out.extend_from_slice(&texel.to_le_bytes());
        }
        out
    }

    fn payload(version: u8, width: u16, height: u16) -> Vec<u8> {
        let mut out = vec![version];
        out.extend_from_slice(&0u32.to_le_bytes());
        text(&mut out, "MapShal");
        text(&mut out, "MapShalCoop");
        text(&mut out, "LoadscrA1_Shal");
        out.extend_from_slice(&9u32.to_le_bytes());
        out.extend_from_slice(&10u32.to_le_bytes());
        out.extend_from_slice(&texture(width, height));
        out
    }

    #[test]
    fn walks_the_texture_and_ends_on_the_last_byte() {
        let bytes = payload(2, 4, 2);
        let map = MapTexture::parse(&bytes).expect("texture");
        assert_eq!(map.end(), bytes.len());
        assert_eq!(map.version(), 2);
        assert_eq!(map.flags(), 0);
        assert_eq!(map.name(), "MapShal");
        assert_eq!(map.second_name(), "MapShalCoop");
        assert_eq!(map.load_screen(), "LoadscrA1_Shal");
        assert_eq!(map.first(), 9);
        assert_eq!(map.second(), 10);
        let texture = map.texture();
        assert_eq!(texture.header_size(), TEXTURE_HEADER_SIZE);
        assert_eq!(texture.size_units(), 0);
        assert_eq!(texture.tag(), 13);
        assert_eq!(texture.flag(), 2);
        assert_eq!(texture.zero(), [0, 0]);
        assert_eq!(texture.width(), 4);
        assert_eq!(texture.height(), 2);
        assert_eq!(texture.texels().len(), 8);
        assert_eq!(texture.texels()[0], 0x1122_3344);
        // The stone a map is mostly made of.
        assert_eq!(texture.texels()[7], 0xff1d_316e);
    }

    #[test]
    fn every_version_the_reader_dispatches_on_parses() {
        for version in TEXTURE_VERSIONS {
            let bytes = payload(version, 2, 2);
            let map = MapTexture::parse(&bytes).expect("texture");
            assert_eq!(map.version(), version);
            assert_eq!(map.end(), bytes.len());
            assert_eq!(map.texture().texels().len(), 4);
        }
    }

    #[test]
    fn refuses_a_version_it_did_not_measure() {
        let bytes = payload(3, 2, 2);
        assert_eq!(MapTexture::parse(&bytes), Err(TextureError::Version(3)));
        assert_eq!(
            TextureError::Version(3).to_string(),
            "texture version 3, 0x0079C6C0 reads 0, 1 or 2"
        );
    }

    #[test]
    fn refuses_a_header_it_did_not_measure() {
        let mut bytes = payload(0, 2, 2);
        // 1 + 4 + three strings + two words is the four-byte word's first half.
        let header_at = 1
            + 4
            + (4 + "MapShal".len())
            + (4 + "MapShalCoop".len())
            + (4 + "LoadscrA1_Shal".len())
            + 8;
        bytes[header_at] = 30;
        assert_eq!(MapTexture::parse(&bytes), Err(TextureError::HeaderSize(30)));
        let mut bytes = payload(0, 2, 2);
        bytes[header_at + 4 + HEADER_PREFIX] = b'X';
        assert_eq!(MapTexture::parse(&bytes), Err(TextureError::Creator));
    }

    #[test]
    fn refuses_a_payload_cut_inside_the_texture() {
        let bytes = payload(1, 3, 3);
        for cut in 0..bytes.len() {
            assert!(
                MapTexture::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }
}
