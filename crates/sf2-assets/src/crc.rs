// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's name hash, which is what a `.drs` node's class word holds.
//!
//! `src: 0x004fBC90 [decomp]` is a table-driven byte update `state = state >> 8 ^ table[(byte ^
//! state) & 0xFF]` with the table at `0x00C792B8` and the state starting at **0** in the object's
//! constructor `src: 0x004FBDE0 [decomp]`. That is CRC-32 (reflected, polynomial `0xEDB88320`) with
//! an initial value of 0 and no final inversion — the plain zlib CRC-32 without its `~` on both
//! ends. `src: 0x008F7EB0 [decomp]` looks a node up by path: it hashes each path segment with this
//! function and binary-searches the child range for a node whose class word is equal, so the class
//! word **is** the hash of the node's name.
//!
//! Measured over the retail corpus: `class == class_id(name)` for **every** named node of all 3,502
//! `.drs` files (the root node is the one exception: class `0`, name empty). Seven of the hashes
//! are also the published constants of rtsmuseum's write-up (`[rtsmuseum]`), which is how the
//! formula was found.

/// The reflected CRC-32 polynomial (`0xEDB88320` bit-reversed is `0x04C11DB7`).
const POLYNOMIAL: u32 = 0xEDB8_8320;

/// The class word of a name: CRC-32 with initial value 0 and no final inversion.
///
/// Written bit by bit rather than table-driven: the table would be a precomputation of exactly
/// these eight steps per byte, and a name is a few dozen bytes.
#[must_use]
pub fn class_id(name: &str) -> u32 {
    let mut state = 0u32;
    for byte in name.as_bytes() {
        state ^= u32::from(*byte);
        for _ in 0..8 {
            state = if state & 1 == 0 {
                state >> 1
            } else {
                (state >> 1) ^ POLYNOMIAL
            };
        }
    }
    state
}

/// A four-character tag as the material blocks store it: the ASCII bytes read little-endian.
///
/// The engine builds these from a reversed tag (`src: 0x004C33A0 [decomp]` compares against
/// `0x64666673`, the bytes `"sffd"`, which is `"dffs"` written backwards), so a reader has to
/// reverse the bytes to get the name back.
#[must_use]
pub fn tag_le(tag: &str) -> u32 {
    let mut bytes = [0u8; 4];
    for (slot, byte) in bytes.iter_mut().zip(tag.as_bytes()) {
        *slot = *byte;
    }
    u32::from_le_bytes(bytes)
}

/// The name a four-character tag holds, in the order the file stores the bytes.
#[must_use]
pub fn tag_name(tag: u32) -> String {
    tag.to_le_bytes()
        .iter()
        .take_while(|b| **b != 0)
        .map(|b| char::from(*b))
        .collect()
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
    fn the_published_class_words_match() {
        // rtsmuseum's constants for the four classes a figure needs.
        assert_eq!(class_id("CDspMeshFile"), 0x8EBA_438C);
        assert_eq!(class_id("CGeoMesh"), 0x05FC_BAF8);
        assert_eq!(class_id("CSkSkinInfo"), 0xD2A1_672D);
        assert_eq!(class_id("CSkSkeleton"), 0x8233_49C9);
        // Named by the retail files themselves.
        assert_eq!(class_id("CDspJointMap"), 0xB017_8536);
        assert_eq!(class_id("CGdLocatorList"), 0xF44A_A91D);
        assert_eq!(class_id("CGeoOBBTree"), 0xC85B_9EEB);
        assert_eq!(class_id("collisionShape"), 0x1002_9E32);
    }

    #[test]
    fn names_read_out_of_the_retail_files_hash_the_same() {
        // Named nodes of the shipped files, by the count the corpus census found.
        assert_eq!(class_id("collisionShape"), 0x1002_9E32); // 2,474 nodes
        assert_eq!(class_id("placementShape"), 0x97E7_5808); // 214 nodes
        assert_eq!(class_id("figure_human_guardShapeOrig"), 0x58A5_6F1B); // 2 nodes
    }

    #[test]
    fn the_empty_name_hashes_to_zero() {
        assert_eq!(class_id(""), 0);
        assert_eq!(class_id("root node"), 0x5F29_32C2);
    }

    #[test]
    fn tags_round_trip() {
        // The file stores the bytes reversed, so the stored order is what `tag_le` is given.
        assert_eq!(tag_le("sffd"), 0x6466_6673);
        assert_eq!(tag_name(tag_le("sffd")), "sffd");
        assert_eq!(tag_le("lcps"), 0x7370_636C);
    }
}
