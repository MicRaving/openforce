// SPDX-License-Identifier: GPL-3.0-or-later
//! The hint bar of the start menu's pages (`<>HintExtPreLoad`, `<>HintExtPreMulti`; UI-01-367):
//! while the pointer is on a control the bar at the foot of the page shows the control's short
//! hint and its extended tooltip. The tables below name each control's two ids, as the Init of
//! the character screen (0x009FAE50) and of the free game and LAN pages (0x00981070) set them.

use std::collections::HashMap;

use crate::text::UiStrings;

/// A control: its node name, its short hint (a UI string; 0: none) and its extended tooltip
/// (chunk 2059).
pub type Row = (&'static str, u16, u16);

/// The free game and LAN pages (0x00981070). A name that ends in `*` covers every node that
/// starts with it (a column's cells). The column heads get theirs by text (0x00992190,
/// 0x0099B380).
pub const FREE_GAME: [Row; 25] = [
    ("btBack_Main", 0, 0xc0),
    ("btBack_ChooseChar", 0, 0xc0),
    ("btAccept_Main", 0, 0xc1),
    ("btConnectIP_LANClient", 0x1b13, 0x176),
    ("btGame_LANClient", 0, 0x176),
    ("btGame_LANHost", 0, 0x176),
    ("btPassword_LANHost", 0x1985, 0xd5),
    ("btPassword_LANClient", 0x1985, 0xd5),
    ("btJoin_LANClient*", 0x1982, 0xd3),
    ("btCreateGame_LANClient*", 0x1983, 0xd4),
    ("btRefresh_LANClient*", 0x1b11, 0x175),
    ("btHead_LANClient0", 0, 0xce),
    ("btHead_LANClient1", 0, 0xcf),
    ("btHead_LANClient2", 0, 0xd0),
    ("btHead_LANClient3", 0, 0xd1),
    ("btHead_LANClient5", 0, 0xd2),
    ("cbDifficulty", 0x1bc5, 0x205),
    ("btHead_LANStage0", 0, 0xda),
    ("btHead_LANStageTeam", 0, 0xdb),
    ("btHead_LANStage1", 0, 0xdc),
    ("btHead_LANStage2", 0, 0xdd),
    ("btKickPlayer_LANStage", 0x198a, 0xdf),
    ("btCloseGame_LANStage", 0x198b, 0xe0),
    ("btStartGame_LANStage", 0x198c, 0xe1),
    ("btCancelGame_LANStage", 0x198d, 0xe2),
];

/// The ready-made avatars (0x00BFD998): the name's UI string and the description's tooltip id.
pub const READY_MADE: [(u16, u16); 10] = [
    (0x19ab, 0x139),
    (0x19ac, 0x13a),
    (0x19ad, 0x13b),
    (0x19ae, 0x13c),
    (0x19af, 0x141),
    (0x19b0, 0x13d),
    (0x19b1, 0x13e),
    (0x19b2, 0x142),
    (0x19b3, 0x13f),
    (0x19b4, 0x140),
];

/// The character screen (0x009FAE50) by node name. `slot` is the campaign slot: the third
/// campaign's first button imports an avatar, and the free game (`None`) loads and deletes
/// characters instead of savegames (0x00576530).
pub fn character_screen(slot: Option<u8>) -> [Row; 9] {
    let free = slot.is_none();
    [
        ("btArrowLeft", 0x196b, 0xc2),
        ("btArrowRight", 0x196b, 0xc2),
        if slot == Some(2) {
            ("btPregame0", 0x1cba, 0x222)
        } else {
            ("btPregame0", 0x196d, 0xc4)
        },
        ("btPregame2", 0x196e, 0xc5),
        ("btPregame4", 0x196f, 0xc6),
        ("btPregame6", 0x1965, if free { 0x206 } else { 0xc7 }),
        if free {
            ("btPregame7", 0x1bc1, 0x204)
        } else {
            ("btPregame7", 0x1977, 0xcd)
        },
        ("btBackMain", 0, 0xc0),
        ("btAccept", 0, 0xc1),
    ]
}

/// The texts of a page's controls, looked up once from the player's own data.
#[derive(Clone, Debug, Default)]
pub struct Hints {
    texts: HashMap<&'static str, String>,
}

impl Hints {
    pub fn load(strings: &UiStrings, rows: &[Row]) -> Self {
        Hints {
            texts: rows
                .iter()
                .map(|(name, hint, ext)| (*name, text(strings, *hint, *ext)))
                .collect(),
        }
    }

    /// The bar's text for the node `name`; empty for a control without a tooltip.
    pub fn of(&self, name: &str) -> &str {
        if let Some(text) = self.texts.get(name) {
            return text;
        }
        self.texts
            .iter()
            .find(|(k, _)| k.strip_suffix('*').is_some_and(|p| name.starts_with(p)))
            .map_or("", |(_, text)| text)
    }
}

/// The description of the ready-made avatar with the template name `stem` (`pdm_01p` is the
/// table's first row); empty for another one.
pub fn ready_made(strings: &UiStrings, stem: &str) -> String {
    stem.strip_prefix("pdm_")
        .and_then(|rest| rest.trim_end_matches('p').parse::<usize>().ok())
        .and_then(|n| READY_MADE.get(n.checked_sub(1)?))
        .map(|(name, ext)| text(strings, *name, *ext))
        .unwrap_or_default()
}

/// A control's bar text: the tooltip's own header, else the short hint, over the body. The body is
/// empty while the `ExtendedTooltips` option is off.
pub fn text(strings: &UiStrings, hint: u16, ext: u16) -> String {
    let (header, body) = strings.ext_tooltip(ext).unwrap_or_default();
    let head = if !header.trim().is_empty() || hint == 0 {
        header.to_string()
    } else {
        strings.get(hint)
    };
    crate::statistics::hint_text(&head, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_row_covers_the_nodes_that_start_with_it() {
        let hints = Hints {
            texts: [
                ("btJoin_LANClient*", "join".to_string()),
                ("btBack_Main", "back".to_string()),
            ]
            .into(),
        };
        assert_eq!(hints.of("btJoin_LANClientPage"), "join");
        assert_eq!(hints.of("btJoin_LANClient"), "join");
        assert_eq!(hints.of("btBack_Main"), "back");
        assert_eq!(hints.of("btBack"), "");
    }
}
