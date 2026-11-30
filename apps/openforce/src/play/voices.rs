// SPDX-License-Identifier: GPL-3.0-or-later
//! The two unit-voice features of round 70 (SOUND-01-MODS, `docs/PARITY.md` "Mod voices"): a
//! unit's "spotted" line when an enemy scout reports it (the idea of the ScoutVoices mod), and a
//! fighter's answer to an attack order (the idea of the AttackVoices mod). Both play the
//! engine's own speech messages from `sound/speech/messages/` and both are switched off by
//! default.
//!
//! The lines are recorded, not played: the shell owns the mixer (`shell::audio`) and plays them
//! on the speech bank at the speech volume. This module only reads the sim (the AI's scout
//! reports, the player's selection) and records what should be said.
//!
//! Original facts (SOUND-01-MODS): the voice file is named by the engine's message constructor
//! `0x005C07C0` -> `0x005C10D0` as `a_<message>_<race>_<variant>_<category>_<take>`; message 105
//! is the spotted line, 106 the attack answer of the avatar. The mods are third-party data
//! (`mods\ScoutVoices`, `mods\AttackVoices`, author Somka per the AttackVoices mod info), read
//! for behaviour only; the naming rule here is the engine's, not copied code.

use super::*;

/// The spotted line (ScoutVoices' message 105).
pub const MESSAGE_SPOTTED: u16 = 105;
/// A combat unit's attack answer (AttackVoices plays 103 where the engine plays 106).
pub const MESSAGE_ATTACK_UNIT: u16 = 103;
/// The avatar's own attack answer (the engine's message 106; the mod leaves it alone).
pub const MESSAGE_ATTACK_AVATAR: u16 = 106;

/// The engine's own voice messages of the UI main (0x009E3B20, RTS-01-69), by the message id its
/// speech constructor takes. Each plays in the voice of a reference: a figure (kind 1), a
/// building (kind 2) or a special object (kind 3).
pub mod message {
    /// A selection was made; its representative figure answers (0x65: the select tool
    /// 0x00A3D1A0 and the group buttons 0x009EB530). Figure reference.
    pub const FIGURE_SELECTED: u16 = 101;
    /// A move order was accepted (0x66: the move tool 0x00A3F780). Figure reference.
    pub const FIGURE_MOVE: u16 = 102;
    /// A work order was accepted: gather, work at a building, build (0x67: 0x00A39600 and its
    /// two siblings, 0x00A39E10, 0x00A367D0). Figure reference.
    pub const FIGURE_WORK: u16 = 103;
    /// A figure is under attack (events 5, 0x19, 0x1F; 0x68). Figure reference.
    pub const FIGURE_UNDER_ATTACK: u16 = 104;
    /// An attack order was accepted (0x6A: 0x00A39AF0 and its five siblings). Figure reference.
    pub const FIGURE_ATTACK: u16 = 106;
    /// A building of the player stands finished (event 3; 0xC9). Building reference.
    pub const BUILDING_DONE: u16 = 201;
    /// A building's tool-box notice (event 0x2F; 0xCA). Building reference.
    pub const BUILDING_NOTICE: u16 = 202;
    /// A blow on the player's monument (event 0x31; 0xCC). Stone reference.
    pub const STONE_HIT: u16 = 204;
    /// The player's monument is lost or freed (events 0x27, 0x30; 0xCE). Stone reference.
    pub const STONE_LOST: u16 = 206;
    /// A blow on the player's building (event 0x20; 0xD0). Building reference.
    pub const BUILDING_HIT: u16 = 208;
}

/// What a voice message is spoken for: the engine's three reference kinds (0x005C09C0 set,
/// 0x005C0B70 variant, 0x005C0C70 category).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceSource {
    /// A special object (kind 3): the player's own bank (set 0), the avatar's sex as the
    /// variant, category 1.
    Stone { female: bool },
    /// A building (kind 2): the building's race as the set, variant 0, category 5.
    Building { race: u8 },
    /// A figure (kind 1): the figure's own voice set.
    Figure(VoiceSet),
}

impl VoiceSource {
    /// The voice set the speech gate keys on (the name's second number, `+0x14` of the message).
    pub fn set(self) -> u16 {
        match self {
            VoiceSource::Stone { .. } => 0,
            VoiceSource::Building { race } => u16::from(race),
            VoiceSource::Figure(set) => set.race,
        }
    }

