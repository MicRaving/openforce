// SPDX-License-Identifier: GPL-3.0-or-later
//! The smaller `.drs` classes a figure needs: skin weights, collision geometry, the joint map and
//! the locator list.
//!
//! Each has its own reader in the engine:
//!
//! * `CSkSkinInfo` — `src: 0x00927240 [decomp]`: `i32 version` (1), `u32 count`, then `count * 32`
//!   bytes of four weights (`f32`) and four bone indices (`i32`).
//! * `CGeoMesh` — `src: 0x008F82D0 [decomp]`: `i32 version` (1), `u32 index_count`, `u16` indices,
//!   `u32 vertex_count`, then `vertex_count * 16` bytes of three floats and one more
//!   (`[rtsmuseum]`: position plus 1).
//! * `CDspJointMap` — `src: 0x009278A0 [decomp]`: `i32 version` (1), `u32 group_count`, then per
//!   group `u32 count` and `u16` ids.
//! * `CGdLocatorList` — `src: 0x00927D70 [decomp]`: `u32 marker`, `u32 version` (1 or 2); version 1
//!   then has one more word, version 2 a count and 52-byte entries.
//!
//! **Measured**: 697 skin, 3,502 geometry, 697 joint-map and 3,502 locator payloads, all closing
//! exactly; skin vertex counts equal the geometry vertex counts (the skin is indexed by the
//! geometry's unique positions, `[rtsmuseum]`).

use crate::cursor::Cursor;
use crate::error::{Error, Result};

/// Marker of a locator list payload: the bytes `25 70 ca 10`.
pub const LOCATOR_MARKER: u32 = 0x10CA_7025;

/// One skin entry: four weights and the four bones they belong to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinVertex {
    /// Weights, in the same order as `bones`. They sum to 1 (or to 0 for an unweighted vertex).
    pub weights: [f32; 4],
    /// Bone indices into [`crate::skeleton::Skeleton::poses`].
    pub bones: [i32; 4],
}

/// A whole `CSkSkinInfo` payload. Entry `i` belongs to the geometry's vertex `i`.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    /// The body version, 1 in every shipped file.
    pub version: u32,
    /// One entry per unique position of the figure's collision geometry.
    pub vertices: Vec<SkinVertex>,
}

impl Skin {
    /// Read a `CSkSkinInfo` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let version = c.u32()?;
        if version != 1 {
            return Err(Error::Unsupported {
                what: "CSkSkinInfo version",
                value: version,
            });
        }
        let count = c.count(32)?;
        let mut vertices = Vec::with_capacity(count);
        for _ in 0..count {
            let weights = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
            let bones = [c.i32()?, c.i32()?, c.i32()?, c.i32()?];
            vertices.push(SkinVertex { weights, bones });
        }
        Ok(Self { version, vertices })
    }
}

/// A vertex of the collision geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryVertex {
    /// Position.
    pub position: [f32; 3],
    /// The fourth float; 0 in every file this lane measured. Meaning open.
    pub extra: f32,
}

/// A whole `CGeoMesh` payload: the collision hull and the position list the skin is indexed by.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    /// The body version, 1 in every shipped file.
    pub version: u32,
    /// Triangle list.
    pub indices: Vec<u16>,
    /// The unique positions, in the skin's order.
    pub vertices: Vec<GeometryVertex>,
}

impl Geometry {
    /// Read a `CGeoMesh` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let version = c.u32()?;
        if version != 1 {
            return Err(Error::Unsupported {
                what: "CGeoMesh version",
                value: version,
            });
        }
        let index_count = c.count(2)?;
        let mut indices = Vec::with_capacity(index_count);
        for _ in 0..index_count {
            indices.push(c.u16()?);
        }
        let vertex_count = c.count(16)?;
        let mut vertices = Vec::with_capacity(vertex_count);
        for _ in 0..vertex_count {
            let position = [c.f32()?, c.f32()?, c.f32()?];
            let extra = c.f32()?;
            vertices.push(GeometryVertex { position, extra });
        }
        Ok(Self {
            version,
            indices,
            vertices,
        })
    }

    /// The triangles, skipping any trailing partial one.
    pub fn triangles(&self) -> impl Iterator<Item = [u16; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().copied()
    }
}

/// A whole `CDspJointMap` payload: groups of joint indices.
///
/// The groups' meaning is **open**; the first group of a figure holds one entry per bone in bone
/// order in the files this lane read (measured on `figure_human_guard`: 45 bones, first group 24
/// ids). They are preserved so the groups can be named later without re-reading the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JointMap {
    /// The body version, 1 in every shipped file.
    pub version: u32,
    /// The groups, in file order.
    pub groups: Vec<Vec<u16>>,
}

impl JointMap {
    /// Read a `CDspJointMap` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let version = c.u32()?;
        if version != 1 {
            return Err(Error::Unsupported {
                what: "CDspJointMap version",
                value: version,
            });
        }
        let group_count = c.count(4)?;
        let mut groups = Vec::with_capacity(group_count);
        for _ in 0..group_count {
            let count = c.count(2)?;
            let mut group = Vec::with_capacity(count);
            for _ in 0..count {
                group.push(c.u16()?);
            }
            groups.push(group);
        }
        Ok(Self { version, groups })
    }
}

/// One locator: a 3×4 transform and one float.
///
/// The layout is what the reader consumes (48 bytes then 4); the meaning of the twelve floats
/// (rotation plus translation, or the other way round) is **open**. The shipped values of the
/// trailing float are a length (9.7 and 7.05 in the two files this lane looked at).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Locator {
    /// Twelve floats as the file stores them.
    pub transform: [f32; 12],
    /// The trailing float.
    pub value: f32,
}

/// A whole `CGdLocatorList` payload: the attachment points of a figure or building.
#[derive(Debug, Clone, PartialEq)]
pub struct LocatorList {
    /// The marker word, [`LOCATOR_MARKER`] in every shipped file.
    pub marker: u32,
    /// The body version: 1 (a single word) or 2 (a list).
    pub version: u32,
    /// Version 1's single word; 0 in every shipped file.
    pub word: u32,
    /// Version 2's locators.
    pub locators: Vec<Locator>,
}

impl LocatorList {
    /// Read a `CGdLocatorList` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let marker = c.u32()?;
        let version = c.u32()?;
        match version {
            1 => {
                let word = c.u32()?;
                Ok(Self {
                    marker,
                    version,
                    word,
                    locators: Vec::new(),
                })
            }
            2 => {
                let count = c.count(52)?;
                let mut locators = Vec::with_capacity(count);
                for _ in 0..count {
                    let mut transform = [0.0f32; 12];
                    for slot in &mut transform {
                        *slot = c.f32()?;
                    }
                    let value = c.f32()?;
                    locators.push(Locator { transform, value });
                }
                Ok(Self {
                    marker,
                    version,
                    word: 0,
                    locators,
                })
            }
            other => Err(Error::Unsupported {
                what: "CGdLocatorList version",
                value: other,
            }),
        }
    }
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
    fn the_locator_marker_is_the_bytes_the_files_hold() {
        // `25 70 ca 10` little-endian.
        assert_eq!(LOCATOR_MARKER.to_le_bytes(), [0x25, 0x70, 0xCA, 0x10]);
    }
}
