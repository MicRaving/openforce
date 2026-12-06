// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS part's building condition (`SF2-SCRIPT-CMD-PLAYERBUILDINGEXISTS`) and the RTS unit kill
//! (`SF2-SCRIPT-CMD-KILLALLRTS`).
//!
//! `PlayerBuildingExists` / `PlayerHasBuilding{Player, UnitType, BuildingId, UpgradeId, Amount,
//! OnlyCompleted}` (`CScriptConditionPlayerBuildingExists`, Evaluate `src: 0x00A17400 [decomp]`):
//! the player's living buildings of that id are counted, finished ones only when `OnlyCompleted`
//! is set, and only those that hold `UpgradeId` when it is not 0; the answer is `count >=
//! Amount`.
//!
//! `PlayerRtsUnitKillInRange{Player, X, Y, Range}` /
//! `...ToEntity{Player, Tag, Range}` (`CScriptActionKillAllRTSUnits`, `src: 0x00A356F0 [decomp]`)
//! kills every RTS unit of the player inside the circle: the execute resolves the player, takes the
//! point (or the tag's position), runs a kind-2 figure query around it (`0x008272E0 [decomp]`) and
//! applies `0x0080AC80(3, 32000)` — the same lethal 32,000-point damage `FigureKill` uses — to a
//! candidate whose `class word` is 2 (`unit category 2`, the chunk-`9006` RTS table, `SF2-DB-UNITID`)
//! and whose owner is the player. Heroes and the avatar (categories 3 and 4) are not RTS units and
//! survive, as do figures outside the range.

use crate::arg::Arg;

use super::{count_at_least, number, resolve_player, GameWorld, KILL_DAMAGE};

impl GameWorld {
    pub(crate) fn building_exists(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let id = args.get(2).and_then(Arg::as_int).unwrap_or(-1);
        let upgrade = args.get(3).and_then(Arg::as_int).unwrap_or(0);
        let amount = args.get(4).and_then(Arg::as_int).unwrap_or(1);
        let only_completed = args.get(5).and_then(Arg::as_int).unwrap_or(0) != 0;
        let owned = self.world.buildings_matching(
            player,
            i64::from(id),
            u16::try_from(upgrade).unwrap_or(0),
            only_completed,
        );
        self.has_known_player(player) && count_at_least(owned, amount)
    }

    /// `PlayerRtsUnitKillInRange{,ToEntity}`: the player's living RTS units (unit category 2)
    /// inside the range of the point, or of the tag's position, die through the health path
    /// (`src: 0x00A356F0` -> `0x008272E0`, `0x0080AC80 [decomp]`).
    pub(crate) fn kill_all_rts(&mut self, args: &[Arg]) {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return;
        };
        if !self.has_known_player(player) {
            return;
        }
        let (at, range) = match args.get(1) {
            Some(Arg::Str(tag)) => {
                let Some(entity) = self.world.living_tagged(tag).next() else {
                    return;
                };
                ([entity.position[0], entity.position[2]], number(args, 2))
            }
            _ => ([number(args, 1), number(args, 2)], number(args, 3)),
        };
        if !at[0].is_finite() || !at[1].is_finite() || !range.is_finite() {
            return;
        }
        let victims: Vec<sf2_game::EntityId> = self
            .world
            .entities()
            .iter()
            .filter(|entity| {
                entity.alive
                    && entity.class == sf2_game::EntityClass::Figure
                    && entity.owner.as_deref() == Some(player)
                    && entity.unit.is_some_and(|unit| unit.category == 2)
                    && (entity.position[0] - at[0]).hypot(entity.position[2] - at[1]) <= range
            })
            .map(|entity| entity.id)
            .collect();
        for id in victims {
            self.world.change_health(id, -KILL_DAMAGE);
        }
    }
}
