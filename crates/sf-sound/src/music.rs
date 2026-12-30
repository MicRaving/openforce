// SPDX-License-Identifier: GPL-3.0-or-later
//! The music director: which track plays, and how one track hands over to the next.
//!
//! **Engine-faithful (read from the shipped scripts through `sf_audio::stream`):** the candidate
//! list and its priority order ([`StreamLibrary::select`]), the interrupt rule, the transition
//! lookup ([`StreamLibrary::find_transition`]), the fade / start / skip plan
//! ([`sf_audio::Transition::plan`]), the "look for the next transition 15 s before the end" clock,
//! the post-transition lock, the 2 s default gap, and **looping as a self-transition** (there is
//! no loop flag in the data).
//!
//! **Chosen here:** the director polls every [`Director::update`] rather than on the engine's
//! own timer; random choices come from a seeded [`SplitMix`] (the engine uses `random()`); a
//! `FadeTo` is timed from the incoming track's start (a `FadeFrom` from the outgoing track's
//! start, or from "now" for an interrupt); an interrupting transition with no `FadeFrom` hard-cuts
//! the old track when the new one starts; fades are linear.

use std::collections::BTreeMap;

use sf_audio::stream::{default_plan, start_plan, Pick, DEFAULT_GAP_MS};
use sf_audio::{MusicEvent, SelectionInput, StreamLibrary, StreamPlan};

use crate::mixer::VoiceId;

/// What the game tells the music director (`SndBuildTrackList`'s inputs, owned).
#[derive(Clone, Debug, PartialEq)]
pub struct MusicState {
    /// A game (map) is running; false means the main menu.
    pub game_running: bool,
    /// A Bink cutscene is playing.
    pub bink_running: bool,
    /// The avatar is dead.
    pub avatar_dead: bool,
    /// The music setting that enables the map's plain track.
    pub plain_music: bool,
    /// Time of day in `0..1`.
    pub platform_time: f32,
    /// The avatar's map.
    pub map: Option<String>,
    /// `(opener, loop)` ids of the region the avatar stands in.
    pub region: Option<(u32, u32)>,
    /// The combat track chosen by the game, when fighting.
    pub combat_track: Option<u32>,
    /// One-shot events, consumed by the next update.
    pub events: Vec<MusicEvent>,
}

impl Default for MusicState {
    /// The main menu: no game running.
    fn default() -> Self {
        Self {
            game_running: false,
            bink_running: false,
            avatar_dead: false,
            plain_music: true,
            platform_time: 0.5,
            map: None,
            region: None,
            combat_track: None,
            events: Vec::new(),
        }
    }
}

/// A seeded generator for the choices the engine makes with `random()`.
#[derive(Clone, Debug)]
pub struct SplitMix(pub u64);

impl Pick for SplitMix {
    fn pick(&mut self, len: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let len = len.max(1) as u64;
        (z % len) as usize
    }
}

/// A fade on the incoming track, timed from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedFade {
    /// Milliseconds after the track starts.
    pub delay_ms: i64,
    /// Duration in milliseconds.
    pub duration_ms: i64,
    /// Target envelope.
    pub to: f32,
}

/// A track start.
#[derive(Clone, Debug, PartialEq)]
pub struct StartSpec {
    /// Track id.
    pub track: u32,
    /// Milliseconds from now until the track begins.
    pub delay_ms: i64,
    /// Position in the file to begin at.
    pub skip_ms: i64,
    /// The track's own base volume.
    pub volume: f32,
    /// Starting fade envelope.
    pub initial_envelope: f32,
    /// Fades on the incoming track.
    pub fades: Vec<TimedFade>,
}

/// How the director reaches the mixer and the files.
pub trait MusicIo {
    /// The length of a track in milliseconds, loading it if needed. `None` when it cannot be read.
    fn track_length_ms(&mut self, track: u32, file: &str) -> Option<i64>;
    /// [`MusicIo::track_length_ms`] that may answer later: a loader that decodes on a thread of
    /// its own says [`TrackLoad::Pending`] and the director asks again on its next update,
    /// without choosing again (PERF-01-FIRST-61: the whole-track decode was 850 ms on the
    /// window thread). The default loads at once.
    fn track_load(&mut self, track: u32, file: &str) -> TrackLoad {
        match self.track_length_ms(track, file) {
            Some(length) => TrackLoad::Ready(length),
            None => TrackLoad::Failed,
        }
    }
    /// Start a track `delay_ms` from now, `skip_ms` into the file.
    fn start(&mut self, spec: &StartSpec) -> Option<VoiceId>;
    /// Fade a running track voice.
    fn fade(&mut self, voice: VoiceId, delay_ms: i64, duration_ms: i64, to: f32, stop: bool);
    /// Whether the voice is still alive.
    fn is_playing(&self, voice: VoiceId) -> bool;
}

