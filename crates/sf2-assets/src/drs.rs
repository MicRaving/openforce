// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.drs` drawing-resource container.
//!
//! `src: 0x008FF960 [decomp]` reads the first word and branches: `srrd` (see [`crate::srrd`]) or
//! [`DRS_MAGIC`], and for the latter calls `src: 0x008F7B90 [decomp]` (the container) and then
//! `src: 0x008F7D70 [decomp]` (the name table).
//!
//! ```text
//! +0x00  u32  marker            0xC57CF11E
//! +0x04  u32  version           1, and the reader refuses anything else
//! +0x08  u32  node_info         offset of the node table
//! +0x0C  u32  hierarchy         offset of the name table
//! +0x10  u32  node_count        the root node included
//! -- node_info, node_count * 32 bytes:
//!        u32 class             CRC-32 of the node's name (see [`crate::crc`]); 0 for the root
//!        u32 id                a node identifier that is *not* the table index
//!        u32 offset            payload offset from the start of the file
//!        u32 size              payload length
//!        i32 parent            table index of the parent, -1 for the root
//!        u32 first_child       table index of the first child
//!        u32 child_count
//!        u32 flags             the low three bits are the "node level" `0x008F8050` compares
//! -- hierarchy: node_count records, in tree order:
//!        u32 index             the node's *table index*
//!        string name           the class name; `crc(name) == class`
//!        string second         empty except the root, whose name sits here
//! -- payloads: one per node, at its offset, contiguous from 0x14 up to node_info in every
//!    shipped file this lane measured
//! ```
//!
//! **Measured over the retail corpus**: 3,532 files, 3,502 of them this container and 30 `srrd`;
//! every node table ending exactly on the hierarchy offset, every name table ending exactly on the
//! file's last byte except one file that carries 240 unaddressed bytes after it (kept as
//! [`Drs::trailing`]), and `crc(name) == class` on every named node.
//!
//! Payloads are preserved byte for byte; a payload is decoded only when a plan closes on it, and
//! [`Drs::to_bytes`] rebuilds the file from the model, which the corpus test checks byte for byte.

use crate::classes::{Geometry, JointMap, LocatorList, Skin};
use crate::crc::class_id;
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::mesh::MeshFile;
use crate::skeleton::Skeleton;

/// First word of the container: `C5 7C F1 1E`.
pub const DRS_MAGIC: u32 = 0xC57C_F11E;
/// The only container version the Gold reader accepts (`src: 0x008F7B90 [decomp]`).
pub const DRS_VERSION: u32 = 1;
/// Header bytes before the payload region.
pub const HEADER_BYTES: usize = 20;
/// One node-table entry.
pub const NODE_BYTES: usize = 32;
/// The root node's table index.
pub const ROOT_NODE: usize = 0;
/// Node count bound: the corpus' largest file has 68 nodes.
pub const MAX_NODES: u32 = 4096;

/// What a node's payload decodes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    /// The root: no payload.
    Root,
    /// `CDspMeshFile`.
    MeshFile(MeshFile),
    /// `CGeoMesh`.
    Geometry(Geometry),
    /// `CSkSkeleton`.
    Skeleton(Skeleton),
    /// `CSkSkinInfo`.
    Skin(Skin),
    /// `CDspJointMap`.
    JointMap(JointMap),
    /// `CGdLocatorList`.
    Locators(LocatorList),
    /// A class this reader does not decode (the OBB trees, `collisionShape`, `<figure>ShapeOrig`,
    /// …). The bytes stay in the container and [`Node::raw`] hands them out.
    Undecoded,
}

impl Payload {
    /// A short name for reports.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Root => "root",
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

/// One node of the container.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Table index of this node.
    pub index: usize,
    /// The class word: the hash of `name` (`crate::crc`).
    pub class: u32,
    /// The node id as stored; a permutation of the indices, not the table index itself.
    pub id: u32,
    /// The node's name from the hierarchy table (empty for the root).
    pub name: String,
    /// The hierarchy table's second string; holds `root node` for the root and is empty otherwise
    /// in every shipped file this lane measured.
    pub second_name: String,
    /// Parent table index.
    pub parent: Option<usize>,
    /// First child table index.
    pub first_child: usize,
    /// Declared child count.
    pub child_count: usize,
    /// The flags word; the low three bits are the node level.
    pub flags: u32,
    /// Payload offset from the start of the file.
    pub offset: usize,
    /// Payload length.
    pub size: usize,
    /// The decoded payload.
    pub payload: Payload,
}

