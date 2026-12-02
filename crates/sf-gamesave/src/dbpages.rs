// SPDX-License-Identifier: GPL-3.0-or-later
//! The player database's two pages that carry their rows as plain data: the goods page
//! (`0x7FE`) and the fifteen-byte page (`0x814`, DATA-01-09, SAVE-01 Q6's neighbour).
//!
//! Both are ordinary engine tables: each loader opens its chunk and inserts the rows into the
//! record's store, and each writer walks that store in key order and emits the same rows.
//!
//! **Goods, `0x7FE` v2** (loader `0x00649BB0`, writer `0x00651420`): a `{u32, u16}`-keyed map
//! whose value is one `u32`; a row is ten bytes. The entry's `+0x18` takes the value.
//!
//! **The fifteen-byte page, `0x814` v1** (loader `0x0064D2C0`, writer `0x006521C0`): keyed
//! `{u32, u8, u16}`, value two `u32`; a row is 15 bytes and the entry's `+0x15` / `+0x19` take
//! the two dwords. The whole retail corpus proves the shape: the start save holds one zero row
//! `{100, 0, 0} -> {0, 0}`, the level-up save the same key with `8861`, and the played
//! campaign-3 autosave thirty rows - kinds 0..=5 and 255, each key's first dword 100 (the human
//! player), every second dword 0.
//!
//! What the values *mean* is not read: the numbers grow over a game (0 at the Greyfell start,
//! 8861 at its level-up, 9586 later, 539282..635387 in the campaign-3 autosave) and are not the
//! step counter. So the model below is the table itself - read, kept and written back in key
//! order - and never a regenerated value. The goods page has no row at all in either retail
//! sample (the start save and the fully played campaign-3 autosave both hold an empty payload),
//! so its key columns are read from the loader and its meaning stays open.

use std::collections::BTreeMap;

use sf_save::{ChunkEdit, SaveFile};

use crate::SaveGameError;

/// The goods page's chunk and version (loader `0x00649BB0`, writer `0x00651420`).
pub const GOODS_CHUNK: u16 = 0x07FE;
pub const GOODS_VERSION: u16 = 2;
/// One goods row: `u32 key, u16 key, u32 value`.
pub const GOODS_ROW_BYTES: usize = 10;

/// The fifteen-byte page's chunk and version (loader `0x0064D2C0`, writer `0x006521C0`).
pub const CHECK_CHUNK: u16 = 0x0814;
pub const CHECK_VERSION: u16 = 1;
/// One row: `u32 key, u8 key, u16 key, u32, u32`.
pub const CHECK_ROW_BYTES: usize = 15;

/// The human player's database number (SAVE-01-04: `DB 0x7D0` is written for player 100).
pub const HUMAN_PLAYER: u32 = 100;

/// The page that indexes players by their hero block's last word (writer `0x00651B30`, loader
/// `0x0064B170`): chunk and version.
pub const INDEX_CHUNK: u16 = 0x0817;
pub const INDEX_VERSION: u16 = 1;
/// The word of the 212-byte hero block the page is keyed by: its last two bytes (the two the
/// version 5 record lacks).
pub const INDEX_WORD: usize = 0xD2;

/// The `0x817` payload of a database whose one player is the human with this hero block:
/// `u32 1, {u16 the block's last word, u32 100}` (SAVE-01-63). `None` for a block
/// too short to hold the word.
pub fn hero_index_page(hero_block: &[u8]) -> Option<Vec<u8>> {
    let word = hero_block.get(INDEX_WORD..INDEX_WORD + 2)?;
    let mut out = 1u32.to_le_bytes().to_vec();
    out.extend_from_slice(word);
    out.extend_from_slice(&HUMAN_PLAYER.to_le_bytes());
    Some(out)
}

/// The goods page: `{u32, u16} -> u32`, in key order.
pub type GoodsPage = BTreeMap<(u32, u16), u32>;

/// The fifteen-byte page: `{u32, u8, u16} -> {u32, u32}`, in key order.
pub type CheckPage = BTreeMap<(u32, u8, u16), (u32, u32)>;

/// Both pages of one dump, as its player database holds them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbPages {
    pub goods: GoodsPage,
    pub check: CheckPage,
}

impl DbPages {
    /// The pages a database starts with: no goods row, and the human player's zero row on the
    /// fifteen-byte page - the state the retail start save holds (one row, `{100, 0, 0}` ->
    /// `{0, 0}`).
    pub fn start() -> Self {
        Self {
            goods: GoodsPage::new(),
            check: [(HUMAN_PLAYER, 0, 0)]
                .into_iter()
                .map(|k| (k, (0, 0)))
                .collect(),
        }
    }