#[derive(Clone, Debug)]
struct Current {
    track: u32,
    voice: VoiceId,
    /// Engine clock at which the file's position 0 was (or will be) reached.
    start_ms: i64,
    length_ms: i64,
}

/// A track's load as [`MusicIo::track_load`] answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackLoad {
    /// Loaded: its length in milliseconds.
    Ready(i64),
    /// Still decoding: ask again on the next update.
    Pending,
    /// Unreadable.
    Failed,
}

/// The director.
#[derive(Debug)]
pub struct Director {
    /// The pick a [`TrackLoad::Pending`] load waits for: `(track, interrupts)`.
    pending: Option<(u32, bool)>,
    library: StreamLibrary,
    state: MusicState,
    rng: SplitMix,
    current: Option<Current>,
    next_check_ms: i64,
    lock_until_ms: i64,
    idle_until_ms: Option<i64>,
    last_start: BTreeMap<String, i64>,
}

impl Director {
    /// A director over a track library, with a seed for its random choices.
    pub fn new(library: StreamLibrary, seed: u64) -> Self {
        Self {
            pending: None,
            library,
            state: MusicState::default(),
            rng: SplitMix(seed),
            current: None,
            next_check_ms: 0,
            lock_until_ms: 0,
            idle_until_ms: None,
            last_start: BTreeMap::new(),
        }
    }

    /// The library.
    pub fn library(&self) -> &StreamLibrary {
        &self.library
    }

    /// The state the director reads.
    pub fn state_mut(&mut self) -> &mut MusicState {
        &mut self.state
    }

    /// Tell the director where the avatar stands (`SndSetAvatarPosition`, called per frame
    /// by `CAppSound::Trigger` through `0x005BCEA0`, SOUND-01-28): the region state becomes
    /// the location region of the state's map containing the cell, with the +10-cell
    /// hysteresis while the region's own opener or loop plays
    /// ([`StreamLibrary::location_track`]). Outside every region the state has none, so the
    /// plain track is the candidate again.
    pub fn set_avatar_position(&mut self, x: i32, y: i32) {
        let current = self.current.as_ref().map(|c| c.track);
        self.state.region = self
            .state
            .map
            .as_deref()
            .and_then(|map| self.library.location_track(map, x, y, current));
    }

    /// The region the avatar stands in, as its `(OpenerId, LoopId)` pair.
    pub fn region(&self) -> Option<(u32, u32)> {
        self.state.region
    }

    /// The track playing (or about to), if any.
    pub fn current_track(&self) -> Option<u32> {
        self.current.as_ref().map(|c| c.track)
    }

    /// The voice of the current track.
    pub fn current_voice(&self) -> Option<VoiceId> {
        self.current.as_ref().map(|c| c.voice)
    }

