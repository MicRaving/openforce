// SPDX-License-Identifier: GPL-3.0-or-later
//! The clan object, re-exported from `sf2-game` (`SF2-AI-CLAN`): the state a seat reads and writes
//! through its view. The engine keeps one `CAiClan` per AI player and every script lever reaches
//! it, so the world owns it ([`sf2_game::clan`]); this crate decides on it, it does not keep a
//! second copy.

pub use sf2_game::clan::{
    ActivationState, ClanParams, ClanState as Clan, EnemyList, GoodsMap, Group, Groups, Influence,
    InfluenceGrid, StrategicMap, TechAllow, HOME_DEFAULT,
};