    /// Read both pages of `file`'s player database. A chunk whose payload is not whole rows is
    /// refused by name; a database without the chunk gives the empty page for it.
    pub fn read(file: &SaveFile) -> Result<Self, SaveGameError> {
        let db = crate::lootsave::db_dump_name(file);
        let dump = db.as_deref().and_then(|name| file.dump(name).ok());
        let chunk = |id: u16| dump.as_ref().and_then(|d| d.chunk(id, 0));
        let goods = match chunk(GOODS_CHUNK) {
            Some(c) => decode_goods(&c.payload).ok_or_else(|| {
                bad(format!(
                    "chunk 0x7FE: {} bytes are not 10-byte rows",
                    c.payload.len()
                ))
            })?,
            None => GoodsPage::new(),
        };
        let check = match chunk(CHECK_CHUNK) {
            Some(c) => decode_check(&c.payload).ok_or_else(|| {
                bad(format!(
                    "chunk 0x814: {} bytes are not 15-byte rows",
                    c.payload.len()
                ))
            })?,
            None => CheckPage::new(),
        };
        Ok(Self { goods, check })
    }

    /// The edits that put this model into the player database, one per page whose rows differ
    /// from what the file already holds. An unchanged page writes nothing, so an untouched
    /// resave stays the source file. A database without the page is left as it is (the fresh
    /// builder writes both pages itself).
    pub fn edits(&self, file: &SaveFile) -> Vec<ChunkEdit> {
        let Some(name) = crate::lootsave::db_dump_name(file) else {
            return Vec::new();
        };
        let Ok(dump) = file.dump(&name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, payload) in [
            (GOODS_CHUNK, encode_goods(&self.goods)),
            (CHECK_CHUNK, encode_check(&self.check)),
        ] {
            match dump.chunk(id, 0) {
                Some(c) if c.payload == payload => {}
                Some(c) => out.push(ChunkEdit { id: c.id, payload }),
                None => {}
            }
        }
        out
    }
}

/// Read goods rows; `None` when the length is not a whole number of rows.
pub fn decode_goods(payload: &[u8]) -> Option<GoodsPage> {
    if !payload.len().is_multiple_of(GOODS_ROW_BYTES) {
        return None;
    }
    let mut out = GoodsPage::new();
    for row in payload.as_chunks::<GOODS_ROW_BYTES>().0 {
        let key = u32::from_le_bytes(row.get(0..4)?.try_into().ok()?);
        let sub = u16::from_le_bytes(row.get(4..6)?.try_into().ok()?);
        let value = u32::from_le_bytes(row.get(6..10)?.try_into().ok()?);
        out.insert((key, sub), value);
    }
    Some(out)
}

/// The goods rows in key order.
pub fn encode_goods(page: &GoodsPage) -> Vec<u8> {
    let mut out = Vec::with_capacity(page.len() * GOODS_ROW_BYTES);
    for ((key, sub), value) in page {
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&sub.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Read fifteen-byte rows; `None` when the length is not a whole number of rows.
pub fn decode_check(payload: &[u8]) -> Option<CheckPage> {
    if !payload.len().is_multiple_of(CHECK_ROW_BYTES) {
        return None;
    }
    let mut out = CheckPage::new();
    for row in payload.as_chunks::<CHECK_ROW_BYTES>().0 {
        let key = u32::from_le_bytes(row.get(0..4)?.try_into().ok()?);
        let kind = *row.get(4)?;
        let target = u16::from_le_bytes(row.get(5..7)?.try_into().ok()?);
        let a = u32::from_le_bytes(row.get(7..11)?.try_into().ok()?);
        let b = u32::from_le_bytes(row.get(11..15)?.try_into().ok()?);
        out.insert((key, kind, target), (a, b));
    }
    Some(out)
}

/// The fifteen-byte rows in key order.
pub fn encode_check(page: &CheckPage) -> Vec<u8> {
    let mut out = Vec::with_capacity(page.len() * CHECK_ROW_BYTES);
    for ((key, kind, target), (a, b)) in page {
        out.extend_from_slice(&key.to_le_bytes());
        out.push(*kind);
        out.extend_from_slice(&target.to_le_bytes());
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
    }
    out
}

fn bad(message: String) -> SaveGameError {
    SaveGameError::Chunk(message)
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
    fn the_start_pages_are_the_retail_start_saves() {
        let pages = DbPages::start();
        assert!(pages.goods.is_empty());
        let payload = encode_check(&pages.check);
        assert_eq!(payload.len(), CHECK_ROW_BYTES);
        assert_eq!(payload, [100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn rows_keep_their_key_order_and_values() {
        let mut check = CheckPage::new();
        check.insert((100, 0, 0), (8_861, 0));
        check.insert((100, 1, 2), (539_282, 7));
        check.insert((100, 0, 9), (598_775, 0));
        let bytes = encode_check(&check);
        assert_eq!(bytes.len(), 3 * CHECK_ROW_BYTES);
        assert_eq!(decode_check(&bytes).unwrap(), check);
        // Key order: (100, 0, 0), (100, 0, 9), (100, 1, 2).
        assert_eq!(&bytes[..7], &[100, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[15..22], &[100, 0, 0, 0, 0, 9, 0]);
        assert_eq!(&bytes[30..37], &[100, 0, 0, 0, 1, 2, 0]);

        let mut goods = GoodsPage::new();
        goods.insert((100, 5), 42);
        let g = encode_goods(&goods);
        assert_eq!(decode_goods(&g).unwrap(), goods);
        assert_eq!(g.len(), GOODS_ROW_BYTES);
        assert!(decode_goods(&g[..9]).is_none());
    }
}