impl Node {
    /// The payload bytes, still owned by the container.
    #[must_use]
    pub fn raw<'a>(&self, drs: &'a Drs) -> &'a [u8] {
        drs.raw
            .get(self.offset..self.offset.saturating_add(self.size))
            .unwrap_or_default()
    }

    /// The node level: `flags & 7`, which `src: 0x008F8050 [decomp]` compares against the level the
    /// caller asks for.
    #[must_use]
    pub fn level(&self) -> u32 {
        self.flags & 7
    }

    /// Whether `class` really is the hash of the node's name.
    #[must_use]
    pub fn class_matches_name(&self) -> bool {
        self.name.is_empty() && self.class == 0 || class_id(&self.name) == self.class
    }
}

/// One record of the hierarchy table, in the file's order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NameRecord {
    index: u32,
    name: String,
    second: String,
}

/// A parsed `.drs` file.
#[derive(Debug, Clone, PartialEq)]
pub struct Drs {
    raw: Vec<u8>,
    version: u32,
    node_info: usize,
    hierarchy: usize,
    nodes: Vec<Node>,
    name_records: Vec<NameRecord>,
    /// Bytes after the name table; 240 of them in one shipped file, empty in the rest.
    trailing: Vec<u8>,
}

impl Drs {
    /// Whether these bytes are a `.drs` (and not the older `srrd`). Cheap: reads four bytes.
    #[must_use]
    pub fn is_drs(bytes: &[u8]) -> bool {
        bytes
            .get(..4)
            .is_some_and(|head| head == DRS_MAGIC.to_le_bytes())
    }

    /// Parse a container. Consumes the bytes; the whole file must be walked.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes, "drs header");
        let magic = c.u32()?;
        if magic != DRS_MAGIC {
            return Err(Error::Marker {
                what: "drs header",
                at: 0,
                expected: DRS_MAGIC,
                found: magic,
            });
        }
        let version = c.u32()?;
        if version != DRS_VERSION {
            return Err(Error::Unsupported {
                what: "drs version",
                value: version,
            });
        }
        let node_info = c.u32()? as usize;
        let hierarchy = c.u32()? as usize;
        let node_count = c.u32()?;
        if node_count > MAX_NODES {
            return Err(Error::Count {
                what: "drs nodes",
                value: node_count,
                limit: MAX_NODES,
            });
        }
        let node_count = node_count as usize;

        // Node table.
        let mut table = Cursor::slice(bytes, node_info, node_count * NODE_BYTES, "drs nodes")?;
        let mut raw_nodes = Vec::with_capacity(node_count);
        for index in 0..node_count {
            let class = table.u32()?;
            let id = table.u32()?;
            let offset = table.u32()? as usize;
            let size = table.u32()? as usize;
            let parent = table.i32()?;
            let first_child = table.u32()? as usize;
            let child_count = table.u32()? as usize;
            let flags = table.u32()?;
            let end = offset.checked_add(size).ok_or(Error::Count {
                what: "drs payload",
                value: size as u32,
                limit: u32::MAX,
            })?;
            if end > bytes.len() {
                return Err(Error::Truncated {
                    what: "drs payload",
                    at: offset,
                    want: size,
                    left: bytes.len().saturating_sub(offset),
                });
            }
            raw_nodes.push((
                index,
                class,
                id,
                offset,
                size,
                parent,
                first_child,
                child_count,
                flags,
            ));
        }
        if table.position() != node_count * NODE_BYTES {
            return Err(Error::Unclosed {
                what: "drs nodes",
                consumed: table.position(),
                declared: node_count * NODE_BYTES,
            });
        }

