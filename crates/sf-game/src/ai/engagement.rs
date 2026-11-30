// SPDX-License-Identifier: GPL-3.0-or-later
//! The player's side of a fight: the contact a fight starts at and the fight-music status the
//! engine derives from the aggro tables.
//!
//! `script/SndSystemInit.lua`'s `SndSetCombatStatus` is fed six tables — `AvatarTargets`,
//! `HeroTargets`, `OtherTargets` (the player's figures and what they fight) and `EnemyAvatar`,
//! `EnemyHero`, `EnemyOther` (the enemies and which player figures they fight). AppSound builds
//! the six at 0x005BD080; 0x005BD680 fills each with `FigureCount`, `AverageHateValue`,
//! `TargetCount` and `LevelDiff` from the figures' ten-entry hate tables (the entry's hate word
//! must be non-zero, the target alive and not a tower). The Lua then chooses the `Combat` track,
//! the `Battle` track, keeps the current one or clears it.
//!
//! The tables are the same hate tables the battle check and the sight pass write
//! (AI-01-16, COMBAT-01-07). A sighting alone leaves the target's hate at zero, so it never
//! starts the music: only an actual engagement does.
//!
//! Ours: the player's figure is found with [`crate::experience::avatar_of`] and the enemy tables
//! group by owner rather than by the engine's local-player flag words; an `Attack` group whose
//! clan names the player's clan counts as a wave launched at the player (AI-01-13).

use crate::figure::{figure_flags, Cell, Figure};
use crate::heroes::KIND_HERO;
use crate::world::World;

/// Figure flag 0x20000: a tower, left out of the combat-status tables.
const NOT_TARGETABLE: u32 = crate::figure::figure_flags::TOWER;

/// One of the six `SndSetCombatStatus` tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CombatGroup {
    /// `FigureCount`: subjects that have at least one target.
    pub figures: u16,
    /// `TargetCount`: their hate-table entries with a non-zero hate word.
    pub targets: u16,
    /// `AverageHateValue`: the mean hate word (the Lua sums it but the thresholds do not use it).
    pub average_hate: u16,
    /// `LevelDiff`: the largest |subject level - target level|, signed subject to target.
    pub level_diff: i16,
}

/// The six tables `SndSetCombatStatus` receives, in the script's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CombatStatus {
    pub avatar_targets: CombatGroup,
    pub hero_targets: CombatGroup,
    pub other_targets: CombatGroup,
    pub enemy_avatar: CombatGroup,
    pub enemy_hero: CombatGroup,
    pub enemy_other: CombatGroup,
}

/// The track type `MusicCombatTrack` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatMusic {
    /// `SndFindTrackByType("Combat")`: a fight around the avatar.
    Combat,
    /// `SndFindTrackByType("Battle")`: a larger battle.
    Battle,
}

impl CombatMusic {
    /// The name for logs and scenario probes.
    pub fn name(self) -> &'static str {
        match self {
            CombatMusic::Combat => "combat",
            CombatMusic::Battle => "battle",
        }
    }
}

impl CombatStatus {
    /// `Sum.FigureCount`: the six `FigureCount`s.
    pub fn total_figures(&self) -> u32 {
        [
            self.avatar_targets,
            self.hero_targets,
            self.other_targets,
            self.enemy_avatar,
            self.enemy_hero,
            self.enemy_other,
        ]
        .iter()
        .map(|g| u32::from(g.figures))
        .sum()
    }

    /// `Sum.LevelDiff`: the largest signed level gap of the six tables.
    pub fn max_level_diff(&self) -> i16 {
        [
            self.avatar_targets,
            self.hero_targets,
            self.other_targets,
            self.enemy_avatar,
            self.enemy_hero,
            self.enemy_other,
        ]
        .iter()
        .map(|g| g.level_diff)
        .max()
        .unwrap_or(0)
    }

