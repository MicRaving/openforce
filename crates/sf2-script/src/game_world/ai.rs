// SPDX-License-Identifier: GPL-3.0-or-later
//! The AI clan actions of `GdsActionsAi.lua` (`SF2-SCRIPT-CMD-AIACTIONS`, `SF2-AI-CLAN`).
//!
//! Every action resolves the player name and writes the world's clan state
//! ([`sf2_game::World::clan_state_or_insert`]): `PlayerActivate` and `AIPlayerDeactivate` move the
//! activation state, the enemy list actions fill the three slots at `clan+0x1A8 + 0x08`
//! (`0x00A495E0` add, `0x00A480A0` remove), the five parameter setters and the generic one write the
//! map at `+0x20` (`0x00A47F90`), and the two tech actions feed the allow list the branching walk
//! asks (`SF2-AI-TECHTREE`).
//!
//! The engine's guard is the clan entity: `0x00864090` resolves the name, and an entity that is
//! not a clan (kind `0xB`) changes nothing. An AI clan is one per player row (`SF2-AI-OBJECTS`), so
//! the port's guard is that the name resolves to a player of the map; a tag with no player behind
//! it does nothing.

use sf2_data::ai::ClanParameter;

use crate::arg::Arg;

use super::{resolve_player, GameWorld};

impl GameWorld {
    /// The clan state of a scripted player, created on the first write (the engine's map load
    /// makes one per AI player). `None` when the name names no player of this map.
    fn clan_mut(&mut self, player: &str) -> Option<&mut sf2_game::ClanState> {
        let player = resolve_player(player);
        if player.is_empty() || !self.has_known_player(player) {
            return None;
        }
        Some(self.world.clan_state_or_insert(player))
    }

    /// The player name of a clan action's first argument, resolved and checked.
    fn ai_player(args: &[Arg]) -> Option<&str> {
        let player = resolve_player(args.first().and_then(Arg::as_str)?);
        (!player.is_empty()).then_some(player)
    }

    /// `PlayerActivate{Player}` (`CScriptActionActivateClan`, `src: 0x00A20540` ->
    /// `0x00863FF0 [decomp]`): the clan goes to activation state 2 and decides from the next tick.
    pub(crate) fn activate_clan(&mut self, args: &[Arg]) {
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        let _ = self.world.activate_clan(player);
    }

    /// `AIPlayerDeactivate{Player}` (`CScriptActionAiDeActivateClan`, Execute `0x00A20550` ->
    /// `0x00864090` -> `0x00A3C940 [decomp]`): activation state 3; the entities stay and the clan
    /// decides nothing (`SF2-AI-ACTIVATION`). A later `PlayerActivate` sets 2 again.
    pub(crate) fn deactivate_clan(&mut self, args: &[Arg]) {
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        let _ = self.world.deactivate_clan(player);
    }

    /// `AIEnemyListClear{Player}` (`CScriptActionAiClearEnemyList`).
    pub(crate) fn ai_enemy_list_clear(&mut self, args: &[Arg]) {
        if let Some(clan) = Self::ai_player(args).and_then(|player| self.clan_mut(player)) {
            clan.enemies.clear();
        }
    }

    /// `AIEnemyAdd{Player, Tag}` (`CScriptActionAiAddEnemy`): the tag joins the enemy list.
    pub(crate) fn ai_enemy_add(&mut self, args: &[Arg]) {
        let Some(tag) = args.get(1).and_then(Arg::as_str) else {
            return;
        };
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        if let Some(clan) = self.clan_mut(player) {
            clan.enemies.add(tag);
        }
    }

    /// `AIEnemyRemove{Player, Tag}` (`CScriptActionAiRemoveEnemy`).
    pub(crate) fn ai_enemy_remove(&mut self, args: &[Arg]) {
        let Some(tag) = args.get(1).and_then(Arg::as_str) else {
            return;
        };
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        if let Some(clan) = self.clan_mut(player) {
            clan.enemies.remove(tag);
        }
    }

    /// Write one clan parameter (`0x00A47F90`): the value a script number names, an absent or
    /// negative one as 0.
    fn ai_set_parameter(&mut self, player: &str, id: u8, value: &Arg) {
        let value = value.as_f64().map_or(0, |v| {
            if v.is_finite() && v > 0.0 {
                v.trunc() as u32
            } else {
                0
            }
        });
        if let Some(clan) = self.clan_mut(player) {
            clan.params.set(id, value);
        }
    }