        // Name table.
        let mut names = Cursor::slice(
            bytes,
            hierarchy,
            bytes.len().saturating_sub(hierarchy),
            "drs names",
        )?;
        let mut name_records = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let index = names.u32()?;
            let name = names.string()?;
            let second = names.string()?;
            name_records.push(NameRecord {
                index,
                name,
                second,
            });
        }
        let names_end = hierarchy + names.position();
        let trailing = bytes.get(names_end..).unwrap_or_default().to_vec();

        let mut nodes = Vec::with_capacity(node_count);
        for (index, class, id, offset, size, parent, first_child, child_count, flags) in raw_nodes {
            let record = name_records.iter().find(|r| r.index as usize == index);
            let name = record.map(|r| r.name.clone()).unwrap_or_default();
            let second_name = record.map(|r| r.second.clone()).unwrap_or_default();
            let payload = decode(class, bytes.get(offset..offset + size).unwrap_or_default())?;
            nodes.push(Node {
                index,
                class,
                id,
                name,
                second_name,
                parent: usize::try_from(parent).ok(),
                first_child,
                child_count,
                flags,
                offset,
                size,
                payload,
            });
        }

        Ok(Self {
            raw: bytes.to_vec(),
            version,
            node_info,
            hierarchy,
            nodes,
            name_records,
            trailing,
        })
    }

    /// The file's bytes as they were read.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The container version (1).
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The nodes, in table order.
    #[must_use]
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The node at a table index.
    #[must_use]
    pub fn node(&self, index: usize) -> Option<&Node> {
        self.nodes.get(index)
    }

    /// The root node.
    #[must_use]
    pub fn root(&self) -> Option<&Node> {
        self.nodes.first()
    }

    /// The first node whose class word is `class`.
    #[must_use]
    pub fn node_of_class(&self, class: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.class == class)
    }

    /// The first node whose name is `name`.
    #[must_use]
    pub fn node_named(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// Every node with a class, in table order.
    pub fn nodes_of_class(&self, class: u32) -> impl Iterator<Item = &Node> + '_ {
        self.nodes.iter().filter(move |n| n.class == class)
    }

    /// Bytes after the name table (empty in every shipped file but one).
    #[must_use]
    pub fn trailing(&self) -> &[u8] {
        &self.trailing
    }

    /// Rebuild the file from the model.
    ///
    /// The three regions are recomputed (the header, the payloads concatenated in offset order,
    /// the name table) and the trailing bytes are appended; the corpus test compares the result
    /// with the original bytes of all 3,502 files.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.raw.len());
        out.extend_from_slice(&DRS_MAGIC.to_le_bytes());
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&(self.node_info as u32).to_le_bytes());
        out.extend_from_slice(&(self.hierarchy as u32).to_le_bytes());
        out.extend_from_slice(&u32::try_from(self.nodes.len()).unwrap_or(0).to_le_bytes());

        let mut order: Vec<&Node> = self.nodes.iter().collect();
        order.sort_by_key(|n| n.offset);
        for node in order {
            out.extend_from_slice(node.raw(self));
        }

        for node in &self.nodes {
            out.extend_from_slice(&node.class.to_le_bytes());
            out.extend_from_slice(&node.id.to_le_bytes());
            out.extend_from_slice(&u32::try_from(node.offset).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&u32::try_from(node.size).unwrap_or(0).to_le_bytes());
            let parent = match node.parent {
                Some(index) => i32::try_from(index).unwrap_or(-1),
                None => -1,
            };
            out.extend_from_slice(&parent.to_le_bytes());
            out.extend_from_slice(&u32::try_from(node.first_child).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&u32::try_from(node.child_count).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&node.flags.to_le_bytes());
        }

        for record in &self.name_records {
            out.extend_from_slice(&record.index.to_le_bytes());
            push_string(&mut out, &record.name);
            push_string(&mut out, &record.second);
        }

        out.extend_from_slice(&self.trailing);
        out
    }

    /// The payload range of the biggest node of a class, which is what a figure's skeleton is when
    /// a file carries more than one.
    #[must_use]
    pub fn largest_of_class(&self, class: u32) -> Option<&Node> {
        self.nodes_of_class(class)
            .filter(|n| n.size > 0)
            .max_by_key(|n| n.size)
    }
}

/// A `u32` length followed by the bytes (`src: 0x0044D730 [decomp]`).
fn push_string(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    out.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Decode a payload by its class word.
fn decode(class: u32, bytes: &[u8]) -> Result<Payload> {
    if class == 0 {
        return Ok(Payload::Root);
    }
    if bytes.is_empty() {
        // The empty `CGeoOBBTree` node every figure carries: nothing to read.
        return Ok(Payload::Undecoded);
    }
    let mut c = Cursor::new(bytes, "payload");
    let payload = if class == class_id("CDspMeshFile") {
        Payload::MeshFile(MeshFile::read(&mut c)?)
    } else if class == class_id("CGeoMesh") {
        Payload::Geometry(Geometry::read(&mut c)?)
    } else if class == class_id("CSkSkeleton") {
        Payload::Skeleton(Skeleton::read(&mut c)?)
    } else if class == class_id("CSkSkinInfo") {
        Payload::Skin(Skin::read(&mut c)?)
    } else if class == class_id("CDspJointMap") {
        Payload::JointMap(JointMap::read(&mut c)?)
    } else if class == class_id("CGdLocatorList") {
        Payload::Locators(LocatorList::read(&mut c)?)
    } else {
        return Ok(Payload::Undecoded);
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
    fn a_container_needs_its_marker() {
        let bytes = [0u8; 20];
        assert!(matches!(
            Drs::parse(&bytes),
            Err(Error::Marker {
                what: "drs header",
                ..
            })
        ));
    }

    #[test]
    fn a_truncated_header_is_an_error() {
        let bytes = [0x1E, 0xF1];
        assert!(matches!(Drs::parse(&bytes), Err(Error::Truncated { .. })));
    }

    #[test]
    fn is_drs_reads_the_marker() {
        assert!(Drs::is_drs(&DRS_MAGIC.to_le_bytes()));
        assert!(!Drs::is_drs(b"srrd"));
    }
}