    /// `SndSetCombatStatus`'s choice for the track that was playing (`current`): the script's
    /// thresholds, with the tables above. `None` means no fight music.
    pub fn music(&self, current: Option<CombatMusic>) -> Option<CombatMusic> {
        let figures = self.total_figures();
        let diff = self.max_level_diff();
        // A larger battle or a strong enemy.
        if figures >= 7 || diff > 7 {
            return match current {
                None => Some(CombatMusic::Battle),
                // It only switches up once the battle grew further.
                Some(_) if figures >= 12 || diff > 6 => Some(CombatMusic::Battle),
                Some(now) => Some(now),
            };
        }
        // Somebody wants something from the avatar.
        let avatar = self.avatar_targets;
        let enemy_avatar = self.enemy_avatar;
        if (avatar.figures > 0 && avatar.level_diff > -5)
            || (enemy_avatar.figures > 0 && enemy_avatar.level_diff > -4)
            || ((avatar.figures > 0 || enemy_avatar.figures > 0) && figures >= 5)
        {
            return current.or(Some(CombatMusic::Combat));
        }
        // Fighting goes on somewhere while the aggro tables are still populated.
        if current.is_some() && figures > 0 {
            return current;
        }
        None
    }
}

/// Where a fight against the player is, and which figure holds the contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FightContact {
    /// The enemy the player fights (0 for a wave not yet in contact).
    pub figure: u16,
    /// The player figure it fights (0 for a wave).
    pub target: u16,
    /// The cell to mark on the minimap: the enemy's, or the wave's target.
    pub cell: Cell,
    /// The contact is an AI `Attack` group launched at the player, not a hit yet.
    pub wave: bool,
}