    fn voice_set(self) -> VoiceSet {
        match self {
            VoiceSource::Stone { female } => VoiceSet {
                race: 0,
                variant: if female { 2 } else { 1 },
                category: 1,
            },
            VoiceSource::Building { race } => VoiceSet {
                race: u16::from(race),
                variant: 0,
                category: 5,
            },
            VoiceSource::Figure(set) => set,
        }
    }
}

/// The file stem the engine's message `message` has for `source` (`take` is 1..=3; the engine's
/// pick of the take is unread, ours is a roll).
pub fn alert_cue(message: u16, source: VoiceSource, take: u8) -> String {
    message_cue(message, source.voice_set(), take)
}

/// The quiet time, in sim ticks, the speech gate (0x005C1540) holds before `message` may play
/// after the last line of the same voice set: 5 + r * 5 seconds for 0x68, 3 s for 0x6A,
/// 7 + r * 15 seconds for 0xCC, 0xCD and 0xD0, else 1.5 s; `roll` is the 15-bit random number
/// (clamped to `0..=32767`).
pub fn quiet_ticks(message: u16, roll: u32) -> u64 {
    let roll = u64::from(roll.min(0x7FFF));
    match message {
        104 => 50 + roll * 50 / 32767,
        106 => 30,
        204 | 205 | 208 => 70 + roll * 150 / 32767,
        _ => 15,
    }
}

/// The ScoutVoices mod's `MaxDistance`: only one of the player's units this close to the alert
/// (map tiles) speaks.
pub const SPOT_REACH: f32 = 28.0;
/// The ScoutVoices mod's `QuietSeconds`: a figure speaks once per detection, again only this long
/// after it last spoke (the mod's default 15 s; ten ticks a second).
pub const SPOT_QUIET_TICKS: u64 = 150;
/// Our own quiet time for an attack answer: hammering the order must not stack lines (the mod
/// has none, its lines are one per order).
pub const ATTACK_QUIET_TICKS: u64 = 20;

/// The voice a figure speaks with: the three numbers of the message file's name beside the
/// message itself. `variant` 1/2 is the male/female bank the engine picks from the figure's
/// female bit (`0x005C0B70`), `race` 0 is the player's own ("Race Player", RACE-01-16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceSet {
    /// The set (the name's second number, 0x005C09C0): 0 the player's bank, 1..=6 a race or a
    /// hero place, or a unique figure's creature id (1709, 1710, 1727..=1731, 2319..=2322).
    pub race: u16,
    pub variant: u8,
    pub category: u8,
}

/// The file stem of a message (`a_0105_01_0_4_01`), the name `CueKind::SpeechMessage` resolves in
/// `sound/speech/messages/`.
pub fn message_cue(message: u16, set: VoiceSet, take: u8) -> String {
    format!(
        "a_{message:04}_{:02}_{}_{}_{:02}",
        set.race, set.variant, set.category, take
    )
}

/// What the engine's three lookups read of a figure (SOUND-01-MSG): the set 0x005C09C0, the
/// variant 0x005C0B70 and the category 0x005C0C70.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceFigure {
    /// The figure record's kind byte (`job.task`: 2 worker, 9 rune hero, 10 avatar, 11 unit...).
    pub kind: u8,
    /// The figure record's race byte.
    pub race: u8,
    /// The creature's female bit (flag word bit 0x800).
    pub female: bool,
    /// The creature id (the unit row), 0 for none.
    pub unit_id: u16,
    /// The listener's avatar (the engine's kind 10; ours also marks it by the slot).
    pub avatar: bool,
    /// The hero place (0-based) the figure was summoned from.
    pub hero_place: Option<u8>,
}

/// The unique heroes' creature ids the engine gives a set of their own (0x005C09C0/0x005C0C70:
/// 0x6AD..=0x6AE, 0x6BF..=0x6C3, 0x90F..=0x912).
fn unique_hero(unit: u16) -> bool {
    matches!(unit, 1709 | 1710 | 1727..=1731 | 2319..=2322)
}

/// The titan creature ids of the category lookup (0x417, 0x437, 0x44A..=0x44D, 0x8E9..=0x8EE).
pub fn titan_unit(unit: u16) -> bool {
    matches!(unit, 0x417 | 0x437 | 0x44A..=0x44D | 0x8E9..=0x8EE)
}

