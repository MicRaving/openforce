// SPDX-License-Identifier: GPL-3.0-or-later
//! The four difficulties (AI-02-05). They differ in how often the seat looks and acts (reaction
//! time), how many commands it may send (APM), how well it fights (micro) and how good its
//! choices are (decision quality). None of them changes a rule, a cost or a resource.
//!
//! A race's [`crate::profile::AiProfile`] may then shift three of the choices these parameters
//! make - the attack margin, the first raid's clock and the home crew - and pick a defence preset,
//! always inside the bounds of [`crate::profile`] (AI-02-41, owner D5). Reaction time, APM, micro
//! and decision quality are never touched by a profile.

use serde::{Deserialize, Serialize};
use sf_game::ai::FreeGameRaid;

/// A seat's difficulty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Difficulty {
    Easy,
    Medium,
    Hard,
    Extreme,
}

impl Difficulty {
    pub const ALL: [Difficulty; 4] = [
        Difficulty::Easy,
        Difficulty::Medium,
        Difficulty::Hard,
        Difficulty::Extreme,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Difficulty::Easy => "easy",
            Difficulty::Medium => "medium",
            Difficulty::Hard => "hard",
            Difficulty::Extreme => "extreme",
        }
    }

    /// The level number a save and the world's seat table keep (0 Easy ..= 3 Extreme).
    pub fn level(self) -> u8 {
        match self {
            Difficulty::Easy => 0,
            Difficulty::Medium => 1,
            Difficulty::Hard => 2,
            Difficulty::Extreme => 3,
        }
    }

    /// The difficulty of a level number (above 3: Extreme).
    pub fn from_level(level: u8) -> Difficulty {
        match level {
            0 => Difficulty::Easy,
            1 => Difficulty::Medium,
            2 => Difficulty::Hard,
            _ => Difficulty::Extreme,
        }
    }

    pub fn parse(text: &str) -> Option<Difficulty> {
        Difficulty::ALL
            .into_iter()
            .find(|d| d.name().eq_ignore_ascii_case(text))
    }

    /// The parameters of the difficulty.
    pub fn params(self) -> Params {
        match self {
            Difficulty::Easy => Params {
                period: 40,
                jitter: 20,
                apm: 30,
                focus_fire: false,
                kite: false,
                pull_back_hurt: 0,
                hero_retreat: 15,
                retreat_ratio: 0.0,
                attack_margin: 0.9,
                first_raid_wait: 12_000,
                home_crew: 5,
                first_attack: (4, 7),
                army_share: 0.4,
                workers: 12,
                inattention: 250,
                save_for_plans: false,
                tech: 2,
                regroup: false,
                flank: false,
                defence: Defence::Light,
                raid: FreeGameRaid::default(),
                scout: false,
                expand: false,
                hero_spells: false,
            },
            Difficulty::Medium => Params {
                period: 20,
                jitter: 10,
                apm: 60,
                focus_fire: true,
                kite: false,
                pull_back_hurt: 0,
                hero_retreat: 25,
                retreat_ratio: 0.4,
                attack_margin: 1.1,
                first_raid_wait: 12_000,
                home_crew: 5,
                first_attack: (6, 9),
                army_share: 0.7,
                workers: 20,
                inattention: 100,
                save_for_plans: true,
                tech: 3,
                regroup: true,
                flank: false,
                defence: Defence::Choke,
                raid: FreeGameRaid::default(),
                scout: true,
                expand: false,
                hero_spells: true,
            },
            Difficulty::Hard => Params {
                period: 10,
                jitter: 5,
                apm: 120,
                focus_fire: true,
                kite: true,
                pull_back_hurt: 30,
                hero_retreat: 35,
                retreat_ratio: 0.7,
                attack_margin: 1.3,
                first_raid_wait: 12_000,
                home_crew: 5,
                first_attack: (8, 10),
                army_share: 1.0,
                workers: 22,
                inattention: 30,
                save_for_plans: true,
                tech: 3,
                regroup: true,
                flank: true,
                defence: Defence::Choke,
                raid: FreeGameRaid::default(),
                scout: true,
                expand: true,
                hero_spells: true,
            },
            Difficulty::Extreme => Params {
                period: 5,
                jitter: 2,
                apm: 240,
                focus_fire: true,
                kite: true,
                pull_back_hurt: 40,
                hero_retreat: 40,
                retreat_ratio: 0.8,
                attack_margin: 1.25,
                first_raid_wait: 12_000,
                home_crew: 5,
                first_attack: (9, 10),
                army_share: 1.0,
                workers: 28,
                inattention: 0,
                save_for_plans: true,
                tech: 3,
                regroup: true,
                flank: true,
                defence: Defence::Fortified,
                raid: FreeGameRaid::default(),
                scout: true,
                expand: true,
                hero_spells: true,
            },
        }
    }
}

