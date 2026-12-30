// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's sounds besides the fight: a worker's stroke, a walker's step, a spell's cast or
//! impact, and the ambience loops of the map (`docs/spec/SOUND-01.md` SOUND-01-6..-9).
//!
//! Nothing here plays a sound: the game reads the world and the script cue tables and records
//! what should play; the shell owns the mixer (`shell::audio`) and the resolved files.

use super::voices::{alert_cue, clip_present, message, quiet_ticks, VoiceSource};
use super::*;
use sf_game::rts::workers;

/// One one-shot sound the world asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldSfx {
    /// A working stroke, at the worker.
    Work(sf_sound::WorkCue),
    /// A walking figure's footstep (the avatar's own steps use `walk`) and the ground it falls on,
    /// `None` in water or with the varied sounds off (SOUND-01-47).
    Step {
        avatar: bool,
        ground: Option<sf_sound::variety::Ground>,
    },
    /// A figure's special-idle voice, the cue its library attaches to the playing clip
    /// (`idle_npc_*`, SOUND-01-13).
    FigureIdle { cue: String },
    /// An environment-collection one-shot (`atmo_<category>_one_*`): 2-D, with its own gain and
    /// pan (`SOUND-01-9`).
    Ambience { cue: String, gain: f32, pan: f32 },
    /// A hunter's bow shot (`battle_fire_arrow`, job 128's animation sound; `SOUND-01-6`).
    Arrow,
    /// A one-shot cue an effect's `AddSound` names (a spell's cast or hit, `SOUND-01-16`), at
    /// the effect's place.
    Effect { cue: String },
}

/// How far from the hero (world units) an effect's looping cue is still started: 25 cells, the
/// `FallOffMax` of the long loops.
const EFFECT_LOOP_REACH: f32 = 25.0 * sf_render::std_camera::CELL_SIZE;
/// How near the camera (world units) a bird flock must be to be heard: inside the 10..70 fall-off
/// the standard camera gives every sound.
pub(crate) const FLOCK_REACH: f32 = 65.0;
/// The most effect loops sounding at once.
const EFFECT_LOOPS_MAX: usize = 6;

/// The day fraction the world is drawn and heard at: the hour pin a scenario's `hour` step or
/// a developer override sets (`sf_render::live_window::day_override`, which the lanterns read
/// too), else the game clock's day fraction at `tick` (SOUND-01-53: the engine's one day
/// fraction `0x006ACBD0` drives the light and the music's `MusicPlatformTime` alike).
pub(super) fn sound_day(tick: u64) -> f32 {
    sf_render::live_window::day_override()
        .unwrap_or_else(|| f32::from(crate::scenario::day_fraction(tick)) / 65_536.0)
}
/// The terrain detail reach around the focus, in world units: `(2*14 + 4) * 1.4` (`0x008A6C10`
/// of the detail radius, 14 cells, as `0x007AB350` uses it). The overlay draws its 2x2 blocks
/// only inside it (`0x007AC1C0`).
pub(super) const AMBIENCE_REACH: f32 = 44.8;
/// How far ahead of the ground point under the screen's bottom edge the focus lies (`0x007AB350`:
/// the reach over 1.4, 32 world units, along the horizontal view direction).
const AMBIENCE_AHEAD: f32 = 32.0;
/// The radius of one 2x2 overlay block, in world units (`0x008A6490`'s leaf test passes
/// `(2/2) * 1.4`).
const AMBIENCE_BLOCK_RADIUS: f32 = 1.4;
/// The triangles a 2x2 overlay block draws into every one of its texture slots (`0x007ABBC0`
/// adds `part[0xBC] / 3`).
const AMBIENCE_BLOCK_TRIANGLES: u32 = 8;
// The body divides the reach by the cell size and adds that number of world units: 44.8 / 1.4 = 32.
const _: () =
    assert!((AMBIENCE_REACH / sf_render::std_camera::CELL_SIZE - AMBIENCE_AHEAD).abs() < 1e-4);

/// A one-shot sound with its place and the figure it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldCue {
    pub sfx: WorldSfx,
    pub at: [f32; 3],
    pub slot: u16,
    /// The model name of the figure whose footstep it is (empty for spells and work).
    pub model: String,
}

/// A unit's spoken line the world asks for (the r70 mod voices, SOUND-01-MODS): the message
/// file's stem (`a_0105_01_0_4_01`) and the figure that says it, for the shell's speech bank.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceCue {
    pub cue: String,
    pub slot: u16,
}

/// A looping ambience the map asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct AmbientLoop {
    /// The cue: a `DrwSound.lua` name (`water`, `lava`).
    pub cue: String,
    /// The place of the loop; `None` for a 2-D one.
    pub at: Option<[f32; 3]>,
}

/// What the music hears about the game (SOUND-01-53): the moments the original's sound
/// application is told of (`0x005BE770`) and what its trigger notices itself (`0x005BF530`).
#[derive(Clone, Debug, Default)]
pub struct MusicFacts {
    /// The moments since the shell last took them, in order.
    pub events: Vec<sf_audio::MusicEvent>,
    /// Whether the avatar was seen alive; a game loaded with a dead avatar raises no death.
    seen_alive: bool,
    /// The avatar died and has not been put back yet.
    pub dead: bool,
    /// A cutscene ran at the last look.
    cutscene: bool,
}

impl MusicFacts {
    /// One tick's look: `alive` is `None` while the avatar has no figure.
    pub fn look(&mut self, alive: Option<bool>, cutscene: bool) {
        match alive {
            Some(true) => {
                self.seen_alive = true;
                self.dead = false;
            }
            Some(false) if self.seen_alive && !self.dead => {
                self.dead = true;
                self.events.push(sf_audio::MusicEvent::AvatarDied);
            }
            _ => {}
        }
        if self.cutscene && !cutscene {
            self.events.push(sf_audio::MusicEvent::CutsceneEnded);
        }
        self.cutscene = cutscene;
    }

    /// The avatar was moved inside its map by a bind point (event 0x33). Its return to life is
    /// no such move: event 2 clears the dead flag and nothing more ([`MusicFacts::look`]).
    pub fn moved(&mut self) {
        self.events.push(sf_audio::MusicEvent::Portal);
    }
}

/// The drawing side's view of the figures, as the sound pass reads it.
pub struct SoundView<'a> {
    pub motions: &'a BTreeMap<u16, FigureMotion>,
    pub places: &'a BTreeMap<u16, [f32; 3]>,
    pub models: &'a BTreeMap<u16, String>,
    /// The drawn clip of each model figure (the pose state's last), for the special idles'
    /// attached voices (SOUND-01-13).
    pub clips: &'a BTreeMap<u16, (sf_render::ClipKind, f32)>,
}

/// The events drained from the world this tick.
pub struct SoundEvents<'a> {
    pub rts: &'a [sf_game::rts::RtsEvent],
    pub xp: &'a [sf_game::experience::XpEvent],
}

/// The world-sound state of a game: what to play next and the counters that keep a stroke or a
/// step from repeating every tick.
#[derive(Clone, Debug, Default)]
pub struct SoundFx {
    /// Every UI sample the window's own code asked for ([`Game::ui_sound`]); a test's game has no
    /// UI to hold them.
    #[cfg(test)]
    pub(super) asked: Vec<sf_sound::UiCue>,
    /// One-shots recorded since the shell last took them.
    pub cues: Vec<WorldCue>,
    /// The UI samples the world's notices ask for (deliveries, level-ups).
    pub ui: Vec<sf_sound::UiCue>,
    /// The unit voice lines recorded since the shell last took them (the r70 mod voices,
    /// SOUND-01-MODS).
    pub voices: Vec<VoiceCue>,
    /// The world tick each figure last spoke a mod voice line: the figure's quiet time
    /// (`crate::play::voices`).
    pub voice_quiet: BTreeMap<u16, u64>,
    /// The voice lines spoken so far, `(world tick, figure, cue)`: the log the scenario reads.
    pub voice_log: Vec<(u64, u16, String)>,
    /// The world tick each voice set last passed the speech gate: the engine keeps ONE last-spoken
    /// time per voice set (0x005C1540, RTS-01-70), shared by every alert and every answer.
    pub set_spoke: BTreeMap<u16, u64>,
    /// Presentation-only random state for the alert's quiet time and take (never the sim's RNG).
    alert_rng: u32,
    /// The message clips the install carries (file stems, `a_0105_00_1_1_01`), read once by the
    /// shell from the sound system's mount. `None` until then (or without a sound system): a cue
    /// is then taken as it stands.
    pub voice_bank: Option<BTreeSet<String>>,
    /// The `SndEnvSounds.lua` category the map's terrain carries most (the world-ambience
    /// one-shots' placement, `SOUND-01-9`). OURS: the engine's zones are per region.
    pub map_category: Option<String>,
    /// The number of `AttachSound` rows that category has ready (0 without a category).
    pub map_rows: u32,
    /// The heaviest categories by ground weight, `(category, weight)`, for the probe.
    pub map_weights: Vec<(String, u32)>,
    /// The engine's one-shot nodes: one per landscape sound block, each over its category's
    /// `AttachSound` rows (SOUND-01-26, SOUND-01-42).
    one_shots: Option<sf_sound::ambience::AmbienceNodes>,
    /// The terrain table of the visible frame's sound counts (SOUND-01-59).
    terrain_slots: sf_sound::ambience::TerrainSlots,
    /// The one-shots fired so far, `(world tick, cue)`: the onset log the scenario reads.
    ambience_onsets: Vec<(u64, String)>,
    /// The gather phase last seen per worker (a stroke is phase 0 -> 1).
    last_phase: BTreeMap<u16, u8>,
    /// The job last seen per figure (a work job's entry is a stroke).
    last_job: BTreeMap<u16, sf_game::JobId>,
    /// The tick of the last entry-driven stroke per figure.
    last_work_tick: BTreeMap<u16, u64>,
    /// The work cues whose clip starts its sound range later than the stroke: the row's
    /// `offset` (`AddSound`'s delay, `object_figure_init.lua`'s `pMovie:AddSound(id, delay)`),
    /// `(due tick, cue)` (SOUND-01-25).
    pending: Vec<(u64, WorldCue)>,
    /// The next cue of each work clip that loops (`kDrwPlayLooped`) and whether the smith's
    /// hammer is next: the figure library's sound-range offsets and lengths (SOUND-01-25,
    /// SOUND-01-40).
    work_loop: BTreeMap<u16, (u64, bool)>,
    /// The distance a figure had walked when its last footstep played.
    last_travel: BTreeMap<u16, f32>,
    /// The special-idle clip a figure last fired its voice for: the special and the clip's
    /// playhead (bit pattern), so the cue fires when the clip is applied and on every wrap of
    /// its loop (SOUND-01-13).
    last_idle_clip: BTreeMap<u16, (u8, u32)>,
    /// The tick each figure in job 81 (MeleeAbility) next restarts its looped cue
    /// (`sf_render::job_loop_sound`: the orc drummer and hornblower).
    ability_cue: BTreeMap<u16, u64>,
    /// The effect instances whose one-shot cues already played (`SOUND-01-16`).
    fx_seen: std::collections::BTreeSet<u32>,
    /// The looping cues of the effects alive now, nearest the hero first, one per cue.
    fx_loops: Vec<AmbientLoop>,
    /// The effect cues started so far, `(world tick, cue)`: the log the scenario reads.
    fx_onsets: Vec<(u64, String)>,
    /// What the music is told of (SOUND-01-53).
    pub music: MusicFacts,
    /// Varied sounds (ours, SOUND-01-47..-52), the player's switch.
    pub varied: bool,
    /// The ground under each tile type, set when the map loads (SOUND-01-47).
    pub tile_grounds: Vec<Option<sf_sound::variety::Ground>>,
    /// The generator of the varied sounds' choices (never the sim's).
    vary: u64,
    /// The falling houses whose layers are queued, by effect key (SOUND-01-49).
    collapsing: std::collections::BTreeSet<u32>,
    /// Real seconds the game ran, a pause left out: what crackles and flock calls are timed by, so
    /// that a faster game does not crowd them.
    running: f64,
    /// When the next crackle over a burning house is due, on `running` (SOUND-01-49).
    next_crackle: f64,
    /// When the next flock call is due, on `running` (SOUND-01-51).
    next_flock_call: f64,
}

