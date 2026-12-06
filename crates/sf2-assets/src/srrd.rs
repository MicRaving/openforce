// SPDX-License-Identifier: GPL-3.0-or-later
//! `srrd`: the older drawing-resource container.
//!
//! `src: 0x008FF960 [decomp]` reads the marker `srrd` and calls `src: 0x008FEDF0 [decomp]`, which
//! reads `u32 version` (must be 1) and then a run of tagged chunks until the tag `.FOE`. The tags
//! are the class names byte-reversed, exactly like the material roles.
//!
//! ```text
//! u32  version          1
//! chunk x n:
//!     u32 tag           "hsem" mesh, "moeg" geometry, "niks" skin, "leks" skeleton,
//!                       "nioj" joint map, "loca" locator list
//!     u32 size
//!     u32 flags         the node level, the same word as a `.drs` node's flags
//!     u8  data[size]    the class payload, as in a `.drs` node
//! u32  terminator       ".FOE"
//! ```
//!
//! **Measured**: 30 files in the retail corpus (the Titans, the Treant, early figures and weapons,
//! and two monuments), 2–5 chunks each, every file ending exactly on the terminator. The mesh
//! payload of an `srrd` chunk uses the plain-count form of [`crate::mesh`] (no marker, no 48-byte
//! tail); the skeletons are version 2.

use crate::classes::{Geometry, JointMap, LocatorList, Skin};
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::mesh::MeshFile;
use crate::skeleton::Skeleton;

/// First word of the container.
pub const SRRD_MAGIC: &[u8; 4] = b"srrd";
/// The tag that ends the chunk run: the bytes `.FOE`.
pub const SRRD_END: u32 = 0x454F_462E;

/// What a chunk holds.
#[derive(Debug, Clone, PartialEq)]
pub enum ChunkPayload {
    /// A `CDspMeshFile` payload.
    MeshFile(MeshFile),
    /// A `CGeoMesh` payload.
    Geometry(Geometry),
    /// A `CSkSkeleton` payload.
    Skeleton(Skeleton),
    /// A `CSkSkinInfo` payload.
    Skin(Skin),
    /// A `CDspJointMap` payload.
    JointMap(JointMap),
    /// A `CGdLocatorList` payload.
    Locators(LocatorList),
    /// A tag this reader does not decode; the bytes stay in the file.
    Undecoded,
}

impl ChunkPayload {
    /// A short name for reports.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::MeshFile(_) => "mesh",
            Self::Geometry(_) => "geometry",
            Self::Skeleton(_) => "skeleton",
            Self::Skin(_) => "skin",
            Self::JointMap(_) => "jointmap",
            Self::Locators(_) => "locators",
            Self::Undecoded => "undecoded",
        }
    }
}

/// One chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// The tag as stored (`hsem` for a mesh: the engine's `mesh` reversed).
    pub tag: u32,
    /// The chunk's data length.
    pub size: usize,
    /// The flags word; the low three bits are the level, as in a `.drs` node.
    pub flags: u32,
    /// The decoded payload.
    pub payload: ChunkPayload,
}

impl Chunk {
    /// The tag with its bytes in the order the engine names it (`hsem` reads as `mesh`).
    #[must_use]
    pub fn tag_name(&self) -> String {
        self.tag
            .to_le_bytes()
            .iter()
            .rev()
            .map(|b| char::from(*b))
            .collect()
    }
}

/// A parsed `srrd` file.
#[derive(Debug, Clone, PartialEq)]
pub struct Srrd {
    raw: Vec<u8>,
    chunks: Vec<Chunk>,
}

impl Srrd {
    /// Whether these bytes are an `srrd`.
    #[must_use]
    pub fn is_srrd(bytes: &[u8]) -> bool {
        bytes.get(..4) == Some(SRRD_MAGIC.as_slice())
    }

    /// Parse a file. The terminator must sit on the file's last four bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes, "srrd");
        let marker = c.bytes(4)?;
        if marker != SRRD_MAGIC {
            return Err(Error::Marker {
                what: "srrd",
                at: 0,
                expected: u32::from_le_bytes(*SRRD_MAGIC),
                found: u32::from_le_bytes(match marker {
                    [a, b, c, d] => [*a, *b, *c, *d],
                    _ => [0; 4],
                }),
            });
        }
        let version = c.u32()?;
        if version != 1 {
            return Err(Error::Unsupported {
                what: "srrd version",
                value: version,
            });
        }

        let mut chunks = Vec::new();
        loop {
            let tag = c.u32()?;
            if tag == SRRD_END {
                break;
            }
            let size = c.u32()? as usize;
            let flags = c.u32()?;
            let data = c.bytes(size)?;
            let payload = decode(tag, data)?;
            chunks.push(Chunk {
                tag,
                size,
                flags,
                payload,
            });
        }
        c.finish()?;
        Ok(Self {
            raw: bytes.to_vec(),
            chunks,
        })
    }

    /// The chunks, in file order.
    #[must_use]
    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// The first chunk with a class, by the engine's four-letter name (`mesh`, `geom`, `skel`,
    /// `skin`, `join`, `loca`).
    #[must_use]
    pub fn chunk(&self, name: &str) -> Option<&Chunk> {
        let want = tag_of(name);
        self.chunks.iter().find(|c| c.tag == want)
    }

    /// The file's bytes as they were read.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }
}

/// A chunk tag: the class name's bytes reversed, read little-endian (`mesh` is stored `hsem`).
fn tag_of(name: &str) -> u32 {
    let mut out = [0u8; 4];
    for (slot, byte) in out.iter_mut().zip(name.as_bytes().iter().rev()) {
        *slot = *byte;
    }
    u32::from_le_bytes(out)
}

fn decode(tag: u32, data: &[u8]) -> Result<ChunkPayload> {
    let mut c = Cursor::new(data, "srrd chunk");
    let payload = if tag == tag_of("mesh") {
        ChunkPayload::MeshFile(MeshFile::read(&mut c)?)
    } else if tag == tag_of("geom") {
        ChunkPayload::Geometry(Geometry::read(&mut c)?)
    } else if tag == tag_of("skel") {
        ChunkPayload::Skeleton(Skeleton::read(&mut c)?)
    } else if tag == tag_of("skin") {
        ChunkPayload::Skin(Skin::read(&mut c)?)
    } else if tag == tag_of("join") {
        ChunkPayload::JointMap(JointMap::read(&mut c)?)
    } else if tag == tag_of("loca") {
        ChunkPayload::Locators(LocatorList::read(&mut c)?)
    } else {
        return Ok(ChunkPayload::Undecoded);
    };
    c.finish()?;
    Ok(payload)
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
    fn the_tags_are_the_reversed_class_names() {
        assert_eq!(tag_of("mesh"), u32::from_le_bytes(*b"hsem"));
        assert_eq!(tag_of("geom"), u32::from_le_bytes(*b"moeg"));
        assert_eq!(tag_of("skin"), u32::from_le_bytes(*b"niks"));
        assert_eq!(tag_of("skel"), u32::from_le_bytes(*b"leks"));
        assert_eq!(tag_of("join"), u32::from_le_bytes(*b"nioj"));
        assert_eq!(tag_of("loca"), u32::from_le_bytes(*b"acol"));
    }

    #[test]
    fn the_terminator_is_dot_foe() {
        assert_eq!(SRRD_END.to_le_bytes(), *b".FOE");
    }
}
