// SPDX-License-Identifier: GPL-3.0-or-later
//! A race's AI profile: the sparse, typed overrides a mod may give one engine race on top of its
//! difficulty (AI-02-40, AI-PLAN package 8; the owner's decisions D1-D7 of 2026-11-29).
//!
//! **Ours.** The original has no per-race free-game policy: its Lua cannot express one (AI-01-25),
//! and the free-game seat is ours (AI-02-01). The profile therefore never states a rule of the
//! game; it shifts the choices the seat already makes, and only inside the difficulty's bounds
//! (D5): an attack margin within [`ATTACK_MARGIN_SHIFT_MAX`] of the difficulty's, a first-raid
//! delay within [`FIRST_RAID_DELAY_MAX`] ticks, a home crew within [`HOME_CREW_SHIFT_MAX`], and the
//! defence preset among the three AI-02-37 presets. Reaction time, APM, micro and decision quality
//! stay the difficulty's alone (AI-02-05): no profile field can reach them.
//!
//! **Sparse (D2).** Every field is an `Option`; `None` (or an absent key) derives today's value
//! from the difficulty and the race's data, so the empty profile resolves to exactly
//! `Difficulty::params()` and a copied faction keeps deriving its own kit. `Default` is the
//! Automatic profile.
//!
//! **Keyed by race (D1).** The seat plays one engine race ([`crate::SeatSetup::race`]), so a
//! section maps race id to profile; a 2023 diplomacy faction that holds several creature races
//! never lends one kit another race's policy.
//!
//! **Storage (D3).** The section ([`AiProfileSet`]) is a versioned JSON document that a mod
//! carries as `ai/profiles.json` (`sf_mod::aiprofiles`). `sf-ai` is layer 4 and knows nothing of
//! mods; the loader hands it the parsed section as this type.
//!
//! **Save (D4).** A running seat writes this profile, its resolved parameters and
//! [`AiProfile::fingerprint`] into the save's seat record (`crate::brain::save`, section version
//! 3), so a reload plays the match the player saved whatever the mod says now.
//!
//! **No wave-size knob (D7).** The engine's non-zero `AttackGroupSize` fires only on an exact
//! `pool - MinCrew` match (AI-01-34), which this seat does not implement; a profile key that
//! looked like a wave size would author a new rule, so there is none and the JSON reader refuses
//! one ([`AiProfileSet::from_json`] has `deny_unknown_fields`, and a `wave_size` or
//! `attack_group_size` key is reported as unknown). The wave stays the whole pool above the home
//! crew (AI-02-26).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::difficulty::{Defence, Difficulty, Params};
use sf_game::ai::FreeGameRaid;

/// The section's version (the `version` key of `ai/profiles.json`). A section of another version
/// is refused, not guessed at, exactly as a save's seat record is.
pub const VERSION: u32 = 1;

/// The most an attack margin shift may move the difficulty's margin (D5: a bounded shift).
pub const ATTACK_MARGIN_SHIFT_MAX: f32 = 0.2;
/// The most a first-raid delay may move the script's `AttackWaitTime` clock, in ticks (ten a
/// second): six game minutes either way.
pub const FIRST_RAID_DELAY_MAX: i32 = 6_000;
/// The most a home-crew shift may move the crew kept at the home point, in figures.
pub const HOME_CREW_SHIFT_MAX: i8 = 3;
/// The home crew a profile may resolve to (the engine's `MinimalHomePointCrew` is 5).
pub const HOME_CREW_MIN: i8 = 2;
pub const HOME_CREW_MAX: i8 = 8;
/// The attack margin a profile may resolve to whichever difficulty it starts from.
pub const ATTACK_MARGIN_MIN: f32 = 0.5;
pub const ATTACK_MARGIN_MAX: f32 = 2.0;
/// The first raid's clock a profile may resolve to: the script's `AttackWaitTime` (12000 ticks)
/// less or plus the largest delay, so the resolved wait stays inside the schema's two bounds.
pub const FIRST_RAID_WAIT_MIN: u32 = 6_000;
pub const FIRST_RAID_WAIT_MAX: u32 = 18_000;
/// Bounds on the two lists: a kit has a few dozen buildings and units at most.
pub const MAX_BUILD_ORDER: usize = 32;
pub const MAX_ARMY: usize = 32;
/// An army weight's range: 1 is "listed, no strong pull", 5 the strongest the seat has.
pub const WEIGHT_MIN: u8 = 1;
pub const WEIGHT_MAX: u8 = 5;