fn alive(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

/// Keep the signed gap whose absolute value is the largest (the engine compares magnitudes and
/// stores the sign of the last larger one).
fn keep_gap(best: &mut i16, gap: i16) {
    if gap.unsigned_abs() > best.unsigned_abs() {
        *best = gap;
    }
}

fn add_target(group: &mut CombatGroup, subject: &Figure, target: &Figure, hate: u16) {
    let previous = group.targets;
    let total = u32::from(group.average_hate) * u32::from(previous) + u32::from(hate);
    group.targets = previous.saturating_add(1);
    let average = total / u32::from(group.targets.max(1));
    group.average_hate = u16::try_from(average).unwrap_or(u16::MAX);
    keep_gap(
        &mut group.level_diff,
        i16::from(target.level) - i16::from(subject.level),
    );
}

fn add_subject(group: &mut CombatGroup, subject: &Figure, target: &Figure, hate: u16) {
    group.figures = group.figures.saturating_add(1);
    add_target(group, subject, target, hate);
}

impl World {
    /// Fill the six `SndSetCombatStatus` tables for `player` from the figures' hate tables.
    pub fn combat_status(&self, player: u16) -> CombatStatus {
        let mut status = CombatStatus::default();
        let avatar = crate::experience::avatar_of(self, player);
        for (index, subject) in self.figures() {
            if !alive(subject)
                || subject.flags & NOT_TARGETABLE != 0
                // 0x005BD680 counts only a figure that got aggro (0x1000): the hate table can
                // still hold entries after the figure stood down, and those must not keep the
                // war music playing (owner finding 11-06).
                || !subject.has_flag(figure_flags::GOT_AGGRO)
            {
                continue;
            }
            if subject.owner == player {
                let group = if Some(index) == avatar {
                    &mut status.avatar_targets
                } else if subject.job.task == KIND_HERO {
                    &mut status.hero_targets
                } else {
                    &mut status.other_targets
                };
                let before = group.targets;
                for entry in subject.hate.iter().filter(|e| e.figure != 0 && e.hate != 0) {
                    let Some(target) = self
                        .figure(entry.figure)
                        .filter(|t| alive(t) && t.flags & NOT_TARGETABLE == 0)
                    else {
                        continue;
                    };
                    if !self.enemies(subject, target) {
                        continue;
                    }
                    if group.targets == before && Some(index) == avatar {
                        // The engine sets the avatar's FigureCount to 1 before its entries.
                        group.figures = 1;
                    }
                    add_target(group, subject, target, entry.hate);
                }
                if group.targets != before && Some(index) != avatar {
                    group.figures = group.figures.saturating_add(1);
                }
            } else {
                for entry in subject.hate.iter().filter(|e| e.figure != 0 && e.hate != 0) {
                    let Some(target) = self
                        .figure(entry.figure)
                        .filter(|t| alive(t) && t.flags & NOT_TARGETABLE == 0)
                    else {
                        continue;
                    };
                    if target.owner != player {
                        continue;
                    }
                    let group = if Some(entry.figure) == avatar {
                        &mut status.enemy_avatar
                    } else if target.job.task == KIND_HERO {
                        &mut status.enemy_hero
                    } else {
                        &mut status.enemy_other
                    };
                    add_subject(group, subject, target, entry.hate);
                }
            }
        }
        status
    }

    /// The first actual fight against `player`: an enemy's hate table holds a player figure above
    /// the engaged aggro, or a player figure holds a hostile one. Sightings alone carry no hate,
    /// so they are not contacts.
    pub fn fight_contact(&self, player: u16) -> Option<FightContact> {
        // An enemy attacking the player first: the red mark belongs on the enemy.
        for (index, enemy) in self.figures() {
            if enemy.owner == player || !alive(enemy) || enemy.flags & NOT_TARGETABLE != 0 {
                continue;
            }
            for entry in enemy
                .hate
                .iter()
                .filter(|e| e.figure != 0 && e.aggro >= self.rules.engaged_aggro && e.hate != 0)
            {
                let Some(target) = self.figure(entry.figure).filter(|t| alive(t)) else {
                    continue;
                };
                if target.owner != player {
                    continue;
                }
                return Some(FightContact {
                    figure: index,
                    target: entry.figure,
                    cell: enemy.cell,
                    wave: false,
                });
            }
        }
        // A player figure that hit or shot an enemy: the enemy is the contact.
        for (index, figure) in self.figures() {
            if figure.owner != player || !alive(figure) || figure.flags & NOT_TARGETABLE != 0 {
                continue;
            }
            for entry in figure
                .hate
                .iter()
                .filter(|e| e.figure != 0 && e.aggro >= self.rules.engaged_aggro && e.hate != 0)
            {
                let Some(target) = self.figure(entry.figure).filter(|t| alive(t)) else {
                    continue;
                };
                if self.enemies(figure, target) {
                    return Some(FightContact {
                        figure: entry.figure,
                        target: index,
                        cell: target.cell,
                        wave: false,
                    });
                }
            }
        }
        None
    }

    /// An AI `Attack` group of a clan whose enemy is the player's clan: the wave is on its way,
    /// before its first member has hit. The mark is the wave's target, else its leader's cell.
    pub fn enemy_attack_wave(&self, _player: u16) -> Option<FightContact> {
        for clan in self.ai.clans.values() {
            if clan.enemy != crate::ai::PLAYER_CLAN {
                continue;
            }
            for group in clan.goal.groups.values() {
                let crate::ai::Activity::Attack { target, .. } = &group.activity else {
                    continue;
                };
                let Some(&member) = group.members.iter().next() else {
                    continue;
                };
                let cell = if *target != Cell::default() {
                    *target
                } else if group.leader != 0 {
                    group.leader_cell
                } else {
                    let Some(f) = self.figure(member) else {
                        continue;
                    };
                    f.cell
                };
                return Some(FightContact {
                    figure: member,
                    target: 0,
                    cell,
                    wave: true,
                });
            }
        }
        None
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
    use crate::ai::{Activity, Area, Clan, Goal, GoalDetail, GoalKind, Group, HomePoint};
    use crate::battle::{BattleRules, RaceBattle};
    use crate::figure::HateEntry;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;

    const PLAYER: u8 = 1;
    const BEAST: u8 = 2;

    fn world() -> World {
        let row = |faction| RaceBattle {
            faction,
            vis_day: 12,
            vis_night: 12,
            hear_range: 3,
            aggro_range: 60,
            ..RaceBattle::default()
        };
        let rules = BattleRules::from_rows(
            &[(PLAYER, row(1)), (BEAST, row(2))],
            &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
        );
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.set_battle_rules(rules);
        w
    }

    fn figure(owner: u16, race: u8, level: u8, x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner,
            race,
            level,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.life.base = 100;
        f
    }

    fn hate(figure: u16, aggro: u16, value: u16) -> HateEntry {
        HateEntry {
            figure,
            aggro,
            hate: value,
        }
    }

    #[test]
    fn the_six_tables_split_the_avatar_heroes_and_other_figures() {
        let mut w = world();
        let mut avatar = figure(1, PLAYER, 3, 20, 20);
        avatar.job.task = crate::figure::KIND_AVATAR;
        avatar.hate[0] = hate(20, 12_000, 400);
        w.insert(1, avatar);
        let mut fighter = figure(1, PLAYER, 2, 21, 20);
        fighter.hate[0] = hate(21, 12_000, 200);
        w.insert(2, fighter);
        let mut hero = figure(1, PLAYER, 4, 22, 20);
        hero.job.task = KIND_HERO;
        hero.hate[0] = hate(22, 12_000, 600);
        w.insert(3, hero);
        let mut monster = figure(0, BEAST, 5, 30, 20);
        monster.hate[0] = hate(1, 12_000, 500);
        w.insert(20, monster);
        let mut wolf = figure(0, BEAST, 1, 31, 20);
        wolf.hate[0] = hate(2, 12_000, 300);
        w.insert(21, wolf);
        let mut bear = figure(0, BEAST, 6, 32, 20);
        bear.hate[0] = hate(3, 12_000, 700);
        w.insert(22, bear);

        // The six tables count only a figure that got aggro (0x1000; 0x005BD680).
        for slot in [1u16, 2, 3, 20, 21, 22] {
            w.figure_mut(slot).unwrap().flags |= figure_flags::GOT_AGGRO;
        }

        let s = w.combat_status(1);
        assert_eq!(
            s.avatar_targets,
            CombatGroup {
                figures: 1,
                targets: 1,
                average_hate: 400,
                level_diff: 2
            }
        );
        assert_eq!(
            s.other_targets,
            CombatGroup {
                figures: 1,
                targets: 1,
                average_hate: 200,
                level_diff: -1
            }
        );
        assert_eq!(
            s.hero_targets,
            CombatGroup {
                figures: 1,
                targets: 1,
                average_hate: 600,
                level_diff: 2
            }
        );
        assert_eq!(
            s.enemy_avatar,
            CombatGroup {
                figures: 1,
                targets: 1,
                average_hate: 500,
                level_diff: -2
            }
        );
        assert_eq!(s.enemy_other.figures, 1);
        assert_eq!(s.enemy_hero.figures, 1);
        assert_eq!(s.total_figures(), 6);
        assert_eq!(s.max_level_diff(), 2);
    }

    #[test]
    fn the_script_thresholds_choose_combat_battle_or_silence() {
        let mut s = CombatStatus::default();
        assert_eq!(s.music(None), None);
        // A lone non-avatar fight is below every threshold (the script would stay silent).
        s.enemy_other = CombatGroup {
            figures: 1,
            targets: 1,
            average_hate: 100,
            level_diff: 0,
        };
        assert_eq!(s.music(None), None);
        // The avatar is attacked: the combat track.
        s.enemy_avatar = CombatGroup {
            figures: 1,
            targets: 1,
            average_hate: 100,
            level_diff: 0,
        };
        assert_eq!(s.music(None), Some(CombatMusic::Combat));
        assert_eq!(
            s.music(Some(CombatMusic::Battle)),
            Some(CombatMusic::Battle)
        );
        // Seven figures are a battle, and the current track holds until it grows to twelve.
        let mut s = CombatStatus::default();
        s.avatar_targets.figures = 7;
        s.avatar_targets.targets = 7;
        assert_eq!(s.music(None), Some(CombatMusic::Battle));
        assert_eq!(
            s.music(Some(CombatMusic::Combat)),
            Some(CombatMusic::Combat),
            "seven to eleven figures keep the combat track"
        );
        s.avatar_targets.figures = 12;
        assert_eq!(
            s.music(Some(CombatMusic::Combat)),
            Some(CombatMusic::Battle)
        );
        // A strong enemy is a battle even alone.
        let mut s = CombatStatus::default();
        s.avatar_targets.figures = 1;
        s.avatar_targets.level_diff = 8;
        assert_eq!(s.music(None), Some(CombatMusic::Battle));
        // No tables, no track.
        let mut s = CombatStatus::default();
        s.avatar_targets.figures = 1;
        s.avatar_targets.level_diff = -5;
        assert_eq!(s.music(None), None, "the enemy is five levels weaker");
    }

    #[test]
    fn a_stood_down_figure_with_a_stale_table_starts_no_war_music() {
        // The owner's round-47 finding: war music started regularly without a fight. The hate
        // table keeps its entries after the figure stands down, but 0x005BD680 counts only a
        // figure with GOT_AGGRO (0x1000), so the tables stay empty and no track starts.
        let mut w = world();
        let mut monster = figure(0, BEAST, 5, 30, 20);
        monster.flags |= figure_flags::AGGROED;
        monster.hate[0] = hate(1, 12_000, 500);
        w.insert(20, monster);
        w.insert(1, figure(1, PLAYER, 1, 20, 20));
        let s = w.combat_status(1);
        assert_eq!(s.total_figures(), 0);
        assert_eq!(s.music(None), None);
        // The real fight sets GOT_AGGRO, and the same table now counts (one figure, below the
        // script's five/seven threshold: still silent).
        w.figure_mut(20).unwrap().flags |= figure_flags::GOT_AGGRO;
        assert_eq!(w.combat_status(1).total_figures(), 1);
        assert_eq!(w.combat_status(1).music(None), None);
        // An enemy of the avatar is audible: the EnemyAvatar table starts the Combat track.
        let mut avatar = w.figure(1).unwrap().clone();
        avatar.job.task = crate::figure::KIND_AVATAR;
        avatar.level = 5;
        w.insert(1, avatar);
        assert!(w.combat_status(1).music(None).is_some());
    }

    #[test]
    fn a_sighting_has_no_hate_and_the_first_hit_makes_the_contact() {
        let mut w = world();
        let avatar = figure(1, PLAYER, 1, 20, 20);
        w.insert(1, avatar);
        let mut monster = figure(0, BEAST, 1, 22, 20);
        // Sight aggro only: no hate word, no contact.
        monster.hate[0] = hate(1, 900, 0);
        w.insert(20, monster);
        assert_eq!(w.fight_contact(1), None);
        // The first hit engages.
        w.figure_mut(20).unwrap().hate[0] =
            hate(1, crate::rules::Rules::default().engaged_aggro, 100);
        let contact = w.fight_contact(1).unwrap();
        assert_eq!(
            (contact.figure, contact.target, contact.cell),
            (20, 1, Cell::new(22, 20))
        );
        // The player's blow sets the player's own table too.
        w.figure_mut(20).unwrap().hate[0] = hate(1, 0, 0);
        w.figure_mut(1).unwrap().hate[0] =
            hate(20, crate::rules::Rules::default().engaged_aggro, 100);
        assert_eq!(w.fight_contact(1).unwrap().figure, 20);
    }

    #[test]
    fn an_attack_group_of_the_player_own_clan_is_a_wave() {
        let mut w = world();
        w.insert(20, figure(0, BEAST, 1, 5, 5));
        let mut goal = Goal {
            kind: GoalKind::Agressive,
            pool: 0,
            groups: BTreeMap::new(),
            group_size: 4,
            initialized: true,
            joins: 0,
            detail: GoalDetail::Plain,
        };
        goal.groups.insert(
            1,
            Group {
                kind: 8,
                size: 1,
                members: BTreeSet::from([20]),
                leader: 20,
                leader_cell: Cell::new(7, 7),
                leader_speed: 100,
                status: 0,
                result: 0,
                alarmed: false,
                activity: Activity::attack(28, Area::default()),
                formation: 0,
            },
        );
        w.ai.clans.insert(
            26,
            Clan {
                race: BEAST,
                members: BTreeSet::from([20]),
                home: HomePoint::default(),
                enemy: 28,
                goal,
            },
        );
        let wave = w.enemy_attack_wave(1).unwrap();
        assert!(wave.wave);
        assert_eq!(wave.cell, Cell::new(7, 7));
    }
}