/// The voice set of a figure, the engine's three lookups (SOUND-01-MSG, 0x005C09C0 / 0x005C0B70 /
/// 0x005C0C70). Set: a rune hero (kind 9) takes its unique creature id, else its hero place + 1,
/// else the race byte; every other figure the race byte (1..=6, anything else 0). The avatar is
/// set 0 (the player's bank: its race byte is "Race Player"). Variant: the sex (1 male, 2 female)
/// of the avatar and of a rune hero, 0 for every other figure. Category: the avatar 1 (the
/// engine reads the player's class word for 9 and 10, which ours does not carry), a hero 8
/// (unique) or 2, a worker or a kind outside 9..=12 category 3, a titan 7, the 0x8AC..=0x8B1
/// creatures 11 (no clip), any other unit 4.
pub fn voice_set(f: &VoiceFigure) -> VoiceSet {
    let avatar = f.avatar || f.kind == sf_game::figure::KIND_AVATAR;
    let hero = !avatar && f.kind == sf_game::figure::KIND_HERO;
    let race_set = match f.race {
        1..=6 => u16::from(f.race),
        _ => 0,
    };
    let sex = if f.female { 2 } else { 1 };
    if avatar {
        return VoiceSet {
            race: 0,
            variant: sex,
            category: 1,
        };
    }
    if hero {
        let unique = unique_hero(f.unit_id);
        let set = if unique {
            f.unit_id
        } else if let Some(place) = f.hero_place {
            u16::from(place) + 1
        } else {
            race_set
        };
        return VoiceSet {
            race: set,
            variant: sex,
            category: if unique { 8 } else { 2 },
        };
    }
    let category = if f.kind == 2 || !(9..=12).contains(&f.kind) {
        3
    } else if titan_unit(f.unit_id) {
        7
    } else if (0x8AC..=0x8B1).contains(&f.unit_id) {
        11
    } else {
        4
    };
    VoiceSet {
        race: race_set,
        variant: 0,
        category,
    }
}

/// The voice facts of figure `slot` of `world`, `hero` being the listener's avatar slot.
pub fn voice_figure(world: &sf_game::World, slot: u16, hero: u16) -> Option<VoiceFigure> {
    let figure = world.figure(slot)?;
    Some(VoiceFigure {
        kind: figure.job.task,
        race: figure.race,
        female: figure.has_flag(sf_game::figure::figure_flags::FEMALE),
        unit_id: figure.unit_id,
        avatar: slot == hero,
        hero_place: world.hero_slot_of(slot).map(|(_, place)| place),
    })
}

/// The figure of `group` that speaks for it (the selection's representative, 0x00A29DD0): the
/// avatar when it is in the group, else the first of the player's five hero places that is, else
/// a titan, else the figure whose creature id's running count first reaches the largest count
/// (ties keep the earlier), else the first. `None` for an empty group.
pub fn representative(world: &sf_game::World, group: &[u16], hero: u16) -> Option<u16> {
    if group.contains(&hero) {
        return Some(hero);
    }
    let player = world.figure(hero)?.owner;
    for place in 0..sf_game::heroes::HERO_SLOTS as u8 {
        if let Some(figure) = world.heroes.summoned.get(&(player, place)) {
            if group.contains(figure) {
                return Some(*figure);
            }
        }
    }
    let mut counts: BTreeMap<u16, u16> = BTreeMap::new();
    let (mut best, mut at) = (0u16, 0usize);
    for (i, slot) in group.iter().enumerate() {
        let Some(unit) = world.figure(*slot).map(|f| f.unit_id).filter(|u| *u != 0) else {
            continue;
        };
        if titan_unit(unit) {
            return Some(*slot);
        }
        let count = counts.entry(unit).or_insert(0);
        *count += 1;
        if *count > best {
            best = *count;
            at = i;
        }
    }
    group.get(at).copied()
}

/// Whether the install carries the message clip `cue`: with no bank known (no sound system read
/// the mount yet) the cue is taken as it stands.
pub fn clip_present(bank: Option<&BTreeSet<String>>, cue: &str) -> bool {
    bank.is_none_or(|bank| bank.contains(cue))
}

impl Game {
    /// Whether the ScoutVoices switch is on (`Game.ScoutVoices`, off by default).
    pub(super) fn scout_voices_on(&self) -> bool {
        self.settings.int("Game", "ScoutVoices", 0) != 0
    }