impl SoundFx {
    /// The sizes of the sound state's collections, for the long-run probe (`OPENFORCE_PROFILE`).
    pub fn probe_sizes(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("snd.cues", self.cues.len()),
            ("snd.ui", self.ui.len()),
            ("snd.voices", self.voices.len()),
            ("snd.ambience_onsets", self.ambience_onsets.len()),
            ("snd.last_phase", self.last_phase.len()),
            ("snd.last_job", self.last_job.len()),
            ("snd.last_travel", self.last_travel.len()),
            ("snd.last_idle_clip", self.last_idle_clip.len()),
        ]
    }

    /// Read one frame's effect sounds (`SOUND-01-16`): an effect's one-shot cues play once, when
    /// its instance first shows; its looping cues sound while it lives, the nearest few to the
    /// hero (`hero_at`, game space), one voice per cue name.
    pub fn effect_sounds(
        &mut self,
        sounds: &[crate::effects_view::FrameSound],
        tick: u64,
        hero_at: Option<[f32; 3]>,
    ) {
        let live: std::collections::BTreeSet<u32> = sounds.iter().map(|s| s.key).collect();
        self.fx_seen.retain(|k| live.contains(k));
        if self.varied {
            self.house_layers(sounds, tick, hero_at);
        }
        self.collapsing.retain(|k| live.contains(k));
        let dist = |at: &[f32; 3]| {
            hero_at.map_or(0.0, |h| {
                let (dx, dy) = (at[0] - h[0], at[1] - h[1]);
                dx * dx + dy * dy
            })
        };
        let mut loops: Vec<(f32, AmbientLoop)> = Vec::new();
        let mut fresh: Vec<u32> = Vec::new();
        for s in sounds {
            if s.looped {
                let d = dist(&s.at);
                if hero_at.is_none() || d <= EFFECT_LOOP_REACH * EFFECT_LOOP_REACH {
                    loops.push((
                        d,
                        AmbientLoop {
                            cue: s.cue.clone(),
                            at: Some(s.at),
                        },
                    ));
                }
            } else if !self.fx_seen.contains(&s.key) {
                fresh.push(s.key);
                if self.fx_onsets.len() < 512 {
                    self.fx_onsets.push((tick, s.cue.clone()));
                }
                self.push(WorldCue {
                    sfx: WorldSfx::Effect { cue: s.cue.clone() },
                    at: s.at,
                    slot: 0,
                    model: String::new(),
                });
            }
        }
        self.fx_seen.extend(fresh);
        loops.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<AmbientLoop> = Vec::new();
        for (_, l) in loops {
            if out.len() >= EFFECT_LOOPS_MAX {
                break;
            }
            if !out.iter().any(|o| o.cue == l.cue) {
                if self.fx_onsets.len() < 512 && !self.fx_loops.iter().any(|o| o.cue == l.cue) {
                    self.fx_onsets.push((tick, l.cue.clone()));
                }
                out.push(l);
            }
        }
        self.fx_loops = out;
    }

    /// The game ran for `seconds` of real time.
    pub fn ran(&mut self, seconds: f32) {
        self.running += f64::from(seconds);
    }

    /// The moment `least` to `most` real seconds from now, on `running`.
    fn some_time_from_now(&mut self, least: u32, most: u32) -> f64 {
        let tenths = self.vary((most.saturating_sub(least) * 10 + 1) as usize);
        self.running + f64::from(least) + tenths as f64 / 10.0
    }

    /// One of `len` choices of the varied sounds, from their own generator.
    fn vary(&mut self, len: usize) -> usize {
        use sf_audio::stream::Pick;
        let mut stream = sf_sound::SplitMix(self.vary);
        let picked = stream.pick(len);
        self.vary = stream.0;
        picked
    }

    /// Queue a cue of ours at `at`, `offset` seconds from `tick`, and log it with the effects'.
    fn push_layer(&mut self, tick: u64, offset: f32, cue: &str, at: [f32; 3]) {
        if self.fx_onsets.len() < 512 {
            self.fx_onsets.push((tick, cue.to_string()));
        }
        self.push_after(
            tick,
            offset,
            WorldCue {
                sfx: WorldSfx::Effect {
                    cue: cue.to_string(),
                },
                at,
                slot: 0,
                model: String::new(),
            },
        );
    }

    /// The layers over the script's house sounds (ours, SOUND-01-49): a crush, timber and rubble
    /// once per falling house, and a crackle now and then at one of the two nearest fires.
    fn house_layers(
        &mut self,
        sounds: &[crate::effects_view::FrameSound],
        tick: u64,
        hero_at: Option<[f32; 3]>,
    ) {
        for s in sounds
            .iter()
            .filter(|s| s.cue == sf_sound::variety::HOUSE_FALLS)
        {
            if self.collapsing.insert(s.key) {
                for (offset, cue) in sf_sound::variety::COLLAPSE_LAYERS {
                    self.push_layer(tick, offset, cue, s.at);
                }
            }
        }
        if self.running < self.next_crackle {
            return;
        }
        let far = |at: &[f32; 3]| hero_at.map_or(0.0, |h| (at[0] - h[0]).hypot(at[1] - h[1]));
        let mut fires: Vec<(f32, [f32; 3])> = sounds
            .iter()
            .filter(|s| s.cue == sf_sound::variety::HOUSE_BURNS)
            .map(|s| (far(&s.at), s.at))
            .filter(|(d, _)| *d <= EFFECT_LOOP_REACH)
            .collect();
        fires.sort_by(|a, b| a.0.total_cmp(&b.0));
        fires.truncate(2);
        if fires.is_empty() {
            return;
        }
        self.next_crackle = self.some_time_from_now(3, 7);
        let at = self.vary(fires.len());
        if let Some((_, at)) = fires.get(at).copied() {
            self.push_layer(tick, 0.0, sf_sound::variety::FIRE_LAYER, at);
        }
    }

    /// Whether a bird flock may call now (ours, SOUND-01-51): by day, over a landscape the data
    /// has birds for, 9 to 20 real seconds after the last call.
    pub fn flock_call_due(&self, tick: u64) -> bool {
        self.varied
            && self.running >= self.next_flock_call
            && self.flock_cue().is_some()
            && !sf_render::lighting::is_night(sound_day(tick))
    }

    fn flock_cue(&self) -> Option<&'static str> {
        sf_sound::variety::bird_call_cue(self.map_category.as_deref()?)
    }

    /// The due call, at the flock near the camera; without one the next look is a second later.
    pub fn flock_call(&mut self, tick: u64, at: Option<[f32; 3]>) {
        let (Some(at), Some(cue)) = (at, self.flock_cue()) else {
            self.next_flock_call = self.running + 1.0;
            return;
        };
        self.next_flock_call = self.some_time_from_now(9, 20);
        self.push_layer(tick, 0.0, cue, at);
    }

    /// The ground a figure on `cell` treads on, for the varied steps.
    fn ground_at(&self, world: &World, cell: Cell) -> Option<sf_sound::variety::Ground> {
        if !self.varied || world.grid.flags(cell) & sf_game::map::cell_flags::WATER != 0 {
            return None;
        }
        let tile = world.grid.cell(cell)?.tile;
        self.tile_grounds.get(usize::from(tile)).copied().flatten()
    }

    /// The effect cues started so far, `(world tick, cue)`.
    pub fn effect_onsets(&self) -> &[(u64, String)] {
        &self.fx_onsets
    }

    /// Put a cue, bounded: a crowd cannot fill the queue without bound.
    fn push(&mut self, cue: WorldCue) {
        if self.cues.len() < 96 {
            self.cues.push(cue);
        }
    }

    /// Queue a cue `offset` seconds after `tick` (a work row's `AddSound` delay, SOUND-01-25): a
    /// row without an offset is played at once, as the engine's track is.
    fn push_after(&mut self, tick: u64, offset: f32, cue: WorldCue) {
        let delay = delay_ticks(offset);
        if delay == 0 {
            self.push(cue);
        } else if self.pending.len() < 96 {
            self.pending.push((tick.saturating_add(delay), cue));
        }
    }

    /// Move the work cues whose `offset` has passed by `tick` into the queue.
    fn flush_pending(&mut self, tick: u64) {
        if self.pending.is_empty() {
            return;
        }
        let (due, later): (Vec<_>, Vec<_>) =
            self.pending.drain(..).partition(|(at, _)| *at <= tick);
        self.pending = later;
        for (_, cue) in due {
            self.push(cue);
        }
    }

    /// Queue a UI sample the world's notices ask for (a script's `CGdsUISoundEvent`, a level-up),
    /// bounded.
    pub fn push_ui(&mut self, cue: sf_sound::UiCue) {
        if self.ui.len() < 32 {
            self.ui.push(cue);
        }
    }

    /// Queue a unit's spoken line (the r70 mod voices), bounded: three lines can never stack into
    /// a wall of speech, and the figure's own quiet time is kept by the caller. False when the
    /// queue is full: the caller must not count the line as spoken then.
    pub fn push_voice(&mut self, cue: VoiceCue, tick: u64) -> bool {
        if self.voices.len() >= 3 {
            return false;
        }
        if self.voice_log.len() < 256 {
            self.voice_log.push((tick, cue.slot, cue.cue.clone()));
        }
        self.voices.push(cue);
        true
    }

    /// The next presentation-only random number (15 bits; ours, never the sim's RNG): the quiet
    /// time's fraction and the take.
    pub fn next_roll(&mut self, tick: u64) -> u32 {
        if self.alert_rng == 0 {
            self.alert_rng = 0x9E37_79B9 ^ (tick as u32);
        }
        self.alert_rng = self
            .alert_rng
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.alert_rng >> 16) & 0x7FFF
    }

    /// The speech gate (0x005C1540): a line of voice set `set` may pass when the set's last
    /// line lies at least `quiet` ticks back. The time is recorded as the line passes, before
    /// the later guards (the engine writes it first).
    pub fn gate(&mut self, set: u16, tick: u64, quiet: u64) -> bool {
        if self
            .set_spoke
            .get(&set)
            .is_some_and(|last| tick.saturating_sub(*last) < quiet)
        {
            return false;
        }
        self.set_spoke.insert(set, tick);
        true
    }

    /// One of the UI main's voice messages (RTS-01-69) for the hero's player: the quiet time of
    /// the message through the set's gate, then the engine's first guard (0x00784380: nothing
    /// is speaking - ours: no line waits in the queue), then the clip.
    pub fn say_alert(&mut self, hero: u16, message: u16, source: VoiceSource, tick: u64) {
        let roll = self.next_roll(tick);
        if !self.gate(source.set(), tick, quiet_ticks(message, roll)) {
            return;
        }
        if !self.voices.is_empty() {
            return;
        }
        let take = 1 + u8::try_from(roll % 3).unwrap_or(0);
        let cue = alert_cue(message, source, take);
        if !clip_present(self.voice_bank.as_ref(), &cue) {
            return;
        }
        self.push_voice(VoiceCue { cue, slot: hero }, tick);
    }

    /// The RTS events the UI main speaks (RTS-01-69): a finished building (event 3, 0xC9), a
    /// blow on the player's stone (0x31, 0xCC) and its loss (0x27/0x30, 0xCE); only for the
    /// hero's own player. Nothing goes to the notice line and no minimap ring is raised here.
    fn rts_voice(&mut self, world: &World, hero: u16, event: &sf_game::rts::RtsEvent, tick: u64) {
        use sf_game::rts::RtsEvent;
        let Some(avatar) = world.figure(hero) else {
            return;
        };
        let female = avatar.has_flag(sf_game::figure::figure_flags::FEMALE);
        let (player, message, source) = match event {
            RtsEvent::MonumentHit { player, .. } => {
                (*player, message::STONE_HIT, VoiceSource::Stone { female })
            }
            RtsEvent::MonumentLost { player, .. } => {
                (*player, message::STONE_LOST, VoiceSource::Stone { female })
            }
            RtsEvent::UpgradeDone {
                player, building, ..
            } => {
                let Some(record) = world.rts.records.get(building) else {
                    return;
                };
                (
                    *player,
                    message::BUILDING_NOTICE,
                    VoiceSource::Building { race: record.race },
                )
            }
            RtsEvent::Completed { player, building } => {
                let Some(record) = world.rts.records.get(building) else {
                    return;
                };
                (
                    *player,
                    message::BUILDING_DONE,
                    VoiceSource::Building { race: record.race },
                )
            }
            _ => return,
        };
        if player != 0 && avatar.owner == player {
            self.say_alert(hero, message, source, tick);
        }
    }

    /// The game events the UI main speaks (RTS-01-69): a blow on the player's building (event
    /// 0x20, 0xD0) and a swing at one of the player's own figures (events 5/0x19/0x1F, message
    /// 0x68 = 104): the event record names the **target** of the swing (both posters, deal_damage$nl    /// 0x006F4A57 and the miss in the swing function 0x006E0B00, hand the victim to the post as the
    /// record's figure, RTS-01-69 round 4), so the figure that cries out is the one being hit.
    pub fn game_voices(
        &mut self,
        world: &World,
        hero: u16,
        events: &[sf_game::handlers::GameEvent],
        tick: u64,
    ) {
        use sf_game::handlers::GameEvent;
        let Some(player) = world.figure(hero).map(|f| f.owner) else {
            return;
        };
        for event in events {
            match event {
                GameEvent::BuildingHit { building, .. } => {
                    let Some(record) = world.rts.records.get(building) else {
                        continue;
                    };
                    if record.owner == player {
                        let source = VoiceSource::Building { race: record.race };
                        self.say_alert(hero, message::BUILDING_HIT, source, tick);
                    }
                }
                // A miss (0x19) and every damage the engine's deal_damage posts (5 / 0x1F): a
                // blade, a shot or a spell. A hit the armour took whole posts nothing. A tick of a
                // lasting spell speaks no line (the record's word `+0x13`, RTS-01-73).
                GameEvent::FigureHurt {
                    figure: target,
                    lasting: false,
                    ..
                } => {
                    let Some(victim) = world.figure(*target) else {
                        continue;
                    };
                    // The UI speaks for a figure of the listener's player that has an owner
                    // and is still alive; a dead one is silent.
                    if victim.owner != player
                        || victim.owner == 0
                        || victim.has_flag(sf_game::figure::figure_flags::DEAD)
                    {
                        continue;
                    }
                    let Some(figure) = super::voices::voice_figure(world, *target, hero) else {
                        continue;
                    };
                    let set = super::voices::voice_set(&figure);
                    self.say_alert(
                        hero,
                        message::FIGURE_UNDER_ATTACK,
                        VoiceSource::Figure(set),
                        tick,
                    );
                }
                _ => {}
            }
        }
    }

    /// Whether the figure's quiet time has passed (its last line lies at least `quiet` ticks
    /// back). A figure that never spoke may speak.
    pub fn may_speak(&self, slot: u16, tick: u64, quiet: u64) -> bool {
        match self.voice_quiet.get(&slot) {
            None => true,
            Some(last) => tick.saturating_sub(*last) >= quiet,
        }
    }

    /// Remember that the figure just spoke.
    pub fn spoke(&mut self, slot: u16, tick: u64) {
        self.voice_quiet.insert(slot, tick);
    }

    /// Read one tick: the RTS and experience notices, gather strokes, builder/production work
    /// and footsteps. `view` is the game's own picture of each figure.
    pub fn tick(
        &mut self,
        world: &World,
        hero: u16,
        view: &SoundView<'_>,
        events: &SoundEvents<'_>,
    ) {
        let tick = world.tick;
        let at = |slot: u16| view.places.get(&slot).copied().unwrap_or([0.0; 3]);
        let model = |slot: u16| view.models.get(&slot).cloned().unwrap_or_default();

        // A work cue whose sound range starts later than its stroke (`AddSound`'s delay) is due
        // now: the row's `offset` has passed since the stroke (`SOUND-01-25`).
        self.flush_pending(tick);

        // The RTS notices (a delivery, a finished building, a claim) are the UI's.
        // Only the listener's own player: another side's finished building is not heard.
        let player = world.figure(hero).map(|f| f.owner);
        for event in events.rts {
            self.rts_voice(world, hero, event, tick);
            let cue = match event {
                // A delivery is silent (SOUND-01-6): the Collect* UI cues belong to the player's
                // gather click (the mouse behaviours), not to the drop at the store.
                sf_game::rts::RtsEvent::Delivered { .. } => None,
                sf_game::rts::RtsEvent::Completed { player: owner, .. } => {
                    (player == Some(*owner)).then_some(sf_sound::UiCue::BuildingDone)
                }
                // The click that placed it is answered in the clicking window (SOUND-01-55).
                sf_game::rts::RtsEvent::Placed { .. } => None,
                sf_game::rts::RtsEvent::Claimed {
                    object,
                    player: owner,
                } => {
                    // Only a monument's claim plays the claim cue; a bindstone binds through its
                    // Bind button, which plays PlayerBind at the click (0x00A4E9D0, SOUND-01-56).
                    let monument = world
                        .rts
                        .monuments
                        .get(object)
                        .is_some_and(|m| !m.is_bindstone());
                    (monument && player == Some(*owner))
                        .then_some(sf_sound::UiCue::MonumentActivate)
                }
                // The Bind click plays its own cue (0x00A4E9D0); the restore burst is silent.
                sf_game::rts::RtsEvent::BindstoneBound { .. } => None,
                // A produced unit's own click is the recruit cue; the spawn is silent. A
                // fallen building's crash family is not decoded yet (SOUND-01).
                sf_game::rts::RtsEvent::Produced { .. } => None,
                sf_game::rts::RtsEvent::Fallen { .. } => None,
                // A finished upgrade speaks (message 202) but plays no sample of its own.
                sf_game::rts::RtsEvent::UpgradeDone { .. } => None,
                // A lost stone has its notice line only (play/notices.rs).
                sf_game::rts::RtsEvent::MonumentLost { .. }
                | sf_game::rts::RtsEvent::MonumentHit { .. } => None,
                // A slot reset and a place unbind refresh the window; no cue of their own
                // (RTS-01-111).
                sf_game::rts::RtsEvent::SlotReset { .. }
                | sf_game::rts::RtsEvent::PlaceUnbound { .. } => None,
            };
            if let Some(cue) = cue {
                if self.ui.len() < 32 {
                    self.ui.push(cue);
                }
            }
        }
        // A level-up is audio feedback the UI cannot infer from the bar alone.
        for event in events.xp {
            if matches!(event, sf_game::experience::XpEvent::LevelUp { owner, .. } if player == Some(*owner))
                && self.ui.len() < 32
            {
                self.ui.push(sf_sound::UiCue::LevelUp);
            }
        }

        // Gather strokes: the phase 0 -> 1 edge is one take (0x006EF1B0). The cue is the figure
        // library's work job (SOUND-01-6): the row is the template's own, so a dwarf's
        // woodcutter (no `sound` row) is silent while the human's plays, and the elf gatherer's
        // `work_get_food` only exists in the elf block (SOUND-01-40).
        for (slot, worker) in &world.rts.workers {
            let phase = worker.phase;
            let before = self.last_phase.insert(*slot, phase);
            if phase == 1 && before != Some(1) {
                let job = world.figure(*slot).map(|f| f.job.id.0).unwrap_or(0);
                if !stroke_job(job) {
                    continue;
                }
                let model = view.models.get(slot).map_or("", String::as_str);
                let Some(sound) = sf_render::job_work_sound(model, job) else {
                    continue;
                };
                let Some(cue) = sf_sound::WorkCue::from_cue(sound.cue) else {
                    continue;
                };
                // The row's `offset` is `AddSound`'s delay: the cue sounds that far into the
                // clip, not at the stroke's own edge (SOUND-01-25).
                self.push_after(
                    tick,
                    sound.offset,
                    WorldCue {
                        sfx: WorldSfx::Work(cue),
                        at: at(*slot),
                        slot: *slot,
                        model: String::new(),
                    },
                );
            }
        }

        // The work clips that loop (`kDrwPlayLooped`): the **smith**'s two-variant pair
        // (`{anim = "smithhold", sound = {name = "work_smithhold", offset = 0.0, length = 5.8}}`
        // and `{anim = "smithhammer", sound = {name = "work_smithhammer", offset = 0.0, length =
        // 7}}`, `object_figure_init.lua:405-408`) and the **fisher**'s single row
        // (`kGdJobFisherWork = {"fish"; mode = kDrwPlayLooped, sound = {name =
        // "work_johnthefisherman", offset = 1.0, length = 1}}`, `:397`). Each cue sounds at its
        // row's offset into the clip and repeats every `length` while the job lasts
        // (`SOUND-01-25`, `SOUND-01-40`) - not once at the job's edge.
        self.work_loop
            .retain(|slot, _| world.figure(*slot).is_some_and(|f| loop_job(f.job.id)));
        for (slot, f) in world.figures() {
            let job = f.job.id;
            let entering = self.last_job.insert(slot, job) != Some(job);
            if entering {
                if loop_job(job) {
                    let model = model(slot);
                    let cue = loop_cue(job, false);
                    // The fisher's row comes from the library's `sound =` table; the smith's
                    // pair is the block's own mode (`smith_work_sound`), which `job_work_sound`
                    // has no row for (SOUND-01-40).
                    let offset = if job == sf_game::rts::economy::jobs::FISHER_WORK {
                        let Some(sound) = sf_render::job_work_sound(&model, job.0) else {
                            continue;
                        };
                        if sound.cue != cue.cue() {
                            continue;
                        }
                        sound.offset
                    } else {
                        if !sf_render::smith_work_sound(&model) {
                            continue;
                        }
                        0.0
                    };
                    // The first cue waits the row's `offset` into the clip; an offset of zero
                    // sounds at the job's edge.
                    let delay = delay_ticks(offset);
                    if delay == 0 {
                        self.work_loop
                            .insert(slot, (tick.saturating_add(work_ticks(cue)), true));
                        self.push(WorldCue {
                            sfx: WorldSfx::Work(cue),
                            at: at(slot),
                            slot,
                            model: String::new(),
                        });
                    } else {
                        self.work_loop
                            .insert(slot, (tick.saturating_add(delay), false));
                    }
                } else if job == sf_game::rts::economy::jobs::FOOD_WORK {
                    // The food store's keeper (kGdJobFoodWorkerWork): only the human block
                    // gives the clip a sound, a 1.4 s stretched range, so the cue plays once
                    // per work job and no template without a row is heard
                    // (SOUND-01-40).
                    if let Some(sound) = sf_render::job_work_sound(&model(slot), job.0) {
                        if let Some(cue) = sf_sound::WorkCue::from_cue(sound.cue) {
                            self.push_after(
                                tick,
                                sound.offset,
                                WorldCue {
                                    sfx: WorldSfx::Work(cue),
                                    at: at(slot),
                                    slot,
                                    model: String::new(),
                                },
                            );
                        }
                    }
                } else if job == workers::jobs::FORESTER_PLANT {
                    // A forester's planting stroke: a one-shot cue per job entry, no more than
                    // one a second.
                    let last = self.last_work_tick.insert(slot, tick).unwrap_or(0);
                    if last == 0 || tick.saturating_sub(last) >= 10 {
                        self.push(WorldCue {
                            sfx: WorldSfx::Work(sf_sound::WorkCue::GetFood),
                            at: at(slot),
                            slot,
                            model: String::new(),
                        });
                    }
                }
                continue;
            }
            // A looped clip still playing: its next cue when the row's range is up.
            if !loop_job(job) {
                continue;
            }
            let Some((next, hammer)) = self.work_loop.get_mut(&slot) else {
                continue;
            };
            if tick < *next {
                continue;
            }
            let cue = loop_cue(job, *hammer);
            *next = tick.saturating_add(work_ticks(cue));
            *hammer = !*hammer;
            self.push(WorldCue {
                sfx: WorldSfx::Work(cue),
                at: at(slot),
                slot,
                model: String::new(),
            });
        }

        // The builder's stroke (job 18, `kGdJobBuilderBuild`): the figure libraries give the
        // job's `build` clip `sound = "work_build"` (`object_figure_init.lua:393, 509, 622, 761,
        // 973, 1132`), so the cue sounds with every play of the clip, not once when the job is
        // entered. The sim restarts the job's countdown at each stroke (`next_stroke`), so the
        // tick where `countdown == anim_length` is where a stroke's clip begins.
        for (slot, f) in world.figures() {
            if f.job.id == workers::jobs::BUILDER_BUILD
                && f.anim_length > 0
                && f.countdown == f.anim_length
            {
                self.push(WorldCue {
                    sfx: WorldSfx::Work(sf_sound::WorkCue::Build),
                    at: at(slot),
                    slot,
                    model: String::new(),
                });
            }
        }

        // The hunter's shot (job 128, `kGdJobHunterHitTarget`): `object_figure_init.lua` gives the
        // job's clip `sound = "battle_fire_arrow"` and the sim restarts the job's countdown at
        // each shot, so the tick where `countdown == anim_length` is where the clip begins.
        for (slot, f) in world.figures() {
            if f.job.id == sf_game::rts::hunters::jobs::HIT_TARGET
                && f.anim_length > 0
                && f.countdown == f.anim_length
            {
                self.push(WorldCue {
                    sfx: WorldSfx::Arrow,
                    at: at(slot),
                    slot,
                    model: String::new(),
                });
            }
        }

        // Footsteps: a step per `STRIDE` world units walked. A figure leaving a walk job resets
        // its mark, so stepping onto a new walk does not fire a burst.
        for (slot, motion) in view.motions {
            let Some(f) = world.figure(*slot) else {
                continue;
            };
            let walked = motion.travelled();
            if !walked.is_finite() || !sf_render::figure_motion::is_walk_job(f.job.id) {
                self.last_travel.insert(*slot, walked);
                continue;
            }
            let last = self.last_travel.entry(*slot).or_insert(0.0);
            if walked - *last >= sf_sound::stride() {
                *last = walked;
                let ground = self.ground_at(world, f.cell);
                self.push(WorldCue {
                    sfx: WorldSfx::Step {
                        avatar: *slot == hero,
                        ground,
                    },
                    at: at(*slot),
                    slot: *slot,
                    model: model(*slot),
                });
            }
        }

        // The special idles' own voices (SOUND-01-13): the cue a figure library attaches to
        // its `idlespecial` clip (`pMovie:AddSound`, object_figure_init.lua) plays while the
        // clip plays. Ours fires once when the clip is applied and again on every wrap of its
        // loop (the pose time drops), not on the engine's half-second sound range: draft.
        for (slot, (kind, time)) in view.clips {
            let sf_render::ClipKind::Special(n) = kind else {
                continue;
            };
            let Some(name) = view
                .models
                .get(slot)
                .and_then(|m| sf_render::idle_special_sound(m, *n))
            else {
                continue;
            };
            let prev = self.last_idle_clip.insert(*slot, (*n, time.to_bits()));
            let fire =
                prev.is_none_or(|(last_n, last_time)| *n != last_n || time.to_bits() < last_time);
            if fire {
                self.push(WorldCue {
                    sfx: WorldSfx::FigureIdle {
                        cue: name.to_string(),
                    },
                    at: at(*slot),
                    slot: *slot,
                    model: String::new(),
                });
            }
        }
        // Job 81 (MeleeAbility, sim-r59): the orc drummer's and hornblower's clip loops with a
        // sound range, so the cue starts with the job and restarts every period while it lasts;
        // a figure that left the job drops its state (the cue is not restarted).
        self.ability_cue.retain(|slot, _| {
            world
                .figure(*slot)
                .is_some_and(|f| f.job.id == sf_game::JobId::MELEE_ABILITY)
        });
        for (slot, f) in world.figures() {
            if f.job.id != sf_game::JobId::MELEE_ABILITY {
                continue;
            }
            let Some(sound) = view
                .models
                .get(&slot)
                .and_then(|m| sf_render::job_loop_sound(m))
            else {
                continue;
            };
            let due = self.ability_cue.get(&slot).is_none_or(|next| tick >= *next);
            if due {
                let period = (sound.period / super::TICK.as_secs_f32()).round().max(1.0) as u64;
                self.ability_cue.insert(slot, tick + period);
                self.push(WorldCue {
                    sfx: WorldSfx::FigureIdle {
                        cue: sound.cue.to_string(),
                    },
                    at: at(slot),
                    slot,
                    model: String::new(),
                });
            }
        }
        // The environment collection's one-shots: the engine's tick (one node over the map's
        // category, 0.1 s steps, the LCG row pick and the roll against the category's terrain
        // share; SOUND-01-26). Night rows play only at night and the others only by day, by the
        // renderer's own night test (SOUND-01-54).
        if let Some(schedule) = self.one_shots.as_mut() {
            let night = sf_render::lighting::is_night(sound_day(world.tick));
            for shot in schedule.tick(super::TICK.as_secs_f32(), night) {
                if self.ambience_onsets.len() < 512 {
                    self.ambience_onsets.push((world.tick, shot.cue.clone()));
                }
                self.push(WorldCue {
                    sfx: WorldSfx::Ambience {
                        cue: shot.cue,
                        gain: shot.gain,
                        pan: shot.pan,
                    },
                    at: [0.0; 3],
                    slot: 0,
                    model: String::new(),
                });
            }
        }
    }

    /// The ambience loops the map asks for now: the effects' own and the water near the hero.
    pub fn ambient(&self, world: &World, hero: u16) -> Vec<AmbientLoop> {
        let mut out = Vec::new();
        out.extend(self.fx_loops.iter().cloned());
        if let Some(cell) = nearest_water(world, hero, WATER_NEAR) {
            out.push(AmbientLoop {
                cue: "water".to_string(),
                at: Some([
                    f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
                    0.0,
                ]),
            });
        }
        out
    }
}