    /// Advance to `now_ms` on the engine clock, starting and fading tracks through `io`.
    pub fn update(&mut self, now_ms: i64, io: &mut dyn MusicIo) {
        if let Some(c) = &self.current {
            if !io.is_playing(c.voice) {
                self.current = None;
                self.idle_until_ms = Some(now_ms.saturating_add(DEFAULT_GAP_MS));
            }
        }
        if now_ms < self.lock_until_ms {
            return;
        }
        if let Some(t) = self.idle_until_ms {
            if now_ms < t {
                return;
            }
            self.idle_until_ms = None;
        }
        let current_track = self.current.as_ref().map(|c| c.track);
        let last_start = current_track
            .and_then(|t| self.library.track(t))
            .and_then(|t| self.last_start.get(&t.track_type).copied());
        let (pick, pick_interrupts) = if let Some((track, interrupts)) = self.pending.take() {
            (Some(track), interrupts)
        } else {
            // Taken only by the look that uses them: a moment that falls while a piece is still
            // decoding waits for the next look instead of being lost (SOUND-01-53).
            let events = std::mem::take(&mut self.state.events);
            let input = SelectionInput {
                game_running: self.state.game_running,
                bink_running: self.state.bink_running,
                avatar_dead: self.state.avatar_dead,
                plain_music: self.state.plain_music,
                platform_time: self.state.platform_time,
                map: self.state.map.as_deref(),
                region: self.state.region,
                current_track,
                combat_track: self.state.combat_track,
                events: &events,
            };
            let selection = self
                .library
                .select(&input, now_ms, last_start, &mut self.rng);
            (selection.track, selection.interrupts)
        };
        let Some(next) = pick else {
            return;
        };
        let interrupt = match &self.current {
            None => false,
            Some(c) => {
                if pick_interrupts && next != c.track {
                    true
                } else if now_ms >= self.next_check_ms {
                    false
                } else {
                    return;
                }
            }
        };
        // The same track again is only wanted when the data loops it.
        if let Some(c) = &self.current {
            if c.track == next && !self.library.is_loop(next) {
                return;
            }
        }
        let Some((file, volume, type_name)) = self
            .library
            .track(next)
            .map(|t| (t.file.clone(), t.volume, t.track_type.clone()))
        else {
            return;
        };
        let length = match io.track_load(next, &file) {
            TrackLoad::Ready(length) => length,
            TrackLoad::Pending => {
                // Decoding on another thread: the same pick is asked again next update.
                self.pending = Some((next, pick_interrupts));
                return;
            }
            TrackLoad::Failed => {
                // Unreadable track: do not retry every update.
                self.lock_until_ms = now_ms.saturating_add(1_000);
                return;
            }
        };

        let (plan, outgoing_interrupt) = match self.current.clone() {
            None => (start_plan(now_ms, length, volume), false),
            Some(c) => {
                let position = now_ms.saturating_sub(c.start_ms);
                let found = self.library.find_transition(
                    Some(c.track),
                    next,
                    interrupt,
                    position,
                    &mut self.rng,
                );
                match found {
                    Some(tr) => (tr.plan(now_ms, c.start_ms, length, volume), tr.interrupt),
                    None if interrupt => (start_plan(now_ms, length, volume), true),
                    None => {
                        let remaining = c
                            .start_ms
                            .saturating_add(c.length_ms)
                            .saturating_sub(now_ms);
                        (default_plan(now_ms, remaining, length, volume), false)
                    }
                }
            }
        };
        self.apply(
            now_ms,
            next,
            &type_name,
            plan,
            length,
            outgoing_interrupt,
            io,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        now_ms: i64,
        next: u32,
        type_name: &str,
        plan: StreamPlan,
        length: i64,
        interrupt: bool,
        io: &mut dyn MusicIo,
    ) {
        let delay = plan.start_at_ms.max(0);
        let mut hard_cut = true;
        if let Some(c) = &self.current {
            for fade in plan.fades.iter().filter(|f| !f.on_next) {
                hard_cut = false;
                let base = if interrupt { now_ms } else { c.start_ms };
                let at = base
                    .saturating_add(fade.start_ms)
                    .saturating_sub(now_ms)
                    .max(0);
                let dur = fade.stop_ms.saturating_sub(fade.start_ms).max(0);
                io.fade(c.voice, at, dur, fade.volume, fade.stop_playback);
            }
            // An interrupt without a fade of its own cuts the old track as the new one begins; a
            // normal transition without one leaves the old track to finish.
            if hard_cut && interrupt {
                io.fade(c.voice, delay, 0, 0.0, true);
            }
        }
        let skip = plan.skip_to_ms.max(0);
        let incoming: Vec<TimedFade> = plan
            .fades
            .iter()
            .filter(|f| f.on_next)
            .map(|f| TimedFade {
                delay_ms: f
                    .start_ms
                    .saturating_sub(if interrupt { skip } else { 0 })
                    .max(0),
                duration_ms: f.stop_ms.saturating_sub(f.start_ms).max(0),
                to: f.volume,
            })
            .collect();
        let Some(voice) = io.start(&StartSpec {
            track: next,
            delay_ms: delay,
            skip_ms: skip,
            volume: plan.base_volume,
            initial_envelope: plan.initial_volume.unwrap_or(1.0),
            fades: incoming,
        }) else {
            self.lock_until_ms = now_ms.saturating_add(1_000);
            return;
        };
        let start_abs = now_ms.saturating_add(delay);
        self.current = Some(Current {
            track: next,
            voice,
            start_ms: start_abs.saturating_sub(skip),
            length_ms: length,
        });
        self.next_check_ms = plan.next_transition_ms;
        self.lock_until_ms = plan.lock_ms;
        self.last_start.insert(type_name.to_string(), start_abs);
    }
}
