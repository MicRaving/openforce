// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory panel: the hero's backpack and purse over the 3D view (`UI-01-34`, `LOOT-01-6`).
//!
//! The panel is the tier-1 inventory container `ui_cnt_inventory_t1_border` (266 x 329, the size
//! read from the install's mesh) with the 15 x 15 coin icons, placed where the original's left
//! container sits in the inventory window (`crate::questbook`, which draws the window frame and
//! the close button). The original's per-widget rectangles are not extracted yet (`UI-01-34`), so
//! the **layout inside the container is draft**: a grid of 57 x 57 slots (the size of
//! `ui_btn_inv_itemselection`) under the frame's header, the purse as three coin counters under
//! the grid. Items are drawn as their names (the item icons are not read yet).
//!
//! The panel reads nothing from the simulation: the app gives it an [`InventoryView`].

use sf_render::hud::{Rect, Surface};
use sf_render::R;

use crate::assets::AssetLoader;
use crate::hud::{rect, Area};
use crate::skin::Skin;
use crate::text::FontSet;

/// Where the panel sits on the canvas: the window's left container `<>cntSlottableL`, at
/// (67, 49) inside the inventory window at (34, 91) (exact, `0x009B4870` / `0x009E7550`).
pub const PANEL_POS: (i32, i32) = (101, 140);
/// The frame's size (exact: read from `ui_cnt_inventory_t1_border`).
pub const PANEL_SIZE: (u32, u32) = (266, 329);
/// Slots per row and rows (draft).
pub const COLUMNS: usize = 4;
pub const ROWS: usize = 4;
/// A slot's side (the `ui_btn_inv_itemselection` mesh is 57 x 56).
pub const SLOT: u32 = 57;
/// The first slot, relative to the panel (draft).
const GRID_ORIGIN: (i32, i32) = (18, 48);
const COIN_ROW_Y: i32 = 290;
const LABEL_FONT: u8 = 6;
const SLOT_BACK: [u8; 4] = [18, 14, 10, 200];
const SLOT_EDGE: [u8; 4] = [96, 80, 48, 255];
const NAME_COLOUR: [u8; 3] = [235, 225, 190];
const COUNT_COLOUR: [u8; 3] = [255, 255, 255];

/// One occupied slot as the panel shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InventoryRow {
    pub slot: u16,
    pub name: String,
    pub count: u16,
}

/// What the panel shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct InventoryView {
    /// Occupied slots, in slot order.
    pub rows: Vec<InventoryRow>,
    /// The purse in copper (100 copper = 1 silver, 100 silver = 1 gold).
    pub copper: u32,
}

/// The panel's art.
pub struct InventoryPanel {
    border: Skin,
    coins: [Skin; 3],
}

/// The rectangle of grid cell `i` (row-major), in canvas pixels.
pub fn slot_area(i: usize) -> Area {
    let (col, row) = (i % COLUMNS, i / COLUMNS);
    (
        PANEL_POS.0 + GRID_ORIGIN.0 + (SLOT as i32 + 2) * i32::try_from(col).unwrap_or(0),
        PANEL_POS.1 + GRID_ORIGIN.1 + (SLOT as i32 + 2) * i32::try_from(row).unwrap_or(0),
        SLOT,
        SLOT,
    )
}

/// Whether a canvas position is on the panel.
pub fn contains(x: i32, y: i32) -> bool {
    let (px, py) = PANEL_POS;
    x >= px && y >= py && x < px + PANEL_SIZE.0 as i32 && y < py + PANEL_SIZE.1 as i32
}

/// Split copper into (gold, silver, copper).
pub fn split_copper(copper: u32) -> (u32, u32, u32) {
    (copper / 10_000, copper / 100 % 100, copper % 100)
}

/// The coin a bank page's four `<>imgChooseCoin%u` images (26 x 26) show for the tier the window
/// keeps at `+0xE35C`: 0 gold, 1 silver, 2 copper - `ui_btn_inv_coin_<tier>_26x26.msh`, built as
/// `ui_btn_inv_coin_%s_26x26.msh` from the tier's word (0x009C6D10). Any other value answers
/// `None`: the four images are then disabled and draw no coin. The amounts themselves come from
/// the copper split (LOOT-01-3). The inventory page's own purse stays the original's three
/// 15 x 15 counters (UI-01-34 Q2); the 26 x 26 tier coin belongs to the bank page (CUiCBank,
/// UI-01-99), which this shell does not build yet.
pub fn coin_tier_mesh(tier: i32) -> Option<&'static str> {
    match tier {
        0 => Some("ui_btn_inv_coin_gold_26x26"),
        1 => Some("ui_btn_inv_coin_silver_26x26"),
        2 => Some("ui_btn_inv_coin_copper_26x26"),
        _ => None,
    }
}