    /// Whether the AttackVoices switch is on (`Game.AttackVoices`, off by default).
    pub(super) fn attack_voices_on(&self) -> bool {
        self.settings.int("Game", "AttackVoices", 0) != 0
    }

    /// The message stem a figure says `message` with, or `None` when the figure cannot speak
    /// (`None` also for a clip the install does not carry, when the speech bank is known).
    fn voice_cue_of(&self, slot: u16, message: u16) -> Option<(String, u16)> {
        let set = self.voice_set_of(slot)?;
        // The shipped sets carry takes 1..3 for every set of 103/105/106; a figure always says
        // the same take, so a selection does not turn into a chorus of one voice.
        let take = 1 + u8::try_from(slot % 3).unwrap_or(0);
        let cue = message_cue(message, set, take);
        // A clip the install does not carry is not a line the figure says (the shell's mount
        // lists the message bank once; without a sound system the cue is taken as it stands).
        clip_present(self.sound_fx.voice_bank.as_ref(), &cue).then_some((cue, set.race))
    }

    /// The voice set of a figure, or `None` for a dead, unused or foreign-race figure.
    fn voice_set_of(&self, slot: u16) -> Option<VoiceSet> {
        let figure = self.figure(slot)?;
        if figure.has_flag(sf_game::figure::figure_flags::DEAD) || figure.owner == 0xFFFF {
            return None;
        }
        Some(voice_set(&voice_figure(&self.world, slot, self.hero)?))
    }

    /// The listener's figure `message` is spoken for on an accepted order or a new selection
    /// (SOUND-01-MSG): `group`'s representative, when it is the player's own. The engine's three
    /// order tools and the select tool stay silent when the representative is the avatar alone
    /// (101, 102 and 106; 103's callers do not test it).
    fn voice_ack(&mut self, message: u16, group: &[u16]) {
        let Some(speaker) = representative(&self.world, group, self.hero) else {
            return;
        };
        if matches!(
            message,
            message::FIGURE_SELECTED | message::FIGURE_MOVE | message::FIGURE_ATTACK
        ) && speaker == self.hero
            && group.len() == 1
        {
            return;
        }
        let Some(figure) = self.figure(speaker) else {
            return;
        };
        if figure.owner != self.player() || figure.owner == 0 {
            return;
        }
        let Some(set) = self.voice_set_of(speaker) else {
            return;
        };
        let tick = self.sim_tick();
        self.sound_fx
            .say_alert(self.hero, message, VoiceSource::Figure(set), tick);
    }

    /// The player's selection changed by a click, a box or a group button: its representative
    /// answers (message 101).
    pub(super) fn voice_selected(&mut self) {
        let group = self.selection.clone();
        self.voice_ack(message::FIGURE_SELECTED, &group);
    }

    /// A move order went to `group` (message 102).
    pub(super) fn voice_move_order(&mut self, group: &[u16]) {
        self.voice_ack(message::FIGURE_MOVE, group);
    }

    /// A gather, work or build order went to `group` (message 103).
    pub(super) fn voice_work_order(&mut self, group: &[u16]) {
        self.voice_ack(message::FIGURE_WORK, group);
    }

    /// Say `cue` for `slot` now if the figure's quiet time allows it. The quiet time is only
    /// consumed by a line that really goes out (a full queue leaves the figure free to speak).
    fn say_voice(&mut self, slot: u16, cue: (String, u16), message: u16, quiet: u64, tick: u64) {
        let (cue, set) = cue;
        if !self.sound_fx.may_speak(slot, tick, quiet) {
            return;
        }
        // The engine's gate is one last-spoken time per voice set (0x005C1540, RTS-01-70).
        let roll = self.sound_fx.next_roll(tick);
        if !self.sound_fx.gate(set, tick, quiet_ticks(message, roll)) {
            return;
        }
        if self
            .sound_fx
            .push_voice(sound::VoiceCue { cue, slot }, tick)
        {
            self.sound_fx.spoke(slot, tick);
        }
    }

