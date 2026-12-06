// SPDX-License-Identifier: GPL-3.0-or-later
//! The script side of a dead party member (`SF2-HEROES-C-*`, `SF2-SCRIPT-CMD-SPAWNAVATAR`): the
//! scripted avatar spawn, and the game over the world raises when a skull fills.
//!
//! The other classes that meet a corpse need nothing of their own: `FigureIsAlive{<tag>}` asks
//! for a living carrier and the death handler renames the dead one to `<tag>_DEAD`, which is
//! also the name `PlayerGameOver`'s default avatar argument and the loot actions use.

use std::rc::Rc;

use super::{resolve_player, GameOver, GameWorld, LookAt};
use crate::arg::Arg;

impl GameWorld {
    /// `AvatarSpawn{Player, X, Y, Direction}` and `AvatarSpawnToEntity{Player, TargetTag,
    /// Direction}` (`CScriptActionSpawnAvatar`, `src: 0x00862450 [decomp]`): the player's avatar
    /// is spawned at the point when it has no figure; a dead one comes back revived
    /// ([`sf2_game::World::spawn_avatar`]). The direction is kept as a look-at request.
    pub(super) fn spawn_avatar(&mut self, args: &[Arg]) {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return;
        };
        let (at, direction) = match args.get(1) {
            Some(Arg::Str(tag)) => (self.living_or_corpse_point(tag), args.get(2)),
            _ => {
                let number = |at: usize| args.get(at).and_then(Arg::as_f64).map(|v| v as f32);
                (
                    number(1)
                        .zip(number(2))
                        .map(|(x, y)| [x, y])
                        .filter(|p| p.iter().all(|v| v.is_finite())),
                    args.get(3),
                )
            }
        };
        let direction = direction.and_then(Arg::as_f64).unwrap_or(0.0) as f32;
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let Some(at) = at else {
            return;
        };
        if let Ok(id) = self.world.spawn_avatar(&stack, player, at) {
            if let Some(tag) = self.world.entity(id).and_then(|e| e.tag.clone()) {
                self.look_at.insert(tag, LookAt::Direction(direction));
            }
        }
    }

    /// Where the tag stands: its first living carrier, else its corpse (a script names the dead
    /// avatar `<player>Avatar_DEAD`, `[trace 2026-12-02-s1]`).
    fn living_or_corpse_point(&self, tag: &str) -> Option<[f32; 2]> {
        self.world
            .living_tagged(tag)
            .next()
            .or_else(|| {
                self.world
                    .entities_tagged(tag)
                    .find(|e| self.world.is_corpse(e.id))
            })
            .map(|e| [e.position[0], e.position[2]])
    }

    /// Run the world's step and report the players whose skull filled in it as a game over, with
    /// the two empty strings the engine's check hands the notification
    /// (`src: 0x007E2700 [decomp]`).
    pub(super) fn step_world(&mut self) {
        let before = self.world.fallen_players();
        self.world.step();
        for player in self.world.fallen_players() {
            if !before.contains(&player) {
                self.staging.game_over.push(GameOver {
                    player,
                    avatar: String::new(),
                    text: String::new(),
                });
            }
        }
    }
}