impl InventoryPanel {
    /// Load the panel's meshes and textures.
    pub fn build(loader: &mut AssetLoader) -> R<InventoryPanel> {
        Ok(InventoryPanel {
            border: Skin::load(loader, "ui_cnt_inventory_t1_border")?,
            coins: [
                Skin::load(loader, "ui_btn_inv_coin_gold_15x15")?,
                Skin::load(loader, "ui_btn_inv_coin_silver_15x15")?,
                Skin::load(loader, "ui_btn_inv_coin_copper_15x15")?,
            ],
        })
    }

    /// The frame's measured size (for tests against [`PANEL_SIZE`]).
    pub fn frame_size(&self) -> (u32, u32) {
        self.border.size()
    }

    /// Draw the panel with its slots, the item names and the purse.
    pub fn draw(&self, surface: &mut Surface, fonts: &FontSet, view: &InventoryView) {
        let (px, py) = PANEL_POS;
        self.border.draw(surface, px, py);
        let Some(face) = fonts.get(LABEL_FONT) else {
            return;
        };
        let line = i32::from(face.table().line_height());
        // Title, centred in the header.
        for (i, row) in (0..COLUMNS * ROWS).map(|i| (i, view.rows.get(i))) {
            let (x, y, w, h) = slot_area(i);
            let r = Rect::new(x, y, w, h);
            surface.fill_rect(r, SLOT_EDGE);
            surface.fill_rect(Rect::new(x + 1, y + 1, w - 2, h - 2), SLOT_BACK);
            let Some(row) = row else { continue };
            // The name, wrapped on spaces into at most three lines of the slot's width.
            let mut lines: Vec<String> = Vec::new();
            for word in row.name.split_whitespace() {
                match lines.last_mut() {
                    Some(last) if face.text_width(&format!("{last} {word}")) <= w - 6 => {
                        last.push(' ');
                        last.push_str(word);
                    }
                    _ => lines.push(word.to_string()),
                }
            }
            for (n, text) in lines.iter().take(3).enumerate() {
                let mut text = text.clone();
                while face.text_width(&text) > w - 4 && text.pop().is_some() {}
                face.draw_text_tinted(
                    surface,
                    x + 3,
                    y + 3 + line * i32::try_from(n).unwrap_or(0),
                    &text,
                    NAME_COLOUR,
                );
            }
            if row.count > 1 {
                let text = row.count.to_string();
                let tw = i32::try_from(face.text_width(&text)).unwrap_or(0);
                face.draw_text_tinted(
                    surface,
                    x + w as i32 - tw - 3,
                    y + h as i32 - line - 2,
                    &text,
                    COUNT_COLOUR,
                );
            }
        }
        if view.rows.len() > COLUMNS * ROWS {
            let text = format!("+{}", view.rows.len() - COLUMNS * ROWS);
            face.draw_text_tinted(surface, px + 20, py + 270, &text, NAME_COLOUR);
        }
        // The purse: gold, silver, copper.
        let (g, s, c) = split_copper(view.copper);
        for (i, (coin, amount)) in self.coins.iter().zip([g, s, c]).enumerate() {
            let x = px + 24 + 78 * i32::try_from(i).unwrap_or(0);
            coin.draw(surface, x, py + COIN_ROW_Y);
            face.draw_text_tinted(
                surface,
                x + 20,
                py + COIN_ROW_Y,
                &amount.to_string(),
                COUNT_COLOUR,
            );
        }
    }
}

/// The panel's rectangle as a drawing [`Rect`].
pub fn panel_rect() -> Rect {
    rect((PANEL_POS.0, PANEL_POS.1, PANEL_SIZE.0, PANEL_SIZE.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copper_splits_into_the_three_coins() {
        assert_eq!(split_copper(0), (0, 0, 0));
        assert_eq!(split_copper(10_000), (1, 0, 0));
        assert_eq!(split_copper(123_456), (12, 34, 56));
    }

    #[test]
    fn the_coin_button_shows_one_tier_and_nothing_for_any_other_value() {
        // 0x009C6D10: 0 gold, 1 silver, 2 copper, every other value no coin.
        assert_eq!(coin_tier_mesh(0), Some("ui_btn_inv_coin_gold_26x26"));
        assert_eq!(coin_tier_mesh(1), Some("ui_btn_inv_coin_silver_26x26"));
        assert_eq!(coin_tier_mesh(2), Some("ui_btn_inv_coin_copper_26x26"));
        assert_eq!(coin_tier_mesh(3), None);
        assert_eq!(coin_tier_mesh(-1), None);
    }

    #[test]
    fn the_grid_fits_inside_the_frame_and_above_the_purse() {
        let last = slot_area(COLUMNS * ROWS - 1);
        assert!(last.0 + last.2 as i32 <= PANEL_POS.0 + PANEL_SIZE.0 as i32);
        assert!(last.1 + last.3 as i32 <= PANEL_POS.1 + COIN_ROW_Y);
        assert!(contains(PANEL_POS.0, PANEL_POS.1));
        assert!(!contains(PANEL_POS.0 - 1, PANEL_POS.1));
    }
}