/// One unit a profile prefers, with its weight (D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmyWeight {
    /// The 2024 unit row (the ids the seat's own `unit_menu` names).
    pub unit: u16,
    /// [`WEIGHT_MIN`] ..= [`WEIGHT_MAX`]; higher ranks the unit earlier among its supply and tier.
    pub weight: u8,
}

/// One race's sparse AI profile (D2). `None` everywhere is Automatic: the difficulty and the
/// race's data alone decide, exactly as before this type existed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AiProfile {
    /// Added to the difficulty's attack margin, within [`ATTACK_MARGIN_SHIFT_MAX`] either way.
    /// The resolved margin is clamped to [`ATTACK_MARGIN_MIN`] ..= [`ATTACK_MARGIN_MAX`].
    pub attack_margin_shift: Option<f32>,
    /// Ticks added to the script's `AttackWaitTime` before the seat's first wave, within
    /// [`FIRST_RAID_DELAY_MAX`] either way (negative is an earlier first raid).
    pub first_raid_delay: Option<i32>,
    /// Added to the figures kept at the home point, within [`HOME_CREW_SHIFT_MAX`] either way.
    pub home_crew_shift: Option<i8>,
    /// The defence preset (AI-02-37); `None` keeps the difficulty's (D8).
    pub defence: Option<Defence>,
    /// The buildings the seat puts first, in the order given (the plan kinds of its own board).
    /// A listed building only moves forward inside the stage it already belongs to: it never
    /// skips a tier or a building it requires ([`crate::brain::economy::build_order`]).
    pub build_order: Option<Vec<u16>>,
    /// The units the seat prefers, by weight (D6). `None` is Automatic.
    pub army: Option<Vec<ArmyWeight>>,
}

impl AiProfile {
    /// Whether the profile overrides nothing (the Automatic profile).
    pub fn is_automatic(&self) -> bool {
        *self == AiProfile::default()
    }

    /// The weight the profile gives `unit` (0 when it is not listed).
    pub fn weight_of(&self, unit: u16) -> u8 {
        self.army
            .as_ref()
            .and_then(|army| army.iter().find(|w| w.unit == unit))
            .map_or(0, |w| w.weight)
    }

    /// The profile's build order, when it has one and the seat's board carries every kind named:
    /// a kind the race has not got is not an error (the mod's GameData may be read by a build
    /// without that race), the seat just builds what it has.
    pub fn build_order(&self) -> &[u16] {
        self.build_order.as_deref().unwrap_or(&[])
    }