/// How far from the hero a water body is heard (cells; `water`'s `FallOffMin` is 2, its
/// `FallOffMax` 25).
pub const WATER_NEAR: u16 = 5;

/// The economy jobs whose work clip an accepted gather stroke plays (`SOUND-01-6`): the
/// woodcutter (26), the stone miner and mine (35, 113), the berry gatherer (60) and the cattle
/// breeder (135). The food store's keeper (57) and the smith (120) are job-entry cues instead
/// (`SOUND-01-40`), and the fisher (98) is a looped clip whose cue repeats every second
/// (`SOUND-01-25`).
fn stroke_job(job: u16) -> bool {
    matches!(job, 26 | 35 | 113 | 60 | 135)
}

/// The economy jobs whose work clip loops with a sound range (`kDrwPlayLooped`): the smith's
/// two-variant pair (120) and the fisher's one-second row (98) (`object_figure_init.lua:397`,
/// `405-408`).
fn loop_job(job: sf_game::JobId) -> bool {
    job == workers::jobs::PRODUCTION_WORK[0] || job == sf_game::rts::economy::jobs::FISHER_WORK
}

/// The cue a looped work clip plays: the fisher's single row, or the smith's hold (the first
/// cue of its pair) and hammer.
fn loop_cue(job: sf_game::JobId, hammer: bool) -> sf_sound::WorkCue {
    if job == sf_game::rts::economy::jobs::FISHER_WORK {
        sf_sound::WorkCue::Fisherman
    } else if hammer {
        sf_sound::WorkCue::Smith
    } else {
        sf_sound::WorkCue::SmithHold
    }
}