    /// One of the five concrete setters (`0x00A20890`..`0x00A20910`): the player and the value.
    fn ai_set_named_parameter(&mut self, args: &[Arg], parameter: ClanParameter) {
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        let Some(value) = args.get(1) else {
            return;
        };
        self.ai_set_parameter(player, parameter.id(), value);
    }

    /// `AIAttackFrequencySet{Player, Minutes}` (`CScriptActionAiSetClanParameterAttackFrequency`,
    /// `src: 0x00A20890`): parameter 0, the attack frequency in minutes.
    pub(crate) fn ai_attack_frequency_set(&mut self, args: &[Arg]) {
        self.ai_set_named_parameter(args, ClanParameter::AttackFrequency);
    }

    /// `AITroupSizeSet{Player, Size}` (`CScriptActionAiSetClanParameterTroupsize`,
    /// `src: 0x00A208B0`): parameter 1.
    pub(crate) fn ai_troup_size_set(&mut self, args: &[Arg]) {
        self.ai_set_named_parameter(args, ClanParameter::TroupSize);
    }

    /// `AIMilitaryOffensiveSet{Player, Value}` (`CScriptActionAiSetClanParameterMilitaryOffensive`,
    /// `src: 0x00A208D0`): parameter 2.
    pub(crate) fn ai_military_offensive_set(&mut self, args: &[Arg]) {
        self.ai_set_named_parameter(args, ClanParameter::MilitaryOffensivePercent);
    }

    /// `AIConstructionOffensiveSet{Player, Value}`
    /// (`CScriptActionAiSetClanParameterConstructionOffensive`, `src: 0x00A208F0`): parameter 3.
    pub(crate) fn ai_construction_offensive_set(&mut self, args: &[Arg]) {
        self.ai_set_named_parameter(args, ClanParameter::ConstructionOffensivePercent);
    }

    /// `AILevelSet{Player, Level}` (`CScriptActionAiSetClanParameterLevel`, `src: 0x00A20910`):
    /// parameter 4.
    pub(crate) fn ai_level_set(&mut self, args: &[Arg]) {
        self.ai_set_named_parameter(args, ClanParameter::Level);
    }

    /// `AIUnitTimerSet{Player, Type, Value}` (`CScriptActionAiSetClanParameterGeneric`,
    /// `src: 0x00A20870`): the definition pins `Type = 6` and passes the value after it, so the
    /// parameter this moves is the Clockwork unit timer (`SF2-AI-PARAMS`).
    pub(crate) fn ai_unit_timer_set(&mut self, args: &[Arg]) {
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        let Some(kind) = args.get(1).and_then(Arg::as_int) else {
            return;
        };
        let Some(value) = args.get(2) else {
            return;
        };
        let Ok(kind) = u8::try_from(kind) else {
            return;
        };
        self.ai_set_parameter(player, kind, value);
    }

    /// `AITechTreeGiveAll{Player}` (`CScriptActionAiFullTechtree`): everything the tree holds.
    pub(crate) fn ai_tech_tree_give_all(&mut self, args: &[Arg]) {
        if let Some(clan) = Self::ai_player(args).and_then(|player| self.clan_mut(player)) {
            clan.tech.give_all();
        }
    }

    /// `AITechTreeAddBuilding{Player, Building}` (constant 0) and
    /// `AITechTreeAddBuildingUpgrade{Player, Upgrade}` (constant 1), both
    /// `CScriptActionAiAddToTechtree`: one more id joins the allow list.
    pub(crate) fn ai_tech_tree_add(&mut self, args: &[Arg]) {
        let Some(id) = args.get(1).and_then(Arg::as_int) else {
            return;
        };
        let Ok(id) = u16::try_from(id) else {
            return;
        };
        // The third argument is the two records' constant: 0 a building, 1 an upgrade.
        let upgrade = args.get(2).and_then(Arg::as_int).unwrap_or(0) != 0;
        let Some(player) = Self::ai_player(args) else {
            return;
        };
        if let Some(clan) = self.clan_mut(player) {
            if upgrade {
                clan.tech.add_upgrade(id);
            } else {
                clan.tech.add_building(id);
            }
        }
    }
}