    /// Check the profile's numbers against the bounds of this schema. The JSON loader refuses a
    /// profile that fails (a mod error is said, never clamped silently); [`AiProfile::resolve`]
    /// clamps as well, so a hand-built value cannot leave the bounds either.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(shift) = self.attack_margin_shift {
            if !shift.is_finite() || shift.abs() > ATTACK_MARGIN_SHIFT_MAX {
                return Err(format!(
                    "attack_margin_shift {shift} is outside -{ATTACK_MARGIN_SHIFT_MAX}..={ATTACK_MARGIN_SHIFT_MAX}"
                ));
            }
        }
        if let Some(delay) = self.first_raid_delay {
            if delay.abs() > FIRST_RAID_DELAY_MAX {
                return Err(format!(
                    "first_raid_delay {delay} is outside -{FIRST_RAID_DELAY_MAX}..={FIRST_RAID_DELAY_MAX} ticks"
                ));
            }
        }
        if let Some(shift) = self.home_crew_shift {
            if shift.abs() > HOME_CREW_SHIFT_MAX {
                return Err(format!(
                    "home_crew_shift {shift} is outside -{HOME_CREW_SHIFT_MAX}..={HOME_CREW_SHIFT_MAX}"
                ));
            }
        }
        if let Some(order) = &self.build_order {
            if order.len() > MAX_BUILD_ORDER {
                return Err(format!(
                    "build_order has {} entries (at most {MAX_BUILD_ORDER})",
                    order.len()
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for kind in order {
                if *kind == 0 {
                    return Err("build_order names building 0".to_string());
                }
                if !seen.insert(*kind) {
                    return Err(format!("build_order names building {kind} twice"));
                }
            }
        }
        if let Some(army) = &self.army {
            if army.len() > MAX_ARMY {
                return Err(format!(
                    "army has {} entries (at most {MAX_ARMY})",
                    army.len()
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for weight in army {
                if weight.unit == 0 {
                    return Err("army names unit 0".to_string());
                }
                if !(WEIGHT_MIN..=WEIGHT_MAX).contains(&weight.weight) {
                    return Err(format!(
                        "army unit {} has weight {} (weight {WEIGHT_MIN}..={WEIGHT_MAX})",
                        weight.unit, weight.weight
                    ));
                }
                if !seen.insert(weight.unit) {
                    return Err(format!("army names unit {} twice", weight.unit));
                }
            }
        }
        Ok(())
    }

    /// The difficulty's parameters with this profile's bounded shifts (D5, AI-02-41). A shift
    /// that would leave the bounds is clamped to them; nothing here names `period`, `jitter`,
    /// `apm`, `inattention`, the style or the micro knobs, so a profile can never replace the
    /// difficulty's reaction time or quality.
    pub fn resolve(&self, difficulty: Difficulty) -> Params {
        self.resolve_with_raid(difficulty, FreeGameRaid::default())
    }

    /// [`AiProfile::resolve`] with the free game's raid constants as the base of the first raid's
    /// clock and of the home crew (AI-04): `script/AiFreeGame.lua`'s `AttackWaitTime` and
    /// `MinimalHomePointCrew` when the file (a mod's copy, when one is mounted) sets them, the
    /// goal's ctor values and the difficulty's crew otherwise. The profile's bounded shifts apply
    /// on top, as they do to the shipped numbers.
    pub fn resolve_with_raid(&self, difficulty: Difficulty, raid: FreeGameRaid) -> Params {
        let mut params = difficulty.params();
        params.raid = raid;
        let shift = self
            .attack_margin_shift
            .filter(|s| s.is_finite())
            .unwrap_or(0.0)
            .clamp(-ATTACK_MARGIN_SHIFT_MAX, ATTACK_MARGIN_SHIFT_MAX);
        params.attack_margin =
            (params.attack_margin + shift).clamp(ATTACK_MARGIN_MIN, ATTACK_MARGIN_MAX);
        let delay = self
            .first_raid_delay
            .unwrap_or(0)
            .clamp(-FIRST_RAID_DELAY_MAX, FIRST_RAID_DELAY_MAX);
        // The script's `AttackWaitTime` is the base (a mod may move the engine's 12000); the
        // profile's shift stays within its own bound either way, so with the ctor's base the
        // result is still inside [`FIRST_RAID_WAIT_MIN`]..=[`FIRST_RAID_WAIT_MAX`].
        let wait = i64::from(raid.attack_wait) + i64::from(delay);
        params.first_raid_wait =
            u32::try_from(wait.clamp(0, i64::from(u32::MAX))).unwrap_or(raid.attack_wait);
        let scripted = u8::try_from(raid.min_home_crew).unwrap_or(0);
        let base = if scripted == 0 {
            params.home_crew
        } else {
            scripted
        };
        let crew = i8::try_from(base)
            .unwrap_or(HOME_CREW_MIN)
            .saturating_add(
                self.home_crew_shift
                    .unwrap_or(0)
                    .clamp(-HOME_CREW_SHIFT_MAX, HOME_CREW_SHIFT_MAX),
            )
            .clamp(HOME_CREW_MIN, HOME_CREW_MAX);
        params.home_crew = u8::try_from(crew).unwrap_or(u8::try_from(HOME_CREW_MIN).unwrap_or(2));
        if let Some(defence) = self.defence {
            params.defence = defence;
        }
        params
    }

    /// A stable 64-bit fingerprint of the profile's overrides (FNV-1a over a canonical encoding):
    /// what the save writes beside the resolved parameters, so a load can tell whether the live
    /// mod's section still says what the save froze (D4).
    pub fn fingerprint(&self) -> u64 {
        let mut bytes = Vec::with_capacity(64);
        bytes.push(1); // the fingerprint's own version
        let f32_field = |bytes: &mut Vec<u8>, tag: u8, value: Option<f32>| {
            bytes.push(tag);
            match value {
                Some(v) => {
                    bytes.push(1);
                    bytes.extend_from_slice(&v.to_bits().to_le_bytes());
                }
                None => bytes.push(0),
            }
        };
        f32_field(&mut bytes, 1, self.attack_margin_shift);
        zero_one(&mut bytes, 2, self.first_raid_delay.is_some());
        if let Some(delay) = self.first_raid_delay {
            bytes.extend_from_slice(&delay.to_le_bytes());
        }
        zero_one(&mut bytes, 3, self.home_crew_shift.is_some());
        if let Some(shift) = self.home_crew_shift {
            bytes.push(shift as u8);
        }
        zero_one(&mut bytes, 4, self.defence.is_some());
        if let Some(defence) = self.defence {
            bytes.push(match defence {
                Defence::Light => 0,
                Defence::Choke => 1,
                Defence::Fortified => 2,
            });
        }
        zero_one(&mut bytes, 5, self.build_order.is_some());
        if let Some(order) = &self.build_order {
            bytes.extend_from_slice(&(order.len() as u32).to_le_bytes());
            for kind in order {
                bytes.extend_from_slice(&kind.to_le_bytes());
            }
        }
        zero_one(&mut bytes, 6, self.army.is_some());
        if let Some(army) = &self.army {
            bytes.extend_from_slice(&(army.len() as u32).to_le_bytes());
            for weight in army {
                bytes.extend_from_slice(&weight.unit.to_le_bytes());
                bytes.push(weight.weight);
            }
        }
        fnv1a64(&bytes)
    }
}

fn zero_one(bytes: &mut Vec<u8>, tag: u8, present: bool) {
    bytes.push(tag);
    bytes.push(u8::from(present));
}

/// FNV-1a 64 (the hash the mod set and the saves already use; a local copy keeps this crate on
/// its one dependency, `sf-game`).
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The versioned per-race section a mod carries (`ai/profiles.json`, D3).
///
/// ```json
/// {
///   "version": 1,
///   "races": {
///     "3": {
///       "attack_margin_shift": 0.1,
///       "first_raid_delay": -3000,
///       "home_crew_shift": 1,
///       "defence": "fortified",
///       "build_order": [17, 18],
///       "army": [{ "unit": 40, "weight": 5 }]
///     }
///   }
/// }
/// ```
///
/// An absent race (or an empty `races`) is Automatic for every seat of it. The JSON reader
/// refuses a key it does not know, which is what keeps D7's wave-size knob out: a
/// `wave_size`/`attack_group_size` key fails the load with the unknown field's name instead of
/// authoring a rule the engine has not got.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiProfileSet {
    /// [`VERSION`].
    pub version: u32,
    #[serde(default)]
    pub races: BTreeMap<u8, AiProfile>,
}

impl AiProfileSet {
    /// The empty section: every race Automatic.
    pub fn automatic() -> AiProfileSet {
        AiProfileSet {
            version: VERSION,
            races: BTreeMap::new(),
        }
    }

    /// The profile of one race (`Automatic` when the section has none).
    pub fn for_race(&self, race: u8) -> AiProfile {
        self.races.get(&race).cloned().unwrap_or_default()
    }

    /// Whether the section overrides nothing at all.
    pub fn is_automatic(&self) -> bool {
        self.races.values().all(AiProfile::is_automatic)
    }

    /// Read a mod's section: the version must be this build's, every profile must be within the
    /// schema's bounds. The message names the race, so a mod author can find the row.
    pub fn from_json(text: &str) -> Result<AiProfileSet, String> {
        let set: AiProfileSet =
            serde_json::from_str(text).map_err(|e| format!("ai/profiles.json: {e}"))?;
        set.validate()?;
        Ok(set)
    }

    /// Check the version and every profile.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!(
                "ai/profiles.json: version {}, this build reads {VERSION}",
                self.version
            ));
        }
        for (race, profile) in &self.races {
            profile
                .validate()
                .map_err(|e| format!("ai/profiles.json: race {race}: {e}"))?;
        }
        Ok(())
    }

    /// The section as the file is written (two-space JSON, its keys in a stable order).
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map(|mut text| {
                text.push('\n');
                text
            })
            .map_err(|e| format!("ai/profiles.json: {e}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn automatic_is_the_empty_profile() {
        let empty = AiProfile::default();
        assert!(empty.is_automatic());
        assert_eq!(empty.build_order(), &[] as &[u16]);
        assert_eq!(empty.weight_of(40), 0);
        // Resolving Automatic is the difficulty to the bit, field by field.
        for difficulty in Difficulty::ALL {
            assert_eq!(
                empty.resolve(difficulty),
                difficulty.params(),
                "{difficulty:?}"
            );
        }
        assert!(AiProfileSet::automatic().is_automatic());
        assert_eq!(AiProfileSet::automatic().for_race(3), AiProfile::default());
    }

    #[test]
    fn the_shifts_are_bounded_and_clamped() {
        let hard = Difficulty::Hard;
        let base = hard.params();
        let profile = AiProfile {
            attack_margin_shift: Some(0.1),
            first_raid_delay: Some(-3_000),
            home_crew_shift: Some(1),
            defence: Some(Defence::Fortified),
            ..AiProfile::default()
        };
        let resolved = profile.resolve(hard);
        assert!((resolved.attack_margin - (base.attack_margin + 0.1)).abs() < 1e-6);
        assert_eq!(resolved.first_raid_wait, base.first_raid_wait - 3_000);
        assert_eq!(resolved.home_crew, base.home_crew + 1);
        assert_eq!(resolved.defence, Defence::Fortified);
        // Everything the profile must not touch is the difficulty's still.
        assert_eq!(resolved.period, base.period);
        assert_eq!(resolved.jitter, base.jitter);
        assert_eq!(resolved.apm, base.apm);
        assert_eq!(resolved.inattention, base.inattention);
        assert_eq!(resolved.focus_fire, base.focus_fire);
        // A hand-built value beyond the bounds resolves inside them, never beyond: the shift is
        // clamped first (0.2 either way), so the resolved margin is the difficulty's plus that.
        let over = AiProfile {
            attack_margin_shift: Some(99.0),
            first_raid_delay: Some(-999_999),
            home_crew_shift: Some(-99),
            ..AiProfile::default()
        };
        let wild = over.resolve(Difficulty::Extreme);
        assert!(
            (wild.attack_margin - (Difficulty::Extreme.params().attack_margin + 0.2)).abs() < 1e-6
        );
        assert_eq!(wild.first_raid_wait, FIRST_RAID_WAIT_MIN);
        assert_eq!(wild.home_crew, u8::try_from(HOME_CREW_MIN).unwrap());
        let under = AiProfile {
            attack_margin_shift: Some(-99.0),
            first_raid_delay: Some(999_999),
            home_crew_shift: Some(99),
            ..AiProfile::default()
        };
        let other = under.resolve(Difficulty::Easy);
        assert!(
            (other.attack_margin - (Difficulty::Easy.params().attack_margin - 0.2)).abs() < 1e-6
        );
        assert_eq!(other.first_raid_wait, FIRST_RAID_WAIT_MAX);
        assert_eq!(other.home_crew, u8::try_from(HOME_CREW_MAX).unwrap());
        assert!(over.validate().is_err());
        assert!(profile.validate().is_ok());
    }

    #[test]
    fn the_json_round_trips_and_refuses_what_it_does_not_know() {
        let set = AiProfileSet {
            version: VERSION,
            races: BTreeMap::from([(
                3u8,
                AiProfile {
                    attack_margin_shift: Some(0.15),
                    defence: Some(Defence::Choke),
                    build_order: Some(vec![17, 18]),
                    army: Some(vec![
                        ArmyWeight {
                            unit: 40,
                            weight: 5,
                        },
                        ArmyWeight {
                            unit: 41,
                            weight: 2,
                        },
                    ]),
                    ..AiProfile::default()
                },
            )]),
        };
        let text = set.to_json().unwrap();
        assert_eq!(AiProfileSet::from_json(&text).unwrap(), set);
        // Every absent key is None: a sparse section names only what it overrides.
        let sparse = AiProfile::from_json_for_test("{ \"defence\": \"light\" }");
        assert_eq!(sparse.defence, Some(Defence::Light));
        assert!(!sparse.is_automatic());
        assert_eq!(sparse.build_order, None);
        assert_eq!(sparse.army, None);
        // D7: no wave size, and no unknown key at all.
        for key in ["wave_size", "attack_group_size", "wave"] {
            let bad = format!("{{ \"version\": 1, \"races\": {{ \"3\": {{ \"{key}\": 5 }} }} }}");
            let error = AiProfileSet::from_json(&bad).unwrap_err();
            assert!(error.contains(key), "{error}");
        }
        // A version this build does not read is refused, not guessed at.
        let error = AiProfileSet::from_json("{ \"version\": 2, \"races\": {} }").unwrap_err();
        assert!(error.contains("version 2"), "{error}");
        // Out-of-range numbers are a mod error (the loader refuses them).
        let bad = "{ \"version\": 1, \"races\": { \"3\": { \"attack_margin_shift\": 0.9 } } }";
        let error = AiProfileSet::from_json(bad).unwrap_err();
        assert!(error.contains("race 3"), "{error}");
        let bad = "{ \"version\": 1, \"races\": { \"3\": { \"army\": \
                   [{ \"unit\": 40, \"weight\": 9 }] } } }";
        assert!(AiProfileSet::from_json(bad).is_err());
        // A duplicated unit or building is refused.
        let bad = "{ \"version\": 1, \"races\": { \"3\": { \"build_order\": [7, 7] } } }";
        assert!(AiProfileSet::from_json(bad).is_err());
    }

    #[test]
    fn the_fingerprint_names_the_overrides() {
        let base = AiProfile::default();
        let shifted = AiProfile {
            attack_margin_shift: Some(0.05),
            ..AiProfile::default()
        };
        assert_eq!(base.fingerprint(), AiProfile::default().fingerprint());
        assert_ne!(base.fingerprint(), shifted.fingerprint());
        // Order matters for the lists, and a list's presence matters on its own.
        let a = AiProfile {
            build_order: Some(vec![1, 2]),
            ..AiProfile::default()
        };
        let b = AiProfile {
            build_order: Some(vec![2, 1]),
            ..AiProfile::default()
        };
        let empty = AiProfile {
            build_order: Some(Vec::new()),
            ..AiProfile::default()
        };
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_ne!(a.fingerprint(), empty.fingerprint());
        assert_eq!(a.fingerprint(), a.clone().fingerprint());
    }

    impl AiProfile {
        /// Parse one profile object on its own (only the tests need it).
        fn from_json_for_test(text: &str) -> AiProfile {
            serde_json::from_str(text).unwrap()
        }
    }
}