/// The ticks a length in seconds lasts, rounded to the sim's step and never below one.
fn range_ticks(seconds: f32) -> u64 {
    (f64::from(seconds) / super::TICK.as_secs_f64())
        .round()
        .max(1.0) as u64
}

/// The ticks a work cue's sound range lasts: the figure library's `length`
/// ([`sf_sound::WorkCue::sound_range`]).
fn work_ticks(cue: sf_sound::WorkCue) -> u64 {
    range_ticks(cue.sound_range().unwrap_or(1.0))
}

/// The ticks until a row's `offset` (the `AddSound` delay) has passed: an offset below half the
/// sim's step is no delay at all.
fn delay_ticks(offset: f32) -> u64 {
    (f64::from(offset) / super::TICK.as_secs_f64()).round() as u64
}

/// The nearest cell of water within `radius` of `hero`'s cell.
fn nearest_water(world: &World, hero: u16, radius: u16) -> Option<Cell> {
    let from = world.figure(hero)?.cell;
    let r = i32::from(radius);
    let mut best: Option<(u32, Cell)> = None;
    for dy in -r..=r {
        for dx in -r..=r {
            let x = i32::from(from.x) + dx;
            let y = i32::from(from.y) + dy;
            let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                continue;
            };
            let cell = Cell::new(x, y);
            if world.grid.flags(cell) & sf_game::map::cell_flags::WATER == 0 {
                continue;
            }
            let d = (dx * dx + dy * dy) as u32;
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, cell));
            }
        }
    }
    best.map(|(_, cell)| cell)
}

impl Game {
    /// The RTS events of the tick, turned into the window's own presentation state: a bindstone's
    /// `MonumentBind` burst on its bind and the blows each stone took (RTS-01-66). Read by
    /// [`Game::sound_tick`] each tick; split out so a test drives it without a sound system.
    pub(super) fn note_rts_events(&mut self) -> Vec<sf_game::rts::RtsEvent> {
        let rts = self.world.rts.take_events();
        // A bind plays the `MonumentBind` burst on the player's bindstones of the map
        // (0x006BAFB0 with flag 0); the burst rides the effects frame for its seconds. A
        // bindstone's claim plays no bind burst: the claim cue stays the monuments' own.
        for event in &rts {
            if let sf_game::rts::RtsEvent::BindstoneBound { object, .. } = event {
                if self
                    .world
                    .rts
                    .monuments
                    .get(object)
                    .is_some_and(|m| m.is_bindstone())
                {
                    self.bind_fx.insert(*object, self.sim_tick() as f64);
                }
            }
        }
        // The blows a stone took since it was last claimed or reset (RTS-01-66): the event is the
        // only place the wound is told apart from the power a claim and a production write, so the
        // burning flame reads it (see `Game::monument_flames`). `power`/`max` are the slot's after
        // the blow, so their difference is everything it lost since the claim. A slot a blow
        // emptied is reset (0x006BB6E0) and starts its count over; so does one given up.
        for event in &rts {
            match event {
                sf_game::rts::RtsEvent::MonumentHit {
                    object, power, max, ..
                } => {
                    self.monument_damage
                        .insert(*object, max.saturating_sub(*power));
                }
                sf_game::rts::RtsEvent::SlotReset { object, .. } => {
                    self.monument_damage.remove(object);
                }
                _ => {}
            }
        }
        let now = self.sim_tick() as f64;
        self.bind_fx.retain(|_, since| now - *since <= 40.0);
        rts
    }