/// Which levels a screen offers for one computer seat (owner 2026-12-02, UI-01-R26-netui29): a
/// level is offered when it plays differently from every lower offered one. If no two differ,
/// only `built`, the level the player gets today, is offered.
pub fn offered(params: &[Params; 4], built: Difficulty) -> [bool; 4] {
    let mut out = [false; 4];
    let mut seen: Vec<&Params> = Vec::new();
    for (slot, level) in out.iter_mut().zip(params) {
        if !seen.contains(&level) {
            *slot = true;
            seen.push(level);
        }
    }
    if seen.len() <= 1 {
        out = [false; 4];
        if let Some(slot) = out.get_mut(usize::from(built.level())) {
            *slot = true;
        }
    }
    out
}

/// [`offered`] for the four difficulties as they are built.
pub fn offered_levels() -> [bool; 4] {
    offered(&Difficulty::ALL.map(Difficulty::params), Difficulty::Medium)
}

#[cfg(test)]
mod offered_tests {
    use super::*;

    #[test]
    fn every_built_level_differs_and_equal_ones_are_greyed() {
        assert_eq!(offered_levels(), [true; 4]);
        let medium = Difficulty::Medium.params();
        let same = [medium, medium, medium, medium];
        assert_eq!(
            offered(&same, Difficulty::Medium),
            [false, true, false, false]
        );
        let two = [medium, medium, Difficulty::Hard.params(), medium];
        assert_eq!(
            offered(&two, Difficulty::Medium),
            [true, false, true, false]
        );
    }
}

/// How a seat defends its base (ours, owner D8 of 2026-11-29; AI-02-37). The engine has no
/// defence arm at all - the free game's Agressive goal has a home crew and an alarm but no
/// "raiders near home" arm (AI-01-10, AI-02-29) - so the three presets are ours. Each moves the
/// army's rally (the home point or a pass on the seat's own side, AI-02-27), the tower cap of its
/// build order (AI-02-15) and the home guard that answers a raid (AI-02-38).
///
/// The default is [`Defence::Light`], which is the seat's behaviour before the presets existed
/// ([`Defence::towers`] is the old cap, [`Defence::guard`] is none, no pass rally). A race's
/// profile may pick another preset (AI-02-41, AI-PLAN package 8); a seat without one plays the
/// difficulty's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Defence {
    /// Light: the army musters at the home point, the build order's towers go to the passes round
    /// home as they did before the presets, and no figure is held back for a raid.
    Light,
    /// Choke points: the army rallies at a pass on the seat's own side (AI-02-27) and a small
    /// home guard answers a raid on the base (AI-02-38).
    Choke,
    /// Fortified: Choke points, a larger home guard and a tower at every pass round home.
    Fortified,
}

impl Default for Defence {
    /// Light is the seat before the presets existed (AI-02-37).
    fn default() -> Defence {
        Defence::Light
    }
}

impl Defence {
    /// The most towers the build order asks for round home: the old cap for Light and Choke, one
    /// per pass of the seat's own side for Fortified (the gorges round a base are usually one or
    /// two, so the two higher presets differ visibly only on a map with three or more passes).
    pub fn towers(self) -> usize {
        match self {
            Defence::Light | Defence::Choke => 3,
            Defence::Fortified => 6,
        }
    }

    /// The soldiers of the army that answer a raid on the base (0: none).
    pub fn guard(self) -> usize {
        match self {
            Defence::Light => 0,
            Defence::Choke => 2,
            Defence::Fortified => 4,
        }
    }

    /// Whether the army's rally is a pass on the seat's own side (the `choke` rally, AI-02-27).
    pub fn pass_rally(self) -> bool {
        !matches!(self, Defence::Light)
    }