    /// An enemy scout has newly reported the player's figures at `cells`: the player's unit
    /// nearest each alert says its spotted line (message 105), once per its quiet time
    /// (SOUND-01-MODS: the ScoutVoices mod's `MaxDistance` 28 tiles, `QuietSeconds` 15). The
    /// alert is the scout's own cell, as the mod hooks the minimap alert the engine creates there.
    /// A unit whose set has no clip is passed over for the next nearest one.
    pub(super) fn voice_spotted(&mut self, cells: &[Cell]) {
        if !self.scout_voices_on() || cells.is_empty() {
            return;
        }
        let player = self.player();
        let tick = self.sim_tick();
        for cell in cells {
            let mut near: Vec<(u32, u16)> = self
                .world
                .figures()
                .filter(|(_, f)| {
                    f.owner == player
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                        && cell_distance(*cell, f.cell) <= SPOT_REACH
                })
                .map(|(slot, f)| (cell_distance(*cell, f.cell) as u32, slot))
                .collect();
            near.sort_unstable();
            for (_, slot) in near {
                if !self.sound_fx.may_speak(slot, tick, SPOT_QUIET_TICKS) {
                    continue;
                }
                let Some(cue) = self.voice_cue_of(slot, MESSAGE_SPOTTED) else {
                    continue;
                };
                self.say_voice(slot, cue, MESSAGE_SPOTTED, SPOT_QUIET_TICKS, tick);
                // One line per alert: the mod's "the nearest one" speaks.
                break;
            }
        }
    }

    /// The player ordered `group` to attack a figure: one of the ordered figures answers the
    /// order. A non-humanoid voice (variant 0: an ordinary unit or worker) plays the mod's
    /// message 103 where the switch is on - the AttackVoices mod's swap, since the engine's own
    /// answer (106) has no clip for those sets. Everything else (the avatar, a rune hero: variant
    /// 1/2) keeps the engine's own message 106, which is the original's behaviour and plays
    /// whether or not the switch is on. Which figure of a mixed selection answers is ours: the
    /// first combat unit, else the first worker, else the avatar.
    pub(super) fn voice_attack_order(&mut self, group: &[u16]) {
        // The attack clicks (0x00A39AF0 and siblings) are silent when the representative is the
        // avatar alone (SOUND-01-MSG): a lone avatar says nothing.
        if group == [self.hero] {
            return;
        }
        let tick = self.sim_tick();
        let prefs: Vec<u16> = group
            .iter()
            .copied()
            .filter(|s| *s != self.hero && !self.world.is_worker(*s))
            .chain(group.iter().copied().filter(|s| *s != self.hero))
            .chain(group.iter().copied().filter(|s| *s == self.hero))
            .collect();
        for slot in prefs {
            let Some(set) = self.voice_set_of(slot) else {
                continue;
            };
            let message = if set.variant == 0 {
                if !self.attack_voices_on() {
                    // The engine plays 106 here, and no variant-0 set has a 106 clip: silence.
                    continue;
                }
                MESSAGE_ATTACK_UNIT
            } else {
                MESSAGE_ATTACK_AVATAR
            };
            if !self.sound_fx.may_speak(slot, tick, ATTACK_QUIET_TICKS) {
                continue;
            }
            let Some(cue) = self.voice_cue_of(slot, message) else {
                continue;
            };
            self.say_voice(slot, cue, message, ATTACK_QUIET_TICKS, tick);
            break;
        }
    }
}