    /// Read this tick's work, footsteps and notices into the sound queue.
    pub(super) fn sound_tick(&mut self) {
        let alive = self
            .figure(self.hero)
            .map(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD));
        // The cutscene screen, not [`Game::in_cutscene`]: 0x005BF530 looks at the element
        // `<cont>CutScene`, which a camera program outside a cutscene does not open.
        let cutscene = self
            .ui
            .as_ref()
            .is_some_and(crate::ingame::GameUi::in_cutscene);
        self.sound_fx.music.look(alive, cutscene);
        // Drain the events first: the world is read immutably below.
        let rts = self.note_rts_events();
        self.note_deliveries(&rts);
        let xp = self.world.xp.take_events();
        let mut places = BTreeMap::new();
        let mut models = BTreeMap::new();
        for (slot, f) in self.figures() {
            let (x, y, ground) = self.drawn_at(slot, f);
            places.insert(slot, [x, y, ground + BODY_HEIGHT]);
        }
        for fig in &self.live.figures {
            if let Some(model) = fig.model.and_then(|m| self.live.models.get(m)) {
                models.insert(fig.index, model.name.clone());
            }
        }
        let clips: BTreeMap<u16, (sf_render::ClipKind, f32)> = self
            .poses
            .iter()
            .filter_map(|(slot, state)| state.clip.map(|clip| (*slot, clip)))
            .collect();
        // SOUND-01-59: the terrain counts of the frame (`0x007ABBC0`: cleared by `0x007AAC60`, added
        // by `0x007AACC0`) are taken when the ambience tick will use them, from the cells in view.
        if self
            .sound_fx
            .one_shots
            .as_ref()
            .is_some_and(|schedule| schedule.due(super::TICK.as_secs_f32()))
        {
            if let Some(counts) = self.ambience_view_counts() {
                if let Some(schedule) = self.sound_fx.one_shots.as_mut() {
                    schedule.set_frame_counts(&counts);
                }
            }
        }
        self.sound_fx.tick(
            &self.world,
            self.hero,
            &SoundView {
                motions: &self.motions,
                places: &places,
                models: &models,
                clips: &clips,
            },
            &SoundEvents { rts: &rts, xp: &xp },
        );
    }

    /// The world's one-shot sounds since the last call.
    pub fn take_world_cues(&mut self) -> Vec<WorldCue> {
        std::mem::take(&mut self.sound_fx.cues)
    }

    /// The UI samples the world's notices asked for (deliveries, level-ups).
    pub fn take_world_ui_sounds(&mut self) -> Vec<sf_sound::UiCue> {
        std::mem::take(&mut self.sound_fx.ui)
    }

    /// The unit voice lines the world asked for (the r70 mod voices, SOUND-01-MODS).
    pub fn take_world_voices(&mut self) -> Vec<VoiceCue> {
        std::mem::take(&mut self.sound_fx.voices)
    }

    /// The time of day in `0..1` (tick 0 is 07:00), as the light and the music read it.
    pub fn time_of_day(&self) -> f32 {
        sound_day(self.sim_tick())
    }

    /// What the music needs to know: the time of day (`0..1`), whether the avatar is dead, and
    /// the moments since the last call (SOUND-01-53).
    pub fn take_music_facts(&mut self) -> (f32, bool, Vec<sf_audio::MusicEvent>) {
        let time = self.time_of_day();
        let music = &mut self.sound_fx.music;
        (time, music.dead, std::mem::take(&mut music.events))
    }

    /// The mod voice lines spoken so far, `(world tick, figure, cue)` (SOUND-01-MODS).
    pub fn voice_lines(&self) -> &[(u64, u16, String)] {
        &self.sound_fx.voice_log
    }

    /// Whether the spoken clips the install carries are known yet.
    pub fn has_speech_bank(&self) -> bool {
        self.sound_fx.voice_bank.is_some()
    }

    /// Hand the game the message clips the install carries (the stems of
    /// `sound/speech/messages/`, read once by the shell from the sound system's mount): a line
    /// whose clip is absent is then never spoken nor counted.
    pub fn set_speech_bank(&mut self, stems: std::collections::BTreeSet<String>) {
        self.sound_fx.voice_bank = Some(stems);
    }

    /// The ambience loops the map asks for now.
    pub fn ambient_loops(&self) -> Vec<AmbientLoop> {
        self.sound_fx.ambient(&self.world, self.hero)
    }

    /// The terrain focus the detail overlay counts its 2x2 blocks around (`0x007AB350`): the
    /// ground point under the middle of the screen's bottom edge (`y = -1`), moved 32 world units
    /// along the horizontal view direction; on a miss, the eye moved the reach (44.8) along it.
    pub(super) fn ambience_focus(&self) -> (f32, f32) {
        let eye = self.view.eye;
        let len = self.view.forward.x.hypot(self.view.forward.y);
        let (dx, dy) = if len > 1.0e-6 {
            (self.view.forward.x / len, self.view.forward.y / len)
        } else {
            (0.0, 0.0)
        };
        let (w, h) = self.viewport;
        let bottom = (w as f32 * 0.5, h as f32);
        if let Some(hit) = self.ground_point_at(bottom, self.viewport) {
            (hit.x + dx * AMBIENCE_AHEAD, hit.y + dy * AMBIENCE_AHEAD)
        } else {
            (eye.x + dx * AMBIENCE_REACH, eye.y + dy * AMBIENCE_REACH)
        }
    }

    /// The visible frame's terrain counts per landscape number (`SOUND-01-59`), or `None` when
    /// the map carries no terrain table or has no cells to count.
    pub(super) fn ambience_view_counts(&self) -> Option<Vec<(u16, u32)>> {
        let side = self.world.grid.size();
        let slots = &self.sound_fx.terrain_slots;
        if slots.is_empty() || side < 2 {
            return None;
        }
        let heights = &self.live.heights;
        let (w, h) = self.viewport;
        let focus = self.ambience_focus();
        Some(visible_ambience_counts(
            side,
            slots,
            &self.view,
            w,
            h,
            focus,
            |x, y| heights.world_height(x, y),
            |x, y| {
                self.world
                    .grid
                    .cell(sf_game::Cell::new(x, y))
                    .map_or(0, |c| c.tile)
            },
        ))
    }

    /// Set the map's terrain category, its one-shot rows (the world-ambience placement) and the
    /// weight table the category was picked from, chosen when the map loads. The per-landscape
    /// weights and the rows build the engine's one-shot nodes (`SOUND-01-9`): one block per
    /// landscape, each with its own share of the map's ground.
    pub fn set_map_ambience(
        &mut self,
        category: Option<String>,
        rows: u32,
        weights: Vec<(String, u32)>,
        nodes: Vec<(u16, String, u32)>,
        sounds: Vec<sf_sound::ambience::EnvSound>,
        slots: sf_sound::ambience::TerrainSlots,
    ) {
        self.sound_fx.map_category = category;
        self.sound_fx.map_rows = rows;
        self.sound_fx.map_weights = weights.clone();
        self.sound_fx.terrain_slots = slots;
        // Seeded from the category, so a map's ambience is reproducible (the generator is the
        // audio crate's, never the sim's).
        let seed = self
            .sound_fx
            .map_category
            .as_deref()
            .map(|c| {
                c.bytes().fold(0x51A0_0027u64, |h, b| {
                    h.wrapping_mul(0x100_0000_01B3).wrapping_add(u64::from(b))
                })
            })
            .unwrap_or(0x51A0_0027);
        self.sound_fx.one_shots = Some(sf_sound::ambience::AmbienceNodes::new(
            &nodes, &sounds, seed,
        ));
        self.sound_fx.ambience_onsets.clear();
    }

    /// Set the ground under each of the map's tile types, for the varied steps (SOUND-01-47).
    pub fn set_tile_grounds(&mut self, grounds: Vec<Option<sf_sound::variety::Ground>>) {
        self.sound_fx.tile_grounds = grounds;
    }

    /// The map's terrain category (the placement the world-ambience one-shots would use).
    pub fn map_ambience_category(&self) -> Option<&str> {
        self.sound_fx.map_category.as_deref()
    }

    /// The number of `AttachSound` rows the map's category has ready (0 without a category).
    pub fn map_ambience_rows(&self) -> u32 {
        self.sound_fx.map_rows
    }

    /// The one-shot sources the map's nodes schedule (every row of their categories).
    pub fn map_ambience_sources(&self) -> usize {
        self.sound_fx
            .one_shots
            .as_ref()
            .map_or(0, sf_sound::ambience::AmbienceNodes::sources)
    }

    /// The blocks that roll on this map: one per landscape sound block the category table maps.
    pub fn map_ambience_nodes(&self) -> usize {
        self.sound_fx
            .one_shots
            .as_ref()
            .map_or(0, sf_sound::ambience::AmbienceNodes::nodes)
    }

    /// The map's category over all its blocks, in percent (the category's ground share).
    pub fn map_ambience_share(&self) -> f32 {
        let (Some(schedule), Some(category)) = (
            self.sound_fx.one_shots.as_ref(),
            self.sound_fx.map_category.as_deref(),
        ) else {
            return 0.0;
        };
        schedule.share_of(category)
    }

    /// The effect cues started so far, `(world tick, cue)` (bounded).
    pub fn effect_onsets(&self) -> &[(u64, String)] {
        self.sound_fx.effect_onsets()
    }

    /// The ambience one-shots fired so far, `(world tick, cue)` in time order (bounded).
    pub fn ambience_onsets(&self) -> &[(u64, String)] {
        &self.sound_fx.ambience_onsets
    }

    /// The heaviest terrain categories by ground weight, `(category, weight)`.
    pub fn map_ambience_weights(&self) -> &[(String, u32)] {
        &self.sound_fx.map_weights
    }
}