    pub fn name(self) -> &'static str {
        match self {
            Defence::Light => "light",
            Defence::Choke => "choke",
            Defence::Fortified => "fortified",
        }
    }

    pub fn parse(text: &str) -> Option<Defence> {
        [Defence::Light, Defence::Choke, Defence::Fortified]
            .into_iter()
            .find(|d| d.name().eq_ignore_ascii_case(text))
    }
}

/// What a difficulty sets (ticks are the sim's 10 Hz ticks).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Ticks between two decision steps: the reaction time.
    pub period: u64,
    /// Up to this many ticks more, drawn per step.
    pub jitter: u64,
    /// The most commands a minute (600 ticks).
    pub apm: u32,
    /// The army picks one target and fights it down together.
    pub focus_fire: bool,
    /// Ranged units step back from a melee attacker.
    pub kite: bool,
    /// A soldier below this life percent walks back to the rally point (0 never).
    pub pull_back_hurt: u32,
    /// The avatar below this life percent walks home.
    pub hero_retreat: u32,
    /// The army falls back when its strength is below this share of the enemy's in sight (0 never).
    pub retreat_ratio: f32,
    /// The army attacks when its strength is this many times the enemy's last known.
    pub attack_margin: f32,
    /// Ticks after the pool first holds a home crew and a scout group before the seat's first
    /// wave may leave: the script's `AttackWaitTime` (AI-02-26, AI-01-36), the same for every
    /// difficulty and shifted only by a race's profile within the bounds of
    /// [`crate::profile::FIRST_RAID_DELAY_MAX`] (AI-02-41).
    pub first_raid_wait: u32,
    /// The figures kept at the home point (`MinimalHomePointCrew`, AI-01-10): the wave is the
    /// pool above them. A race's profile may shift it by a bounded amount (AI-02-41).
    pub home_crew: u8,
    /// The pool the first wave needs (the seat's temperament; the raid's clock and the wave's
    /// size are the free-game script's, AI-02-26).
    pub first_attack: (u16, u16),
    /// The share of its army cap it fields (an easier seat keeps a smaller army).
    pub army_share: f32,
    /// The most workers it keeps.
    pub workers: u16,
    /// Per mille: a decision step in which one of its concerns is forgotten.
    pub inattention: u16,
    /// It holds its goods for the next plan instead of spending them on units at once.
    pub save_for_plans: bool,
    /// How far up the plan tiers it builds (1 the first tier, 3 everything).
    pub tech: u8,
    /// The army gathers before it moves on.
    pub regroup: bool,
    /// Part of the army comes from the side.
    pub flank: bool,
    /// How the seat defends its base (ours, owner D8; AI-02-37): the pass rally, the tower cap and
    /// the home guard are its three knobs. `Light` is the default and the seat's old behaviour.
    pub defence: Defence,
    /// The free game's raid constants (`script/AiFreeGame.lua`'s `Agressive` table as the
    /// multiplayer goal's `InitByScript` reads it, AI-04, 0x00775D70): the shipped file's crews
    /// and scout group with the goal's ctor times. A mod's file reaches the seat through this.
    pub raid: FreeGameRaid,
    /// It sends a scout.
    pub scout: bool,
    /// It claims more monuments than its first.
    pub expand: bool,
    /// The avatar casts its spells in a fight.
    pub hero_spells: bool,
}

impl Params {
    /// The pool at which the seat's raid arm can first act: the home crew plus one scout group
    /// (`MinimalHomePointCrew` + `ScoutGroupSize`, AI-02-26; the second term is the script's, so a
    /// mod's `ScoutGroupSize` moves when the clock starts). A wave is the pool above
    /// [`Params::home_crew`].
    pub fn first_pool(&self) -> usize {
        let scouts = usize::try_from(self.raid.scout_group_size).unwrap_or(0);
        usize::from(self.home_crew) + scouts
    }

    /// The figures a wave takes from a pool of `pool`: `AttackGroupSize` members when the script
    /// sets the key, else everything above the home crew (0x00775D70 / 0x00772AE0, AI-01-10:
    /// "the wave is `AttackGroupSize` members, or every member above `MinimalHomePointCrew` when
    /// it is 0"). The home crew holds the home point.
    pub fn wave_size(&self, pool: usize) -> usize {
        let spare = pool.saturating_sub(usize::from(self.home_crew));
        match usize::try_from(self.raid.attack_group_size) {
            Ok(n) if n > 0 => spare.min(n),
            _ => spare,
        }
    }
}