/// The distance between two cells in map tiles.
fn cell_distance(a: Cell, b: Cell) -> f32 {
    let dx = f32::from(a.x.abs_diff(b.x));
    let dy = f32::from(a.y.abs_diff(b.y));
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_name_follows_the_engine_format() {
        // 0x005C10D0: `%04d_%02d_%01d_%01d` -> message, race, variant, category, then the take.
        assert_eq!(
            message_cue(
                MESSAGE_SPOTTED,
                VoiceSet {
                    race: 1,
                    variant: 0,
                    category: 4
                },
                1
            ),
            "a_0105_01_0_4_01"
        );
        assert_eq!(
            message_cue(
                MESSAGE_ATTACK_AVATAR,
                VoiceSet {
                    race: 0,
                    variant: 2,
                    category: 1
                },
                3
            ),
            "a_0106_00_2_1_03"
        );
    }

    #[test]
    fn the_voice_set_follows_the_kind_race_and_sex() {
        let fig = |kind: u8, race: u8, female: bool, unit_id: u16| VoiceFigure {
            kind,
            race,
            female,
            unit_id,
            avatar: false,
            hero_place: None,
        };
        let set = |race: u16, variant: u8, category: u8| VoiceSet {
            race,
            variant,
            category,
        };
        // A human combat unit: variant 0 (the creature bank), category 4.
        assert_eq!(voice_set(&fig(11, 1, false, 30)), set(1, 0, 4));
        // A dwarf worker (the engine's worker test reads the kind byte 2).
        assert_eq!(voice_set(&fig(2, 2, false, 5)), set(2, 0, 3));
        // The player's avatar: the player's own bank, its sex's variant.
        assert_eq!(voice_set(&fig(10, 0, true, 0)), set(0, 2, 1));
        // A titan (0x417): category 7; the 0x8AC.. creatures have category 11 (no clip).
        assert_eq!(voice_set(&fig(11, 4, false, 0x417)), set(4, 0, 7));
        assert_eq!(voice_set(&fig(11, 4, false, 0x8AC)), set(4, 0, 11));
        // A rune hero: its hero place + 1, its sex, category 2; a unique hero its creature id
        // and category 8; a hero with no place falls to the race byte.
        let mut hero = fig(9, 3, true, 0);
        hero.hero_place = Some(2);
        assert_eq!(voice_set(&hero), set(3, 2, 2));
        hero.hero_place = Some(4);
        assert_eq!(voice_set(&hero), set(5, 2, 2));
        hero.hero_place = None;
        assert_eq!(voice_set(&hero), set(3, 2, 2));
        assert_eq!(voice_set(&fig(9, 0, false, 1727)), set(1727, 1, 8));
        // A race-0 rune hero with no place has no bank in the data (set 0, variant 1, category
        // 2): the engine says nothing for it, ours neither (the old "speaks the player's bank"
        // rule did not come from the original and is retired).
        assert_eq!(voice_set(&fig(9, 0, false, 0)), set(0, 1, 2));
    }

    #[test]
    fn the_selection_speaks_through_its_representative() {
        use sf_game::{Figure, JobTable, MapGrid, World};
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let mut put = |slot: u16, unit: u16| {
            w.insert(
                slot,
                Figure {
                    owner: 1,
                    unit_id: unit,
                    ..Figure::default()
                },
            );
        };
        put(1, 0); // the avatar
        put(2, 10);
        put(3, 20);
        put(4, 20);
        put(5, 10);
        put(6, 0x417); // a titan
        assert_eq!(representative(&w, &[], 1), None);
        // The avatar leads whenever it is in the group.
        assert_eq!(representative(&w, &[2, 3, 1], 1), Some(1));
        // A titan breaks the count at once.
        assert_eq!(representative(&w, &[2, 3, 4, 6], 1), Some(6));
        // Otherwise the figure at which the largest count is first reached: unit 20 twice.
        assert_eq!(representative(&w, &[2, 3, 4, 5], 1), Some(4));
        // Ties keep the earlier type; a single figure speaks for itself.
        assert_eq!(representative(&w, &[2, 3], 1), Some(2));
        assert_eq!(representative(&w, &[5], 1), Some(5));
        // A summoned hero beats the count (place 0 first).
        w.heroes.summoned.insert((1, 3), 3);
        w.heroes.summoned.insert((1, 1), 4);
        assert_eq!(representative(&w, &[2, 3, 4], 1), Some(4));
    }

    /// The 15 message ids of the shipped bank (SOUND-01-MSG): who builds each, and whether the
    /// original ever does. Ids 100, 105, 203, 205 and 207 have no caller in the v1.66 binary.
    const MESSAGE_TABLE: [(u16, bool); 15] = [
        (100, false),
        (101, true),
        (102, true),
        (103, true),
        (104, true),
        (105, false),
        (106, true),
        (201, true),
        (202, true),
        (203, false),
        (204, true),
        (205, false),
        (206, true),
        (207, false),
        (208, true),
    ];

    /// The shipped message stems (`sound/speech/messages/*.mp3`), or `None` without the corpus.
    fn shipped_messages() -> Option<BTreeSet<String>> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let dir = std::path::Path::new(&root).join("sound/speech/messages");
        let stems: BTreeSet<String> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                e.path()
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
            })
            .collect();
        (!stems.is_empty()).then_some(stems)
    }

    #[test]
    fn every_message_the_engine_builds_has_its_clips_for_every_voice_ours_can_make() {
        let Some(bank) = shipped_messages() else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        // The bank holds exactly the 15 ids of the table, and nothing else.
        let ids: BTreeSet<u16> = bank
            .iter()
            .filter_map(|s| s.split('_').nth(1)?.parse().ok())
            .collect();
        let table: BTreeSet<u16> = MESSAGE_TABLE.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, table, "the bank's message ids");
        assert_eq!(bank.len(), 1230, "the bank's files");
        // Every shipped set has at least its first take (201..=203 carry only that one).
        let has = |message: u16, set: VoiceSet| bank.contains(&message_cue(message, set, 1));
        let set = |race: u16, variant: u8, category: u8| VoiceSet {
            race,
            variant,
            category,
        };
        for (message, built) in MESSAGE_TABLE {
            if !built {
                continue;
            }
            match message {
                // The figure voices (101..=104, 106): the avatar, each hero place both sexes,
                // and (101..=104) each race's worker and unit.
                101..=104 | 106 => {
                    // 103 is the workers' and units' line alone: no avatar, no hero bank.
                    for variant in [1, 2].into_iter().filter(|_| message != 103) {
                        assert!(
                            has(message, set(0, variant, 1)),
                            "{message} avatar {variant}"
                        );
                        for place in 1..=5 {
                            assert!(
                                has(message, set(place, variant, 2)),
                                "{message} hero place {place} variant {variant}"
                            );
                        }
                    }
                    if message != 106 {
                        for race in 1..=6 {
                            for category in [3, 4] {
                                assert!(
                                    has(message, set(race, 0, category)),
                                    "{message} race {race} category {category}"
                                );
                            }
                        }
                    }
                }
                // The building voices.
                201 | 202 | 208 => {
                    for race in 1..=6 {
                        assert!(has(message, set(race, 0, 5)), "{message} race {race}");
                    }
                }
                // The stone voices.
                204 | 206 => {
                    for variant in [1, 2] {
                        assert!(
                            has(message, set(0, variant, 1)),
                            "{message} stone {variant}"
                        );
                    }
                }
                other => assert_eq!(other, 0, "message {other} is built but has no check"),
            }
        }
        // The five ids nothing builds still ship clips (the ScoutVoices mod plays 105).
        for (message, built) in MESSAGE_TABLE {
            if !built {
                assert!(
                    bank.iter()
                        .any(|s| s.starts_with(&format!("a_{message:04}_"))),
                    "{message} ships clips"
                );
            }
        }
    }

    #[test]
    fn the_quiet_time_holds_per_figure() {
        let mut fx = sound::SoundFx::default();
        assert!(fx.may_speak(7, 0, SPOT_QUIET_TICKS));
        fx.spoke(7, 100);
        assert!(!fx.may_speak(7, 249, SPOT_QUIET_TICKS));
        assert!(fx.may_speak(7, 250, SPOT_QUIET_TICKS));
        // Another figure is not held by figure 7's line.
        assert!(fx.may_speak(8, 100, SPOT_QUIET_TICKS));
    }

    #[test]
    fn the_queue_is_bounded() {
        let mut fx = sound::SoundFx::default();
        for slot in 0..8 {
            let queued = fx.push_voice(
                sound::VoiceCue {
                    cue: "a_0105_01_0_4_01".to_string(),
                    slot,
                },
                u64::from(slot),
            );
            // Only the three that went out count as spoken, so no quiet time is wasted.
            assert_eq!(queued, slot < 3);
        }
        assert_eq!(fx.voices.len(), 3);
        assert_eq!(fx.voice_log.len(), 3);
    }

    #[test]
    fn a_clip_the_install_lacks_is_not_a_line() {
        let bank: BTreeSet<String> = ["a_0105_00_1_1_01".to_string()].into_iter().collect();
        assert!(clip_present(Some(&bank), "a_0105_00_1_1_01"));
        assert!(!clip_present(Some(&bank), "a_0105_07_0_4_02"));
        // No bank read yet: the line is taken as it stands (a run without a sound system).
        assert!(clip_present(None, "a_0105_07_0_4_02"));
    }

    #[test]
    fn the_cell_distance_is_in_tiles() {
        assert_eq!(cell_distance(Cell::new(10, 10), Cell::new(10, 10)), 0.0);
        assert_eq!(cell_distance(Cell::new(10, 10), Cell::new(13, 14)), 5.0);
        assert!(cell_distance(Cell::new(0, 0), Cell::new(28, 0)) <= SPOT_REACH);
        assert!(cell_distance(Cell::new(0, 0), Cell::new(29, 0)) > SPOT_REACH);
    }
}