/// The visible frame's terrain counts per landscape number (`0x007ABBC0`: `0x007AAC60` clears
/// every block's count, `0x007AACC0` adds a block's triangles to its texture's block), counted
/// cheaply from the cells in view (`SOUND-01-59`): every 2x2-cell overlay block (`0x008A6490`'s
/// nine-vertex leaf; centres at even grid vertices, the nine tiles wrapping by the map mask as
/// `0x008A4AA0` does) inside the reach square around `focus` and inside the view frustum with the
/// leaf's 1.4 radius (`0x008A74F0`) adds [`AMBIENCE_BLOCK_TRIANGLES`] to every texture slot any
/// of its nine tiles names in its entry's bytes 0..2 (`0x008A4AA0`, once per slot per block;
/// slot -> landscape number through `slots`), so a block naming two slots counts in both. The
/// result is in landscape order; landscapes not drawn are absent.
#[allow(clippy::too_many_arguments)]
pub(super) fn visible_ambience_counts(
    side: u16,
    slots: &sf_sound::ambience::TerrainSlots,
    view: &sf_render::std_camera::View,
    width: u32,
    height: u32,
    focus: (f32, f32),
    height_at: impl Fn(f32, f32) -> f32,
    tile_at: impl Fn(u16, u16) -> u8,
) -> Vec<(u16, u32)> {
    use sf_render::math::Vec3;
    let mut counts: BTreeMap<u16, u32> = BTreeMap::new();
    if side < 2 || slots.is_empty() {
        return Vec::new();
    }
    let cell = sf_render::std_camera::CELL_SIZE;
    let reach = AMBIENCE_REACH;
    let radius = AMBIENCE_BLOCK_RADIUS;
    let (tan_h, tan_v) = view.half_tangents(width, height);
    let eye = view.eye;
    let last = i32::from(side) - 1;
    // The even block centres inside `focus +/- reach` on one axis, clamped to the map.
    let first = |f: f32| -> i32 {
        let v = (((f - reach) / cell).floor() as i32).clamp(0, last);
        v + (v & 1)
    };
    let end = |f: f32| -> i32 { (((f + reach) / cell).ceil() as i32).clamp(0, last) & !1 };
    let mut i = first(focus.0);
    while i <= end(focus.0) {
        let mut j = first(focus.1);
        while j <= end(focus.1) {
            let cx = i as f32 * cell;
            let cy = j as f32 * cell;
            let cz = height_at(cx, cy);
            // `0x008A74F0`: the block's centre against the view's planes, grown by its radius.
            let d = Vec3::new(cx - eye.x, cy - eye.y, cz - eye.z);
            let depth = d.dot(view.forward);
            let in_view = depth >= -radius
                && d.dot(view.right).abs() <= depth * tan_h + radius
                && d.dot(view.up).abs() <= depth * tan_v + radius;
            if in_view {
                // The block's slot mask: the union over its nine tiles of entry bytes 0..2.
                let mut named = [0u8; 27];
                let mut n = 0usize;
                for dy in -1..=1i32 {
                    for dx in -1..=1i32 {
                        let x = (i + dx).rem_euclid(i32::from(side)) as u16;
                        let y = (j + dy).rem_euclid(i32::from(side)) as u16;
                        for &slot in slots.slots_of(tile_at(x, y)) {
                            if !named.iter().take(n).any(|&s| s == slot) {
                                if let Some(at) = named.get_mut(n) {
                                    *at = slot;
                                    n += 1;
                                }
                            }
                        }
                    }
                }
                for &slot in named.iter().take(n) {
                    if let Some(landscape) = slots.landscape_of(slot) {
                        *counts.entry(landscape).or_insert(0) += AMBIENCE_BLOCK_TRIANGLES;
                    }
                }
            }
            j += 2;
        }
        i += 2;
    }
    counts.into_iter().collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::rts::objects::ResourceObject;
    use sf_game::rts::workers::WorkerData;
    use sf_game::{Figure, JobTable, MapGrid};

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(5, 5),
                ..Figure::default()
            },
        );
        w
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        fx: &mut SoundFx,
        w: &World,
        hero: u16,
        motions: &BTreeMap<u16, FigureMotion>,
        places: &BTreeMap<u16, [f32; 3]>,
        models: &BTreeMap<u16, String>,
        clips: &BTreeMap<u16, (sf_render::ClipKind, f32)>,
        rts: &[sf_game::rts::RtsEvent],
        xp: &[sf_game::experience::XpEvent],
    ) {
        fx.tick(
            w,
            hero,
            &SoundView {
                motions,
                places,
                models,
                clips,
            },
            &SoundEvents { rts, xp },
        );
    }

    /// A figure standing in a special idle the sound pass reads.
    fn idle_clips(slot: u16, n: u8, times: &[f32]) -> BTreeMap<u16, (sf_render::ClipKind, f32)> {
        BTreeMap::from([(
            slot,
            (
                sf_render::ClipKind::Special(n),
                *times.last().unwrap_or(&0.0),
            ),
        )])
    }

    /// The smith's cue repeats at the figure library's own sound ranges (SOUND-01-25):
    /// `work_smithhold` every 5.8 s (58 ticks), `work_smithhammer` every 7 s (70 ticks), the two
    /// variants alternating while the job lasts - not at the old fixed one-second rate.
    #[test]
    fn the_smiths_strokes_repeat_at_the_libraries_lengths() {
        let mut w = world();
        w.figure_mut(1).unwrap().job.id = workers::jobs::PRODUCTION_WORK[0];
        let mut fx = SoundFx::default();
        let places = BTreeMap::from([(1u16, [1.0, 2.0, 3.0])]);
        // The human block is one of the two that gives the smith its two-variant loop.
        let models = BTreeMap::from([(1u16, "figure_human".to_string())]);
        let clips = BTreeMap::new();
        let mut strokes: Vec<(u64, sf_sound::WorkCue)> = Vec::new();
        for tick in 0..220u64 {
            w.tick = tick;
            let before = fx.cues.len();
            run(
                &mut fx,
                &w,
                1,
                &BTreeMap::new(),
                &places,
                &models,
                &clips,
                &[],
                &[],
            );
            for cue in &fx.cues[before..] {
                if let WorldSfx::Work(work) = cue.sfx {
                    strokes.push((tick, work));
                }
            }
        }
        // Hold at the entry, hammer 58 ticks later, hold again 70 ticks after that (tick 128),
        // and the next hammer at 186: the library's 5.8/7 s ranges.
        assert_eq!(
            strokes,
            vec![
                (0, sf_sound::WorkCue::SmithHold),
                (58, sf_sound::WorkCue::Smith),
                (128, sf_sound::WorkCue::SmithHold),
                (186, sf_sound::WorkCue::Smith),
            ]
        );
        // Leaving the job stops the loop.
        w.figure_mut(1).unwrap().job.id = sf_game::JobId::NOTHING;
        w.tick = 200;
        let before = fx.cues.len();
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        assert_eq!(fx.cues.len(), before, "no stroke once the forge is left");
        assert!(fx.work_loop.is_empty(), "the loop's state is dropped");
    }

    /// An effect's one-shot cue plays once per instance; its loops sound while it lives, the
    /// nearest per cue name, and stop with it (SOUND-01-16).
    #[test]
    fn effect_cues_play_once_and_loops_follow_the_instance() {
        use crate::effects_view::FrameSound;
        let hit = FrameSound {
            key: 1,
            cue: "spell_hit".into(),
            looped: false,
            at: [10.0, 10.0, 0.0],
        };
        let near = FrameSound {
            key: 2,
            cue: "object_torch".into(),
            looped: true,
            at: [20.0, 10.0, 0.0],
        };
        let far = FrameSound {
            key: 3,
            cue: "object_torch".into(),
            looped: true,
            at: [90.0, 10.0, 0.0],
        };
        let mut fx = SoundFx::default();
        let hero = Some([0.0, 10.0, 0.0]);
        let all = [hit.clone(), near.clone(), far];
        fx.effect_sounds(&all, 5, hero);
        fx.effect_sounds(&all, 6, hero);
        let played: Vec<_> = fx.cues.iter().map(|c| c.sfx.clone()).collect();
        assert_eq!(
            played,
            vec![WorldSfx::Effect {
                cue: "spell_hit".into()
            }]
        );
        let loops = fx.ambient(&world(), 0);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].at, Some(near.at));
        assert_eq!(fx.effect_onsets().len(), 2);
        // The instance ends: the loop stops, and a new instance of the key plays again.
        fx.effect_sounds(&[], 7, hero);
        assert!(fx.ambient(&world(), 0).is_empty());
        fx.effect_sounds(&[hit], 8, hero);
        assert_eq!(fx.cues.len(), 2);
    }

    /// The varied sounds' house layers (SOUND-01-49): three once per falling house, a crackle
    /// every 3 to 7 seconds while one burns, and none with the switch off.
    #[test]
    fn a_falling_and_a_burning_house_get_their_layers_only_with_varied_sounds() {
        use crate::effects_view::FrameSound;
        let sound = |key, cue: &str| FrameSound {
            key,
            cue: cue.into(),
            looped: true,
            at: [10.0, 10.0, 0.0],
        };
        let all = [
            sound(1, "object_house_destroy"),
            sound(2, "object_house_burn"),
        ];
        let hero = Some([0.0, 10.0, 0.0]);
        let mut plain = SoundFx::default();
        plain.effect_sounds(&all, 5, hero);
        assert!(plain.cues.is_empty() && plain.pending.is_empty());

        let mut fx = SoundFx {
            varied: true,
            ..SoundFx::default()
        };
        let mut heard: Vec<(u64, String)> = Vec::new();
        for tick in 5..305 {
            fx.ran(0.1);
            fx.effect_sounds(&all, tick, hero);
            fx.flush_pending(tick);
            heard.extend(fx.cues.drain(..).filter_map(|c| match c.sfx {
                WorldSfx::Effect { cue } => Some((tick, cue)),
                _ => None,
            }));
        }
        let of = |cue: &str| -> Vec<u64> {
            let named = heard.iter().filter(|(_, c)| c == cue);
            named.map(|(t, _)| *t).collect()
        };
        assert_eq!(of("of_collapse_crush"), [5]);
        assert_eq!(of("of_collapse_wood"), [6]);
        assert_eq!(of("of_collapse_stone"), [11]);
        let crackles = of(sf_sound::variety::FIRE_LAYER);
        assert!((4..=10).contains(&crackles.len()), "{crackles:?}");
        assert!(crackles
            .windows(2)
            .all(|w| (30..=71).contains(&(w[1] - w[0]))));
        // Ticks alone (a faster game) bring no more crackles.
        let quiet = fx.fx_onsets.len();
        for tick in 305..2305 {
            fx.effect_sounds(&all, tick, hero);
        }
        assert!(
            fx.fx_onsets.len() <= quiet + 1,
            "at most the one already due"
        );
    }

    /// A flock near the camera calls every 9 to 20 seconds by day, over a landscape with birds.
    #[test]
    fn a_flock_calls_now_and_then_by_day() {
        // `sound_day` reads the process-wide dev hour, which the dev-menu tests write; their
        // lock keeps this test from looking at the clock while one of them has a row in hand.
        let _settings = crate::test_locks::render_settings();
        // Noon of the first day: the clock starts in the morning, so look for the first day tick.
        let mut fx = SoundFx {
            varied: true,
            map_category: Some("grass".into()),
            ..SoundFx::default()
        };
        let day = (0..200_000u64)
            .step_by(100)
            .find(|t| fx.flock_call_due(*t) && fx.flock_call_due(*t + 400))
            .unwrap();
        fx.flock_call(day, None);
        fx.ran(0.5);
        assert!(fx.cues.is_empty() && !fx.flock_call_due(day));
        fx.ran(0.5);
        assert!(fx.flock_call_due(day), "looked for again after a second");
        fx.flock_call(day, Some([1.0, 2.0, 15.0]));
        assert_eq!(fx.cues.len(), 1);
        assert_eq!(fx.cues[0].at, [1.0, 2.0, 15.0]);
        fx.ran(8.75);
        assert!(!fx.flock_call_due(day + 210), "the ticks do not count");
        fx.ran(12.0);
        assert!(fx.flock_call_due(day + 210));
        fx.map_category = Some("lava".into());
        assert!(!fx.flock_call_due(day + 210), "no birds over lava");
        fx.map_category = Some("grass".into());
        fx.varied = false;
        assert!(!fx.flock_call_due(day + 210), "the switch");
    }

    /// The ground of a step is its tile's; water and the switch off give none (SOUND-01-47).
    #[test]
    fn a_step_knows_the_ground_of_its_tile() {
        use sf_sound::variety::Ground;
        let w = world();
        let cell = Cell::new(5, 5);
        let tile = usize::from(w.grid.cell(cell).unwrap().tile);
        let mut tile_grounds = vec![None; 256];
        tile_grounds[tile] = Some(Ground::Snow);
        let mut fx = SoundFx {
            varied: true,
            tile_grounds,
            ..SoundFx::default()
        };
        assert_eq!(fx.ground_at(&w, cell), Some(Ground::Snow));
        fx.varied = false;
        assert_eq!(fx.ground_at(&w, cell), None);
    }

    fn blow_run(fx: &mut SoundFx, w: &World, rts: &[sf_game::rts::RtsEvent]) {
        run(
            fx,
            w,
            1,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            rts,
            &[],
        );
    }

    fn blow(player: u16) -> sf_game::rts::RtsEvent {
        sf_game::rts::RtsEvent::MonumentHit {
            player,
            object: 9,
            kind: 0x303,
            power: 400,
            max: 500,
        }
    }

    /// A blow on the player's own stone makes the player's voice say message 204 (RTS-01-67),
    /// once per the speech gate's quiet time (7..22 s), never for another player's stone, and
    /// writes nothing else (no notice cue, no ring).
    #[test]
    fn a_blow_on_the_players_stone_speaks_message_204_once_per_quiet_time() {
        let mut w = world();
        let mut fx = SoundFx::default();
        // Another player's stone: silent.
        w.tick = 100;
        blow_run(&mut fx, &w, &[blow(2)]);
        assert!(fx.voice_log.is_empty());
        // The player's own stone: one line, the male player bank, category 1.
        blow_run(&mut fx, &w, &[blow(1)]);
        assert_eq!(fx.voice_log.len(), 1);
        let said = &fx.voice_log[0].2;
        assert!(
            (1..=3)
                .any(|t| *said
                    == alert_cue(message::STONE_HIT, VoiceSource::Stone { female: false }, t)),
            "unexpected stem {said}"
        );
        assert!(fx.ui.is_empty() && fx.cues.is_empty());
        // A blow every tick for six seconds: still the one line (the quiet time is >= 7 s).
        for t in 101..160 {
            w.tick = t;
            blow_run(&mut fx, &w, &[blow(1)]);
            fx.voices.clear();
        }
        assert_eq!(fx.voice_log.len(), 1);
        // 22.1 s after the first, whatever the roll, the gate is open (the first line has been
        // taken by the shell: nothing is speaking, the engine's first guard).
        fx.voices.clear();
        w.tick = 100 + 221;
        blow_run(&mut fx, &w, &[blow(1)]);
        assert_eq!(fx.voice_log.len(), 2);
    }

    /// A female avatar speaks the female bank (variant 2, 0x005C0B70).
    #[test]
    fn the_alert_voice_follows_the_avatars_sex() {
        let mut w = world();
        if let Some(f) = w.figure_mut(1) {
            f.flags |= sf_game::figure::figure_flags::FEMALE;
        }
        let mut fx = SoundFx::default();
        blow_run(&mut fx, &w, &[blow(1)]);
        let said = &fx.voice_log[0].2;
        assert!((1..=3).any(
            |t| *said == alert_cue(message::STONE_HIT, VoiceSource::Stone { female: true }, t)
        ));
    }

    fn building(owner: u16, race: u8) -> sf_game::rts::construction::BuildingRecord {
        sf_game::rts::construction::BuildingRecord {
            owner,
            race,
            ..Default::default()
        }
    }

    fn said_one_of(fx: &SoundFx, n: usize, message: u16, source: VoiceSource) -> bool {
        (1..=3).any(|t| {
            fx.voice_log
                .get(n)
                .is_some_and(|l| l.2 == alert_cue(message, source, t))
        })
    }

    /// The UI main's family (RTS-01-69): a finished building, a blow on a building, the loss of
    /// a stone and a swing at a figure speak in the references' voices, for the hero's own
    /// player only, and every line passes the one gate of its voice set (RTS-01-70).
    #[test]
    fn the_voice_family_speaks_for_the_players_own_through_one_gate_per_set() {
        use sf_game::handlers::GameEvent;
        use sf_game::rts::RtsEvent;
        let mut w = world();
        w.rts.records.insert(7, building(1, 1));
        w.rts.records.insert(8, building(2, 1));
        let mut fx = SoundFx::default();
        let lost = RtsEvent::MonumentLost {
            player: 1,
            object: 9,
            kind: 0x303,
        };
        // A finished building of the player: message 201 in its race's voice (set 1).
        w.tick = 1000;
        blow_run(
            &mut fx,
            &w,
            &[RtsEvent::Completed {
                player: 1,
                building: 7,
            }],
        );
        assert!(said_one_of(
            &fx,
            0,
            message::BUILDING_DONE,
            VoiceSource::Building { race: 1 }
        ));
        // An enemy's building: silent.
        fx.voices.clear();
        w.tick = 2000;
        blow_run(
            &mut fx,
            &w,
            &[RtsEvent::Completed {
                player: 2,
                building: 8,
            }],
        );
        assert_eq!(fx.voice_log.len(), 1);
        // A blow on the player's building (event 0x20): message 208, set 1, 7..22 s after the
        // last line of set 1 - well past here.
        let hit = GameEvent::BuildingHit {
            attacker: 5,
            building: 7,
            damage: 3,
        };
        fx.game_voices(&w, 1, std::slice::from_ref(&hit), 2000);
        assert!(said_one_of(
            &fx,
            1,
            message::BUILDING_HIT,
            VoiceSource::Building { race: 1 }
        ));
        // The same blow on the enemy building: silent.
        fx.voices.clear();
        let enemy_hit = GameEvent::BuildingHit {
            attacker: 5,
            building: 8,
            damage: 3,
        };
        fx.game_voices(&w, 1, &[enemy_hit], 4000);
        assert_eq!(fx.voice_log.len(), 2);
        // The set-0 bank: a lost stone speaks 206; a second line of the bank 0.5 s later is
        // held by the shared gate (1.5 s) whatever its message is.
        w.tick = 5000;
        blow_run(&mut fx, &w, std::slice::from_ref(&lost));
        assert!(said_one_of(
            &fx,
            2,
            message::STONE_LOST,
            VoiceSource::Stone { female: false }
        ));
        fx.voices.clear();
        w.tick = 5005;
        blow_run(&mut fx, &w, std::slice::from_ref(&lost));
        assert_eq!(
            fx.voice_log.len(),
            3,
            "the set's gate holds the second line"
        );
        w.tick = 5020;
        blow_run(&mut fx, &w, &[lost]);
        assert_eq!(fx.voice_log.len(), 4, "1.5 s later it passes");
        // A swing at the hero (events 5/0x19/0x1F name the swing's TARGET, RTS-01-69 round 4):
        // message 104 in the hero's own voice set (set 0, the stone bank's gate), held 5..10 s
        // after the last line of the set - the stone line at 5020 holds 5030 - and spoken later.
        fx.voices.clear();
        // The damage deal_damage posts (a blade, a shot or a spell alike) is the line; the
        // swing event that did damage is not counted a second time.
        let swing = GameEvent::FigureHurt {
            attacker: 5,
            figure: 1,
            damage: 4,
            lasting: false,
        };
        let blow = GameEvent::Swing {
            attacker: 5,
            target: 1,
            chance: 50,
            hit: true,
            raw: 4,
            damage: 4,
        };
        fx.game_voices(&w, 1, std::slice::from_ref(&blow), 7000);
        assert_eq!(
            fx.voice_log.len(),
            4,
            "a swing that did damage speaks by its hurt event"
        );
        fx.game_voices(&w, 1, std::slice::from_ref(&swing), 5030);
        assert_eq!(
            fx.voice_log.len(),
            4,
            "the set's gate holds it 3 s after a line"
        );
        fx.game_voices(&w, 1, &[swing], 9000);
        assert_eq!(fx.voice_log.len(), 5, "spoken once the gate has passed");
        let hero_set = super::super::voices::voice_set(
            &super::super::voices::voice_figure(&w, 1, 1).unwrap_or_default(),
        );
        assert!(said_one_of(
            &fx,
            4,
            message::FIGURE_UNDER_ATTACK,
            VoiceSource::Figure(hero_set)
        ));
        // A swing at an enemy figure is not the listener's: silent.
        w.insert(
            5,
            Figure {
                owner: 2,
                cell: Cell::new(6, 5),
                ..Figure::default()
            },
        );
        fx.voices.clear();
        let at_enemy = GameEvent::FigureHurt {
            attacker: 1,
            figure: 5,
            damage: 4,
            lasting: false,
        };
        fx.game_voices(&w, 1, &[at_enemy], 20000);
        assert_eq!(
            fx.voice_log.len(),
            5,
            "a swing at another player's figure is silent"
        );
        // A finished upgrade (event 0x2F, message 202) speaks in the building's race voice, for
        // the player's own building only.
        fx.voices.clear();
        w.tick = 9500;
        blow_run(
            &mut fx,
            &w,
            &[RtsEvent::UpgradeDone {
                player: 2,
                building: 8,
                upgrade: 1,
            }],
        );
        assert_eq!(fx.voice_log.len(), 5, "an enemy's upgrade is silent");
        blow_run(
            &mut fx,
            &w,
            &[RtsEvent::UpgradeDone {
                player: 1,
                building: 7,
                upgrade: 1,
            }],
        );
        assert!(said_one_of(
            &fx,
            5,
            message::BUILDING_NOTICE,
            VoiceSource::Building { race: 1 }
        ));
    }

    /// RTS-01-72: a hero in a melee that goes on for a minute (600 ticks, a blow on it every
    /// 10 ticks) speaks its line 104 once per gate window of its voice set - 5..10 s (50..100
    /// ticks) - so six to twelve times, never on every blow.
    #[test]
    fn a_hero_in_a_minute_long_melee_speaks_once_per_gate_window() {
        use sf_game::handlers::GameEvent;
        let w = world();
        let mut fx = SoundFx::default();
        let hurt = GameEvent::FigureHurt {
            attacker: 5,
            figure: 1,
            damage: 4,
            lasting: false,
        };
        let mut last: Option<u64> = None;
        for tick in (1000u64..1600).step_by(10) {
            let before = fx.voice_log.len();
            fx.game_voices(&w, 1, std::slice::from_ref(&hurt), tick);
            // The queue is played out between blows.
            fx.voices.clear();
            if fx.voice_log.len() > before {
                if let Some(prev) = last {
                    let gap = tick - prev;
                    assert!(
                        (50..=100).contains(&gap) || gap == 100 + 10,
                        "two lines {gap} ticks apart"
                    );
                }
                last = Some(tick);
            }
        }
        let n = fx.voice_log.len();
        eprintln!("lines spoken by a hero in 600 ticks of melee: {n}");
        assert!((6..=12).contains(&n), "{n} lines in a minute");
    }
    #[test]
    fn the_quiet_time_runs_from_seven_to_twenty_two_seconds() {
        assert_eq!(quiet_ticks(message::STONE_HIT, 0), 70);
        assert_eq!(quiet_ticks(message::STONE_HIT, 0x7FFF), 220);
    }

    /// A gather stroke's cue waits its row's `offset` into the clip (`AddSound`'s delay,
    /// SOUND-01-25): the human woodcutter's row is `offset = 0.20` (`object_figure_init.lua:390`),
    /// two ticks at the sim's 0.1 s step.
    #[test]
    fn a_gather_stroke_plays_its_cue_at_the_rows_offset() {
        let mut w = world();
        if let Some(f) = w.figure_mut(1) {
            f.job.id = sf_game::JobId(26); // WOOD_CUT
        }
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x200, Cell::new(6, 5), 0, 100));
        w.rts.workers.insert(
            1,
            WorkerData {
                target: 7,
                phase: 1,
                ..WorkerData::default()
            },
        );
        let places = BTreeMap::from([(1, [1.0, 2.0, 3.0])]);
        // The human block is what gives the woodcutter's clip its `work_cut_tree` row.
        let models = BTreeMap::from([(1u16, "figure_human".to_string())]);
        let mut fx = SoundFx::default();
        let mut played: Vec<(u64, sf_sound::WorkCue)> = Vec::new();
        for tick in 0..6u64 {
            w.tick = tick;
            let before = fx.cues.len();
            run(
                &mut fx,
                &w,
                1,
                &BTreeMap::new(),
                &places,
                &models,
                &BTreeMap::new(),
                &[],
                &[],
            );
            for cue in &fx.cues[before..] {
                if let WorldSfx::Work(work) = cue.sfx {
                    played.push((tick, work));
                }
            }
        }
        // The stroke's edge is tick 0; the row's 0.20 s offset puts the cue at tick 2, once.
        assert_eq!(played, vec![(2, sf_sound::WorkCue::CutTree)]);
        assert_eq!(fx.cues.len(), 1);
        assert_eq!(fx.cues[0].at, [1.0, 2.0, 3.0]);
    }

    /// The fisher's `kGdJobFisherWork` clip is `kDrwPlayLooped` with a `work_johnthefisherman`
    /// range of `offset = 1.0, length = 1` (`object_figure_init.lua:397`), so its cue sounds 1 s
    /// into the clip and again every second while the job lasts - not once on the gather edge.
    #[test]
    fn the_fisher_sounds_its_row_every_second_from_one_second_in() {
        let mut w = world();
        if let Some(f) = w.figure_mut(1) {
            f.job.id = sf_game::rts::economy::jobs::FISHER_WORK;
        }
        let models = BTreeMap::from([(1u16, "figure_human".to_string())]);
        let places = BTreeMap::from([(1, [1.0, 2.0, 3.0])]);
        let mut fx = SoundFx::default();
        let mut played: Vec<(u64, sf_sound::WorkCue)> = Vec::new();
        for tick in 0..45u64 {
            w.tick = tick;
            let before = fx.cues.len();
            run(
                &mut fx,
                &w,
                1,
                &BTreeMap::new(),
                &places,
                &models,
                &BTreeMap::new(),
                &[],
                &[],
            );
            for cue in &fx.cues[before..] {
                if let WorldSfx::Work(work) = cue.sfx {
                    played.push((tick, work));
                }
            }
        }
        let ticks: Vec<u64> = played.iter().map(|(tick, _)| *tick).collect();
        assert_eq!(
            ticks,
            vec![10, 20, 30, 40],
            "the 1 s loop from its 1 s offset"
        );
        assert!(
            played
                .iter()
                .all(|(_, cue)| *cue == sf_sound::WorkCue::Fisherman),
            "the fisher's single row"
        );
        // The clip is looped, so leaving the job ends it.
        if let Some(f) = w.figure_mut(1) {
            f.job.id = sf_game::JobId::NOTHING;
        }
        w.tick = 45;
        let before = fx.cues.len();
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &BTreeMap::new(),
            &[],
            &[],
        );
        assert_eq!(fx.cues.len(), before, "no line once the fisher walks home");
        assert!(fx.work_loop.is_empty());
    }

    /// The work cue is the figure template's own row (SOUND-01-40): the dwarf block
    /// has no woodcutter row, so a dwarf's stroke is silent while a human's plays (two ticks
    /// later, the row's 0.20 s offset).
    #[test]
    fn a_dwarf_woodcutter_has_no_work_cue() {
        let mut w = world();
        if let Some(f) = w.figure_mut(1) {
            f.job.id = sf_game::JobId(26);
        }
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x200, Cell::new(6, 5), 0, 100));
        w.rts.workers.insert(
            1,
            WorkerData {
                target: 7,
                phase: 1,
                ..WorkerData::default()
            },
        );
        let places = BTreeMap::from([(1, [1.0, 2.0, 3.0])]);
        for (model, expected) in [("figure_dwarf", 0usize), ("figure_human", 1)] {
            let models = BTreeMap::from([(1u16, model.to_string())]);
            let mut fx = SoundFx::default();
            for tick in 0..4u64 {
                w.tick = tick;
                run(
                    &mut fx,
                    &w,
                    1,
                    &BTreeMap::new(),
                    &places,
                    &models,
                    &BTreeMap::new(),
                    &[],
                    &[],
                );
            }
            assert_eq!(fx.cues.len(), expected, "{model}");
        }
    }

    /// The food store's keeper speaks when its work job starts, and only in a template whose row
    /// carries the sound (the human block's 1.4 s `work_get_food`; the other blocks have none).
    #[test]
    fn the_food_store_keeper_speaks_only_in_the_human_template() {
        for (model, expected) in [
            ("figure_human", Some(sf_sound::WorkCue::GetFood)),
            ("figure_dwarf", None),
        ] {
            let mut w = world();
            if let Some(f) = w.figure_mut(1) {
                f.job.id = sf_game::rts::economy::jobs::FOOD_WORK;
            }
            let models = BTreeMap::from([(1u16, model.to_string())]);
            let mut fx = SoundFx::default();
            run(
                &mut fx,
                &w,
                1,
                &BTreeMap::new(),
                &BTreeMap::from([(1, [1.0, 2.0, 3.0])]),
                &models,
                &BTreeMap::new(),
                &[],
                &[],
            );
            let played: Vec<_> = fx
                .cues
                .iter()
                .filter_map(|c| match c.sfx {
                    WorldSfx::Work(work) => Some(work),
                    _ => None,
                })
                .collect();
            assert_eq!(played.first().copied(), expected, "{model}");
        }
    }

    #[test]
    fn a_delivery_is_silent_and_a_level_up_is_a_ui_notice() {
        let w = world();
        let rts = [sf_game::rts::RtsEvent::Delivered {
            figure: 1,
            player: 1,
            good: sf_game::rts::good::LOG,
            amount: 10,
        }];
        let xp = [sf_game::experience::XpEvent::LevelUp { owner: 1, level: 2 }];
        let mut fx = SoundFx::default();
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &rts,
            &xp,
        );
        assert_eq!(fx.ui, [sf_sound::UiCue::LevelUp]);
    }

    /// SOUND-01-56: a finished building, a claimed stone and a level are heard by their own
    /// player only, and a placed building is answered by its click, not by the world.
    #[test]
    fn only_the_listeners_own_player_hears_the_notices() {
        use sf_game::rts::{Monument, RtsEvent, SpecialObject};
        let mut w = world();
        // A claimed race monument (not a bindstone): only a monument's claim plays the cue.
        w.rts.monuments.insert(
            9,
            Monument::placed(&SpecialObject {
                id: 9,
                kind: 0x303,
                cell: Cell::new(6, 5),
                angle: 0,
                capacity: 1,
            }),
        );
        let heard = |player: u16| {
            let rts = [
                RtsEvent::Completed {
                    building: 3,
                    player,
                },
                RtsEvent::Claimed { object: 9, player },
            ];
            let xp = [sf_game::experience::XpEvent::LevelUp {
                owner: player,
                level: 2,
            }];
            let mut fx = SoundFx::default();
            let (none, places, models, clips) = Default::default();
            run(&mut fx, &w, 1, &none, &places, &models, &clips, &rts, &xp);
            fx.ui
        };
        assert_eq!(
            heard(1),
            [
                sf_sound::UiCue::BuildingDone,
                sf_sound::UiCue::MonumentActivate,
                sf_sound::UiCue::LevelUp
            ]
        );
        assert!(heard(2).is_empty(), "another player's are not heard");
    }

    /// SOUND-01-53: the music hears one death per death, none for a game loaded with a dead
    /// avatar, the end of a cutscene however it ends, and a move inside the map.
    #[test]
    fn the_music_hears_deaths_cutscene_ends_and_moves_once() {
        use sf_audio::MusicEvent;
        let mut facts = MusicFacts::default();
        facts.look(Some(false), false);
        assert!(!facts.dead && facts.events.is_empty(), "loaded dead");
        facts.look(Some(true), false);
        facts.look(Some(false), false);
        facts.look(Some(false), false);
        assert!(facts.dead);
        assert_eq!(std::mem::take(&mut facts.events), [MusicEvent::AvatarDied]);
        facts.look(None, false);
        assert!(facts.dead, "a missing figure changes nothing");
        facts.look(Some(true), false);
        assert!(!facts.dead, "back to life");
        assert!(facts.events.is_empty(), "which starts no opener");
        facts.moved();
        assert_eq!(std::mem::take(&mut facts.events), [MusicEvent::Portal]);
        facts.look(Some(true), true);
        facts.look(Some(true), true);
        assert!(facts.events.is_empty(), "it still runs");
        facts.look(Some(true), false);
        facts.look(Some(true), false);
        assert_eq!(
            std::mem::take(&mut facts.events),
            [MusicEvent::CutsceneEnded]
        );
    }

    /// A script one-shot (`ScriptOut::UiSound`) queues a UI sample and the queue is bounded
    /// (SOUND-01-14): many scripts in one tick cannot grow it without bound.
    #[test]
    fn a_script_ui_sound_queues_bounded() {
        let mut fx = SoundFx::default();
        fx.push_ui(sf_sound::UiCue::ObjectVolcanoGrumble);
        assert_eq!(fx.ui, [sf_sound::UiCue::ObjectVolcanoGrumble]);
        for _ in 0..100 {
            fx.push_ui(sf_sound::UiCue::Alarm);
        }
        assert_eq!(fx.ui.len(), 32);
    }

    /// The hunter's shot (job 128) plays `battle_fire_arrow` once per clip: the sim restarts the
    /// job's countdown at each shot, so `countdown == anim_length` marks the clip's first tick
    /// (`object_figure_init.lua`'s `kGdJobHunterHitTarget ... sound = "battle_fire_arrow"`).
    #[test]
    fn a_hunter_shot_plays_the_arrow_cue_once_per_clip() {
        let mut w = world();
        if let Some(f) = w.figure_mut(1) {
            f.job.id = sf_game::rts::hunters::jobs::HIT_TARGET;
            f.countdown = 17;
            f.anim_length = 17;
        }
        let places = BTreeMap::from([(1, [1.0, 2.0, 3.0])]);
        let mut fx = SoundFx::default();
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &[],
            &[],
        );
        assert_eq!(fx.cues.len(), 1);
        assert_eq!(fx.cues[0].sfx, WorldSfx::Arrow);
        // Mid-clip the shot does not repeat.
        if let Some(f) = w.figure_mut(1) {
            f.countdown = 16;
        }
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &[],
            &[],
        );
        assert_eq!(fx.cues.len(), 1, "one cue per clip");
    }

    #[test]
    fn a_walking_figure_steps_once_per_stride() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.insert(
            2,
            Figure {
                owner: 1,
                cell: Cell::new(0, 0),
                job: sf_game::JobRecord {
                    id: sf_game::JobId(24), // WOOD_WALK, a walk job
                    ..sf_game::JobRecord::default()
                },
                ..Figure::default()
            },
        );
        let mut motion = FigureMotion::at((0, 0), sf_game::Direction::new(0));
        let mut places = BTreeMap::new();
        places.insert(2, [0.0; 3]);
        let mut fx = SoundFx::default();
        let input = sf_render::figure_motion::MotionInput {
            cell: (2, 0),
            direction: sf_game::Direction::new(0),
            countdown: 0,
            anim_length: 4,
            stance: sf_render::figure_motion::Stance::Walk,
            swapping: false,
            next: sf_game::Direction::new(0),
            walk_cycle: 0.0,
        };
        for tick in 0..12 {
            motion.update(&input, tick, 0.0, 0.1);
            let motions = BTreeMap::from([(2, motion.clone())]);
            run(
                &mut fx,
                &w,
                2,
                &motions,
                &places,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &[],
                &[],
            );
        }
        let steps = fx
            .cues
            .iter()
            .filter(|c| matches!(c.sfx, WorldSfx::Step { avatar: true, .. }))
            .count();
        assert!(steps >= 1, "the avatar's steps played: {steps}");
    }

    /// Job 81 (MeleeAbility): the orc drummer's cue starts with the job, restarts every period
    /// (5.16 s = 52 ticks) and stops with the job; a figure whose library has none stays silent.
    #[test]
    fn the_drummers_ability_cue_starts_restarts_and_stops_with_job_81() {
        let mut w = world();
        w.figure_mut(1).unwrap().job.id = sf_game::JobId::MELEE_ABILITY;
        let mut fx = SoundFx::default();
        let models = BTreeMap::from([(1u16, "figure_orc_drummer".to_string())]);
        let places = BTreeMap::from([(1u16, [1.0, 2.0, 3.0])]);
        let clips = BTreeMap::new();
        let count = |fx: &SoundFx| {
            fx.cues
                .iter()
                .filter(|c| matches!(&c.sfx, WorldSfx::FigureIdle { cue } if cue == "battle_orcdrummer"))
                .count()
        };
        for (tick, want) in [(100u64, 1usize), (130, 1), (152, 2), (170, 2)] {
            w.tick = tick;
            run(
                &mut fx,
                &w,
                1,
                &BTreeMap::new(),
                &places,
                &models,
                &clips,
                &[],
                &[],
            );
            assert_eq!(count(&fx), want, "tick {tick}");
        }
        w.figure_mut(1).unwrap().job.id = sf_game::JobId::WARRIOR_NOTHING;
        w.tick = 210;
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        assert_eq!(count(&fx), 2, "the cue stops with the job");
    }

    /// The blade weaver's special carries its voice: the cue fires when the clip is applied
    /// (the pose state's first frame of it) and again on every wrap of the loop, but not
    /// while the playhead only advances (SOUND-01-13).
    #[test]
    fn a_special_idle_fires_its_voice_on_entry_and_on_the_loop_wrap() {
        let w = world();
        let mut fx = SoundFx::default();
        let models = BTreeMap::from([(1u16, "figure_npc_blade_weaver".to_string())]);
        let places = BTreeMap::from([(1u16, [1.0, 2.0, 3.0])]);
        // The clip applied: the cue.
        let clips = idle_clips(1, 1, &[0.5]);
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        let fired = |fx: &SoundFx| {
            fx.cues
                .iter()
                .filter(|c| matches!(&c.sfx, WorldSfx::FigureIdle { cue } if cue == "idle_npc_bladeweaver"))
                .count()
        };
        assert_eq!(fired(&fx), 1);
        // The playhead advances: silent.
        let clips = idle_clips(1, 1, &[0.83]);
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        assert_eq!(fired(&fx), 1);
        // The loop wraps: the cue again.
        let clips = idle_clips(1, 1, &[0.03]);
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        assert_eq!(fired(&fx), 2);
        // A figure whose library attaches nothing stays silent.
        let mut fx = SoundFx::default();
        let models = BTreeMap::from([(1u16, "figure_human".to_string())]);
        let clips = idle_clips(1, 1, &[0.5]);
        run(
            &mut fx,
            &w,
            1,
            &BTreeMap::new(),
            &places,
            &models,
            &clips,
            &[],
            &[],
        );
        assert_eq!(fx.cues.len(), 0);
    }
    fn test_view(
        eye: [f32; 3],
        forward: [f32; 3],
        right: [f32; 3],
        up: [f32; 3],
    ) -> sf_render::std_camera::View {
        sf_render::std_camera::View {
            eye: sf_render::math::Vec3::from_array(eye),
            forward: sf_render::math::Vec3::from_array(forward),
            right: sf_render::math::Vec3::from_array(right),
            up: sf_render::math::Vec3::from_array(up),
            view_angles: Some((std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2)),
        }
    }

    /// SOUND-01-59: the frame's counts are the 2x2 blocks in reach and in view, 8 triangles each
    /// per slot the nine tiles name; a block outside the reach, behind the eye or outside the
    /// frustum does not count.
    #[test]
    fn the_frame_counts_are_the_blocks_in_reach_and_in_view() {
        let numbers = [0u8, 1, 2, 19];
        let mut entries = [[0u8; 14]; 256];
        entries[1][0] = 2; // landscape 2
        entries[2][0] = 3; // landscape 19
        let slots = sf_sound::ambience::TerrainSlots::new(&numbers, |t| entries[usize::from(t)]);
        let side = 64u16;
        // Looking straight down from far above the focus (44.8, 44.8): only the reach square
        // limits: even centres i, j with |i*1.4 - 44.8| <= 44.8, i.e. 0..=62 in twos, 32 x 32
        // blocks of 8 grass triangles.
        let down = test_view(
            [44.8, 44.8, 5000.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        );
        let all = visible_ambience_counts(
            side,
            &slots,
            &down,
            1280,
            720,
            (44.8, 44.8),
            |_, _| 0.0,
            |_, _| 1,
        );
        assert_eq!(all, vec![(2, 32 * 32 * 8)]);
        // Cells with x >= 32 are snow: blocks whose nine tiles include any of them name both
        // slots (i = 32: cells 31, 32, 33). Columns 2..=30 (15) are grass only, columns 32..=62
        // (16) snow only, and column 0 names both: the wrap puts its missing column -1 on cell 63
        // (`0x008A4AA0`'s grid mask). So each slot has 17 columns of 32 blocks.
        let half = visible_ambience_counts(
            side,
            &slots,
            &down,
            1280,
            720,
            (44.8, 44.8),
            |_, _| 0.0,
            |x, _| {
                if x >= 32 {
                    2
                } else {
                    1
                }
            },
        );
        assert_eq!(half, vec![(2, 17 * 32 * 8), (19, 17 * 32 * 8)]);
        // The horizontal view (eye at z 50, flat ground at 50, frustum tan 1 wide): grass only
        // behind the eye (columns 0..=6) is not counted. Grass from column 30 on is: 17 block
        // columns (centres 42..=86.8). The half width grows with depth (i*1.4 - 18.6): the rows
        // (even j, 0..=62) are 17, 19, ..., 31 for the first 8 columns, then all 32 for the last
        // 9: 192 + 288 = 480 blocks.
        let ahead = test_view(
            [20.0, 44.8, 50.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        );
        let behind = visible_ambience_counts(
            side,
            &slots,
            &ahead,
            1280,
            720,
            (44.8, 44.8),
            |_, _| 50.0,
            |x, _| {
                if x <= 6 {
                    1
                } else {
                    0
                }
            },
        );
        assert!(behind.is_empty(), "{behind:?}");
        let front = visible_ambience_counts(
            side,
            &slots,
            &ahead,
            1280,
            720,
            (44.8, 44.8),
            |_, _| 50.0,
            |x, _| {
                if x >= 30 {
                    1
                } else {
                    0
                }
            },
        );
        assert_eq!(front, vec![(2, 480 * 8)]);
        // Reach: the same grass with the focus moved so the far blocks leave the square.
        let short = visible_ambience_counts(
            side,
            &slots,
            &down,
            1280,
            720,
            (0.0, 0.0),
            |_, _| 0.0,
            |_, _| 1,
        );
        // Centres 0..=32 even (17 each way), 17 x 17 blocks.
        assert_eq!(short, vec![(2, 17 * 17 * 8)]);
    }
}
