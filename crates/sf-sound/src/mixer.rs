// SPDX-License-Identifier: GPL-3.0-or-later
//! The software mixer: a fixed-rate stereo `f32` bus fed by a bounded set of voices.
//!
//! Everything that changes the sound happens through `&mut self` calls ([`Mixer::play`],
//! [`Mixer::set_listener`], [`Mixer::refresh`], ...); [`Mixer::render`] only consumes that
//! state. Per-frame arithmetic is block-size independent (the gain smoother, the fades and the
//! resampler advance one frame at a time), so the same script of calls and the same total number
//! of rendered frames give the same bits however the frames are split into blocks.
//! No transcendental function is on the sample path (only `sqrt`, which is exact in IEEE).
//!
//! **Chosen, not engine-recovered:** the sample rate (default 44.1 kHz), linear-interpolation
//! resampling, the ~5 ms gain smoother and the 64-voice budget.
//!
//! **The engine's own voice pools** (`SOUND-01-30`, `SOUND-01-14`): a play of a 3-D sample takes
//! the first free entry of the 3-D pool and, when every entry is busy, ends the entry with the
//! smallest start time and reuses it - a loop is no exception (`0x00954F50`). The 2-D sample pool
//! never steals: a play into a full pool is dropped (`0x00954E40`). The 3-D pool's size is the
//! Sound page's `Channels` count (`0x005BEF70`: 1 -> 16, 2 -> 24, else 8), the 2-D pool's is the
//! Miles budget's half (`max_voices / 2`, 32 on the default 64). Streams have their own records
//! and are in neither pool.
//!
//! **The 3-D gate** (`0x00953F10`, `SOUND-01-31`): a 3-D sample farther from the listener than its
//! own `FallOffMax` is not played at all, and while a sound of the same key plays, a new play at a
//! farther distance replaces it while one at a nearer or equal distance is dropped.

use sf_audio::{CueSpatial, Listener, PositionalRule, Vec3};
use sf_core::error::{Error, ErrorKind, R};

use crate::clip::Clip;
use crate::output::SpeakerType;
use crate::spatial::{ear_gains, rule_for};

// The mixer's own numbers are `sf_config::audio` keys (round 47): the sample rate, the voice cap,
// the fade segments per voice and the gain smoother's time constant. Their defaults are the values
// this module shipped with (chosen, not engine-recovered, as the module doc says), and a
// `tuning.conf` may change them. [`Mixer::new`] keeps its 8000..=384000 rate and 1..=1024 voice
// bounds, so a hostile file is refused (or clamped by [`MixerConfig::default`]) rather than
// allocated.

use sf_config::{self as cfg, audio};

/// A mixer tuning value: the installed one, else its registry default.
fn tune(key: cfg::Key) -> f32 {
    cfg::f32(key)
}

/// Which volume control a voice sits under: the channel scale the engine bakes into a sample
/// object when it is created (`0x00958D20`, `0x00959030`, `0x00959D80`; `SOUND-01-32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    /// Sound effects and UI samples: the Sound page's `VolumeSFX` (`CSndMain+0x90`).
    Sfx,
    /// The world's ambience: a `DrwSound.lua` cue whose `Atmo` field is 1 (water, swamp, lava) and
    /// the environment collection's samples: `VolumeAtmo` (`+0x94`).
    Env,
    /// Speech samples (the dialog's lines, the unit voice lines): `VolumeSpeech` (`+0x8c`).
    Speech,
    /// Streamed music: the stream record's own four-factor chain (`SOUND-01-29`), whose
    /// `GlobalVolume` is `VolumeMusic`.
    Music,
}

/// A loaded sound's key: one entry per sample file the session plays. The engine's same-sound list
/// matches it by the sample's own word (`0x0095BEE0`, the word the 3-D upload binds the file
/// with); ours is the id the sound system interns for the resolved file (`SOUND-01-31`). While a
/// key's lock lasts, no play farther than the last one starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SoundKey(pub u64);

/// A handle to a playing voice. Ids are never reused, so a stale handle is simply not found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoiceId(pub u64);

/// How a voice is placed in the stereo field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// 2D: no attenuation, no pan (a stereo clip keeps its own image, a mono clip is centred).
    Flat,
    /// 3D: attenuation and pan from the listener; the clip is mixed down to mono first.
    World {
        /// World position of the source.
        position: Vec3,
        /// Attenuation rule (the cue's own endpoints, see [`crate::spatial`]).
        rule: PositionalRule,
    },
}

/// What to play.
#[derive(Clone, Debug)]
pub struct PlayRequest {
    /// The sound.
    pub clip: Clip,
    /// Wrap at the end instead of finishing.
    pub looping: bool,
    /// Which bus (the channel scale baked in at creation).
    pub bus: Bus,
    /// Placement.
    pub placement: Placement,
    /// Voice gain (a multiplier), before the channel scale and the master gain.
    pub volume: f32,
    /// Playback speed against the recording's own (`1.0` = as recorded): the slight pitch change
    /// of short repeating noises (ours, SOUND-01-48).
    pub pitch: f32,
    /// Stereo balance for a 2-D voice (`-1` left, `0` centre, `+1` right); ignored by a 3-D
    /// voice, whose pan comes from the listener. The engine's `AIL_set_sample_volume_pan`.
    pub pan: f32,
    /// Frames of silence before the voice starts, at the mixer rate.
    pub delay_frames: u64,
    /// Where in the clip to begin, in clip frames.
    pub skip_frames: u64,
    /// The fade envelope the voice starts at (`1.0` = unattenuated).
    pub envelope: f32,
    /// The loaded sound this play is of, for the same-sound lock (`0x00953F10`); `None` for a play
    /// the engine's list would not carry (generated sounds, ours' looping beds).
    pub sound_key: Option<SoundKey>,
    /// How long, in seconds, this play keeps farther plays of the same sound away: the cue's
    /// `Length`. With 0 it does so until the next frame.
    pub lock_seconds: f32,
}

impl PlayRequest {
    /// A one-shot 2D sound on the effects bus.
    pub fn flat(clip: Clip) -> Self {
        Self {
            clip,
            looping: false,
            bus: Bus::Sfx,
            placement: Placement::Flat,
            volume: 1.0,
            pitch: 1.0,
            pan: 0.0,
            delay_frames: 0,
            skip_frames: 0,
            envelope: 1.0,
            sound_key: None,
            lock_seconds: 0.0,
        }
    }

    /// A one-shot 3D sound on the effects bus.
    pub fn world(clip: Clip, position: Vec3, spatial: CueSpatial, standard_camera: bool) -> Self {
        Self {
            placement: Placement::World {
                position,
                rule: rule_for(spatial, standard_camera),
            },
            ..Self::flat(clip)
        }
    }

    /// The same request, looping.
    pub fn looped(mut self) -> Self {
        self.looping = true;
        self
    }

    /// A one-shot 2D sound balanced in the stereo field (`-1` left .. `+1` right).
    pub fn flat_panned(clip: Clip, pan: f32) -> Self {
        Self {
            pan,
            ..Self::flat(clip)
        }
    }

    /// The same request at a voice gain.
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// The same request of a known loaded sound (the same-sound lock).
    pub fn with_sound_key(mut self, key: SoundKey) -> Self {
        self.sound_key = Some(key);
        self
    }

    /// The same request, its lock lasting the cue's `Length`.
    pub fn with_lock_seconds(mut self, seconds: f32) -> Self {
        self.lock_seconds = seconds;
        self
    }
}

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// A stream record's volume chain (`0x00957FB0`'s apply, `SOUND-01-29`): the track's `Volume`, the
/// `2ndVolume` (the per-track fade schedule and the system's smooth step), the `BaseVolume` and the
/// `SpeechVolume` or `GlobalVolume`. Every apply is
/// `clamp01(Volume * 2ndVolume * BaseVolume * channel)`, always centred: a stream has no pan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamVolume {
    /// `+4`: the track's own volume (the transition plan's `base_volume`).
    pub volume: f32,
    /// `+8`: the second volume, moved by the system's smooth step.
    pub second: f32,
    /// `+0x98`: where the smooth step moves [`StreamVolume::second`].
    pub second_target: f32,
    /// `+0x14`: the track type's base volume.
    pub base: f32,
    /// `+0x18`: the streams' global volume, the Sound page's `VolumeMusic`.
    pub global: f32,
    /// `+0x1c`: the streams' speech volume, the Sound page's `VolumeSpeech`.
    pub speech: f32,
    /// `+0`: the record's speech flag: `true` takes [`StreamVolume::speech`] over `global`.
    pub speech_channel: bool,
}

impl Default for StreamVolume {
    fn default() -> Self {
        Self {
            volume: 1.0,
            second: 1.0,
            second_target: 1.0,
            base: 1.0,
            global: 1.0,
            speech: 1.0,
            speech_channel: false,
        }
    }
}

impl StreamVolume {
    /// The system's smooth step (`0x009559C0`): the music gain moves toward its target by 0.3 per
    /// second, never past it.
    pub const SMOOTH_PER_SECOND: f32 = 0.3;

    /// The channel factor: `SpeechVolume` for a speech stream, else `GlobalVolume` (`+0`).
    pub fn channel(&self) -> f32 {
        if self.speech_channel {
            self.speech
        } else {
            self.global
        }
    }

    /// The audible gain: `clamp01(volume * second * base * channel)` - the engine's apply.
    pub fn gain(&self) -> f32 {
        clamp01(self.volume * self.second * self.base * self.channel())
    }

    /// The same with an extra factor inside the clamped product (the voice's own envelope, which
    /// is the per-track fade schedule on the same second-volume field).
    pub fn gain_with(&self, extra: f32) -> f32 {
        clamp01(self.volume * extra * self.second * self.base * self.channel())
    }

    /// Move [`StreamVolume::second`] toward its target over `seconds` (`0.3` per second, never
    /// past the target).
    pub fn advance(&mut self, seconds: f32) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        let step = Self::SMOOTH_PER_SECOND * seconds;
        let target = sanitize_volume(self.second_target);
        if self.second < target {
            self.second = (self.second + step).min(target);
        } else if self.second > target {
            self.second = (self.second - step).max(target);
        }
    }

    /// [`StreamVolume::advance`] for one frame of a mixer at `rate` Hz.
    pub fn advance_frame(&mut self, rate: u32) {
        if rate > 0 {
            self.advance(1.0 / rate as f32);
        }
    }
}

/// A handle to a fed stream: the app pushes decoded frames, the mixer pulls them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FedStreamId(pub u64);

/// How many seconds of audio a fed stream's ring holds: enough for a few decoded chunks
/// (the movie feeds half-second ones), so a push rarely has to wait for the mixer.
const FED_STREAM_SECONDS: usize = 2;

/// A stream the app feeds (the cutscene's audio, video21): decoded frames pushed from the
/// movie's audio thread, rendered by the mixer's own callback - one mixer, one clock, one
/// device-loss path.
#[derive(Debug)]
struct FedStream {
    id: FedStreamId,
    /// Rate of the frames pushed (the decoder's); rendered frames are at the mixer's rate.
    source_rate: u32,
    /// Channel count of the frames pushed (1 or 2).
    channels: u16,
    /// Interleaved stereo frames at the mixer rate: a fixed ring of `capacity` frames, allocated
    /// once when the stream opens (the render never allocates).
    ring: Vec<f32>,
    /// The ring's read and write frame positions and how many frames it holds.
    read: usize,
    write: usize,
    len: usize,
    /// The ring's capacity in frames.
    capacity: usize,
    /// Source frames received (the resampler's input position).
    source_frames: u64,
    /// Frames emitted into the ring (the resampler's output position).
    emitted: u64,
    /// Frames taken out of the ring, rendered or skipped: the stream's played position.
    consumed: u64,
    /// The share of `consumed` that was skipped and never heard ([`Mixer::skip_fed_stream`]).
    skipped: u64,
    /// The previous source frame, for the interpolation.
    prev: (f32, f32),
    /// Frames rendered while the ring was empty (the feed fell behind).
    starved: u64,
    /// The app is done with it; the next render drops it.
    closed: bool,
    /// The mixer's rate: pushed frames are resampled to it.
    mixer_rate: u32,
}

impl FedStream {
    /// Take one source frame: resample from the previous one to it and push the result into the
    /// ring. Answers false, leaving the frame unconsumed, when the ring has no room for all of
    /// its output frames (the caller retries after the mixer pulled).
    fn feed(&mut self, frame: (f32, f32)) -> bool {
        let index = self.source_frames;
        if index == 0 {
            self.source_frames = 1;
            self.prev = frame;
            return true;
        }
        let step = f64::from(self.source_rate) / f64::from(self.mixer_rate);
        // What this frame would emit: output positions k with k*step < index.
        let mut k = self.emitted;
        while (k as f64) * step < index as f64 {
            k += 1;
        }
        let needed = usize::try_from(k - self.emitted).unwrap_or(usize::MAX);
        if self.len.saturating_add(needed) > self.capacity {
            return false;
        }
        while self.emitted < k {
            let pos = self.emitted as f64 * step;
            let frac = (pos - (index as f64 - 1.0)).clamp(0.0, 1.0) as f32;
            let l = self.prev.0 + (frame.0 - self.prev.0) * frac;
            let r = self.prev.1 + (frame.1 - self.prev.1) * frac;
            let w = self.write * 2;
            if let Some(slot) = self.ring.get_mut(w) {
                *slot = l;
            }
            if let Some(slot) = self.ring.get_mut(w + 1) {
                *slot = r;
            }
            self.write = (self.write + 1) % self.capacity;
            self.len += 1;
            self.emitted += 1;
        }
        self.source_frames = index + 1;
        self.prev = frame;
        true
    }

    /// Pop one stereo frame from the ring.
    fn pop(&mut self) -> Option<(f32, f32)> {
        if self.len == 0 {
            return None;
        }
        let at = self.read * 2;
        let l = self.ring.get(at).copied().unwrap_or(0.0);
        let r = self.ring.get(at + 1).copied().unwrap_or(0.0);
        self.read = (self.read + 1) % self.capacity;
        self.len -= 1;
        Some((l, r))
    }

    /// Seconds of the stream played: rendered frames over the mixer rate.
    fn position_seconds(&self) -> f64 {
        self.consumed as f64 / f64::from(self.mixer_rate.max(1))
    }
}

#[derive(Clone, Copy, Debug)]
struct FadeSeg {
    start: u64,
    end: u64,
    to: f32,
    stop: bool,
    from: Option<f32>,
}
#[derive(Debug)]
struct Voice {
    id: VoiceId,
    clip: Clip,
    /// Position in clip frames.
    pos: f64,
    /// Clip frames per output frame.
    step: f64,
    looping: bool,
    bus: Bus,
    placement: Placement,
    volume: f32,
    pan: f32,
    /// The channel scale baked in at creation (`CSndSample`'s `+0x24`): the bus option's value at
    /// that moment, so a later option change does not reach this voice (`SOUND-01-32`).
    channel: f32,
    start_frame: u64,
    /// Smoothed and target ear gains.
    cur: (f32, f32),
    target: (f32, f32),
    env: f32,
    fades: Vec<FadeSeg>,
    finished: bool,
}

/// One entry of the same-sound list (`0x00957100`: the distance of the last play let through, the
/// seconds it still counts, the sound).
#[derive(Clone, Copy, Debug)]
struct SoundLock {
    key: SoundKey,
    distance: f32,
    left: f32,
}

/// Mixer settings.
#[derive(Clone, Copy, Debug)]
pub struct MixerConfig {
    /// Output rate in Hz.
    pub sample_rate: u32,
    /// Most simultaneous voices.
    pub max_voices: usize,
}

impl Default for MixerConfig {
    fn default() -> Self {
        Self {
            // The mixer refuses a rate outside 8000..=384000 Hz and a cap outside 1..=1024 voices;
            // a tuning file's out-of-range value is clamped here instead of failing the sound
            // system.
            sample_rate: cfg::u32(audio::SAMPLE_RATE).clamp(8_000, 384_000),
            max_voices: cfg::usize(audio::MAX_VOICES).clamp(1, 1024),
        }
    }
}

/// The mixer.
/// How the voices went (PERF-01-FIRST-61): the proof of a sound cut off by the voice caps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceStats {
    /// Voices started.
    pub started: u32,
    /// 3D voices ended to make room in the 3-D pool (`0x00954F50`: the oldest play, loops
    /// included) or under the `Channels` cap.
    pub stolen_world: u32,
    /// Voices stopped to make room under the total voice budget.
    pub stolen_cap: u32,
    /// Requests refused because nothing could be taken.
    pub refused: u32,
    /// Plays dropped because the 2-D pool was full (`0x00954E40`: it never ends a playing 2-D
    /// voice - the engine's `All Channels full!`).
    pub dropped_flat: u32,
    /// Plays dropped because the same sound was just played nearer and its lock still lasts
    /// (`0x00953F10`).
    pub suppressed: u32,
    /// 3-D plays not started because they were beyond their own fall-off distance (silent).
    pub inaudible: u32,
}

#[derive(Debug)]
pub struct Mixer {
    rate: u32,
    max_voices: usize,
    /// The 2-D sample pool's size (the Miles budget's half, `0x00954930`); a play into a full
    /// pool is dropped, never stolen from.
    flat_cap: usize,
    /// The 3-D sample pool's size: the Sound page's `Channels` count (`0x005BEF70`); every entry
    /// busy means the oldest play is ended and its slot reused, loops included.
    world_cap: Option<usize>,
    /// The `SpeakerType` row's output layout (the device distributes the stereo pair with it).
    layout: SpeakerType,
    smooth: f32,
    voices: Vec<Voice>,
    /// The same-sound list, one entry per sound.
    locks: Vec<SoundLock>,
    next_id: u64,
    stats: VoiceStats,
    clock: u64,
    listener: Option<Listener>,
    master: f32,
    /// The option values a sample bakes in at creation (`CSndMain+0x90`, `+0x94`, `+0x8c`).
    sfx: f32,
    env: f32,
    speech: f32,
    /// The stream records' shared chain: the four-factor product and its 0.3/s smooth step.
    stream: StreamVolume,
    /// The streams the app feeds (the cutscene's audio): in neither sample pool.
    fed: Vec<FedStream>,
    next_fed: u64,
}

fn sanitize_volume(v: f32) -> f32 {
    if v.is_finite() {
        v.max(0.0)
    } else {
        0.0
    }
}

/// How far `position` lies from the listener's ear (`0x00953F10`'s distance).
fn distance_to(listener: &Listener, position: Vec3) -> f32 {
    let (dx, dy, dz) = (
        position.x - listener.position.x,
        position.y - listener.position.y,
        position.z - listener.position.z,
    );
    (dx * dx + dy * dy + dz * dz).sqrt()
}

impl Mixer {
    /// A mixer with no voices.
    pub fn new(config: MixerConfig) -> R<Self> {
        if config.sample_rate < 8_000 || config.sample_rate > 384_000 {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "mixer: sample rate {} is outside 8000..=384000",
                config.sample_rate
            )));
        }
        if config.max_voices == 0 || config.max_voices > 1024 {
            return Err(
                Error::new(ErrorKind::Schema).context("mixer: max_voices is outside 1..=1024")
            );
        }
        Ok(Self {
            rate: config.sample_rate,
            max_voices: config.max_voices,
            // The Miles budget's halves (`SOUND-01-30`): `budget/2` 2-D handles, the 3-D half
            // capped by `Channels` once the options arrive.
            flat_cap: config.max_voices / 2,
            world_cap: None,
            layout: SpeakerType::TwoSpeakers,
            smooth: 1.0 / (tune(audio::SMOOTH_SECONDS).max(1e-6) * config.sample_rate as f32),
            voices: Vec::new(),
            locks: Vec::new(),
            next_id: 1,
            stats: VoiceStats::default(),
            clock: 0,
            listener: None,
            master: 1.0,
            sfx: 1.0,
            env: 1.0,
            speech: 1.0,
            stream: StreamVolume::default(),
            fed: Vec::new(),
            next_fed: 1,
        })
    }

    /// Cap the simultaneously playing 3D (`Placement::World`) voices (`Channels` in the Sound
    /// options; the engine's `0x00954930` allocates exactly this many 3D handles). `None` clears
    /// the cap.
    pub fn set_world_voice_cap(&mut self, cap: Option<usize>) {
        self.world_cap = cap.map(|c| c.max(1));
    }

    /// The 3D voice cap in force.
    pub fn world_voice_cap(&self) -> Option<usize> {
        self.world_cap
    }

    /// The 2-D sample pool's size (the Miles budget's half; `0x00954930`). A play into a full pool
    /// is dropped, never stolen from (`0x00954E40`).
    pub fn set_flat_voice_cap(&mut self, cap: usize) {
        self.flat_cap = cap;
    }

    /// The 2-D sample pool's size.
    pub fn flat_voice_cap(&self) -> usize {
        self.flat_cap
    }

    /// The 3-D and 2-D sample pools' occupancy (music streams are in neither).
    pub fn pool_counts(&self) -> (usize, usize) {
        let world = self
            .voices
            .iter()
            .filter(|v| matches!(v.placement, Placement::World { .. }))
            .count();
        let flat = self
            .voices
            .iter()
            .filter(|v| matches!(v.placement, Placement::Flat) && v.bus != Bus::Music)
            .count();
        (world, flat)
    }

    /// Tell the mixer which output layout (`SpeakerType`) the device should distribute the stereo
    /// pair over.
    pub fn set_output_layout(&mut self, layout: SpeakerType) {
        self.layout = layout;
    }

    /// The output layout in force.
    pub fn output_layout(&self) -> SpeakerType {
        self.layout
    }

    /// The mixing rate.
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// Frames rendered so far.
    pub fn clock(&self) -> u64 {
        self.clock
    }

    /// Voices alive (including ones waiting out a start delay).
    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// Whether a voice is still alive.
    pub fn is_playing(&self, id: VoiceId) -> bool {
        self.voices.iter().any(|v| v.id == id && !v.finished)
    }

    /// A frame of `seconds` has passed: the same-sound locks run down by it and those at an end go
    /// (`0x009556D0`), so a cue without a `Length` holds its lock for one frame.
    pub fn pass_locks(&mut self, seconds: f32) {
        self.locks.retain_mut(|lock| {
            lock.left -= seconds;
            lock.left > 0.0
        });
    }

    /// Convert milliseconds to mixer frames.
    pub fn ms_to_frames(&self, ms: i64) -> u64 {
        let ms = u64::try_from(ms).unwrap_or(0);
        ms.saturating_mul(u64::from(self.rate)) / 1000
    }

    /// The voice counters so far.
    pub fn voice_stats(&self) -> VoiceStats {
        self.stats
    }

    /// Start a voice.
    ///
    /// A 3-D (`Placement::World`) play passes the engine's gate first (`0x00953F10`,
    /// `SOUND-01-31`): farther from the listener than its own `FallOffMax` it is not played at all;
    /// and while the lock of the same [`SoundKey`] lasts (its `lock_seconds`, run down by
    /// [`Mixer::pass_locks`]), a farther play is dropped and a nearer or equal one starts and takes
    /// the lock over. The voices already playing go on. Before a listener is placed (the first
    /// frame) neither arm applies.
    ///
    /// Then the engine's pools (`SOUND-01-30`): a 3-D play takes the first free entry and, with
    /// every entry busy, ends the one with the smallest start time (the oldest play, loops
    /// included) and reuses its slot; a 2-D sample play into a full pool is dropped (`Err(Limit)`,
    /// the engine's `All Channels full!`). Streams are in neither pool. The total voice budget is
    /// the last safety: a non-looping non-music voice is stolen for room, else the play is refused.
    pub fn play(&mut self, request: PlayRequest) -> R<VoiceId> {
        let world = matches!(request.placement, Placement::World { .. });
        let distance = match (&request.placement, self.listener.as_ref()) {
            (Placement::World { position, .. }, Some(listener)) => {
                Some(distance_to(listener, *position))
            }
            _ => None,
        };
        // The gate's first arm: a sample farther than its own far distance is not played at all.
        // The sentinel id is never a live voice.
        if let (Placement::World { rule, .. }, Some(d)) = (&request.placement, distance) {
            if rule.max_distance > 0.0 && d > rule.max_distance {
                self.stats.inaudible += 1;
                return Ok(VoiceId(u64::MAX));
            }
        }
        // The gate's second arm: the same sound's lock.
        if let (Some(d), Some(key)) = (distance, request.sound_key) {
            if let Some(index) = self.locks.iter().position(|l| l.key == key) {
                let held = self.locks.get(index).map_or(d, |l| l.distance);
                if d - held > f32::EPSILON {
                    self.stats.suppressed += 1;
                    return Ok(VoiceId(u64::MAX));
                }
                self.locks.remove(index);
            }
            self.locks.push(SoundLock {
                key,
                distance: d,
                left: request.lock_seconds,
            });
        }
        if world {
            if let Some(cap) = self.world_cap {
                let (playing, _) = self.pool_counts();
                if playing >= cap {
                    // The entry with the smallest start time (the oldest play) ends and its slot
                    // is reused - there is no loop exemption (`0x00954F50`).
                    let victim = self
                        .voices
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| matches!(v.placement, Placement::World { .. }))
                        .min_by_key(|(_, v)| v.start_frame)
                        .map(|(index, _)| index);
                    match victim {
                        Some(index) => {
                            self.voices.remove(index);
                            self.stats.stolen_world += 1;
                        }
                        None => {
                            self.stats.refused += 1;
                            return Err(Error::new(ErrorKind::Limit)
                                .context("mixer: the 3D pool is empty but full"));
                        }
                    }
                }
            }
        } else if request.bus != Bus::Music {
            // The 2-D sample pool never ends a playing voice (`0x00954E40`): a full pool drops
            // the play.
            let flat = self.pool_counts().1;
            if flat >= self.flat_cap {
                self.stats.refused += 1;
                self.stats.dropped_flat += 1;
                return Err(Error::new(ErrorKind::Limit)
                    .context(format!("mixer: all {} 2D channels are full", self.flat_cap)));
            }
        }
        if self.voices.len() >= self.max_voices {
            let victim = self
                .voices
                .iter()
                .position(|v| !v.looping && v.bus != Bus::Music);
            match victim {
                Some(index) => {
                    self.voices.remove(index);
                    self.stats.stolen_cap += 1;
                }
                None => {
                    self.stats.refused += 1;
                    return Err(Error::new(ErrorKind::Limit).context(format!(
                        "mixer: {} voices playing and none can be stolen",
                        self.max_voices
                    )));
                }
            }
        }
        let id = VoiceId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.stats.started += 1;
        let pitch = if request.pitch.is_finite() {
            f64::from(request.pitch.clamp(0.5, 2.0))
        } else {
            1.0
        };
        let step = f64::from(request.clip.rate()) / f64::from(self.rate) * pitch;
        let frames = request.clip.frames();
        let mut pos = request.skip_frames as f64;
        if frames > 0 && pos >= frames as f64 {
            pos = if request.looping {
                pos % frames as f64
            } else {
                frames as f64
            };
        }
        let mut voice = Voice {
            id,
            clip: request.clip,
            pos,
            step,
            looping: request.looping,
            bus: request.bus,
            placement: request.placement,
            volume: sanitize_volume(request.volume),
            pan: if request.pan.is_finite() {
                request.pan.clamp(-1.0, 1.0)
            } else {
                0.0
            },
            // The channel scale is baked in now: a later option change does not reach this voice
            // (`SOUND-01-32`).
            channel: self.channel_scale(request.bus),
            start_frame: self.clock.saturating_add(request.delay_frames),
            cur: (0.0, 0.0),
            target: (0.0, 0.0),
            env: sanitize_volume(request.envelope),
            fades: Vec::new(),
            finished: frames == 0,
        };
        voice.target = self.target_for(&voice);
        voice.cur = voice.target;
        self.voices.push(voice);
        Ok(id)
    }

    /// The scale a new sample of `bus` bakes in (`CSndMain+0x90`/`+0x94`/`+0x8c`); a stream
    /// carries its own chain, so its channel is 1.
    fn channel_scale(&self, bus: Bus) -> f32 {
        match bus {
            Bus::Sfx => self.sfx,
            Bus::Env => self.env,
            Bus::Speech => self.speech,
            Bus::Music => 1.0,
        }
    }

    /// A voice's bus (the channel it was created with), for the tests and the probe.
    pub fn voice_bus(&self, id: VoiceId) -> Option<Bus> {
        self.voices.iter().find(|v| v.id == id).map(|v| v.bus)
    }

    /// A voice's baked channel scale (`CSndSample`'s `+0x24`), for the tests and the probe.
    pub fn voice_channel(&self, id: VoiceId) -> Option<f32> {
        self.voices.iter().find(|v| v.id == id).map(|v| v.channel)
    }

    /// Stop a voice now. Unknown ids are ignored.
    pub fn stop(&mut self, id: VoiceId) {
        self.voices.retain(|v| v.id != id);
    }

    /// Stop every voice on a bus.
    pub fn stop_bus(&mut self, bus: Bus) {
        self.voices.retain(|v| v.bus != bus);
    }

    /// Stop the one-shot samples, keeping the looping voices and the music (audio20): after the
    /// output was silent for a while every cue queued meanwhile would otherwise start at the same
    /// moment when it comes back. The looping voices (music, ambience) and their positions are
    /// kept.
    pub fn stop_one_shots(&mut self) {
        self.voices.retain(|v| v.looping || v.bus == Bus::Music);
    }

    /// Schedule a linear fade of a voice's envelope to `to`, starting `delay_frames` from the
    /// mixer's current frame and lasting `duration_frames`. The envelope's value when the fade
    /// starts is its start point. With `stop` the voice ends when the fade does. When the voice
    /// already holds `audio.max_fades_per_voice` segments the oldest is dropped.
    pub fn fade(
        &mut self,
        id: VoiceId,
        delay_frames: u64,
        duration_frames: u64,
        to: f32,
        stop: bool,
    ) {
        let start = self.clock.saturating_add(delay_frames);
        let max_fades = cfg::usize(audio::MAX_FADES_PER_VOICE).max(1);
        let seg = FadeSeg {
            start,
            end: start.saturating_add(duration_frames),
            to: sanitize_volume(to),
            stop,
            from: None,
        };
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            if v.fades.len() >= max_fades {
                v.fades.remove(0);
            }
            v.fades.push(seg);
        }
    }

    /// Move a world voice. A flat voice is unaffected.
    pub fn set_position(&mut self, id: VoiceId, position: Vec3) {
        if !position.is_finite() {
            return;
        }
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            if let Placement::World { rule, .. } = v.placement {
                v.placement = Placement::World { position, rule };
            }
        }
        self.refresh();
    }

    /// Set a voice's own gain.
    pub fn set_voice_volume(&mut self, id: VoiceId, volume: f32) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.volume = sanitize_volume(volume);
        }
        self.refresh();
    }

    /// Place the listener.
    pub fn set_listener(&mut self, listener: Listener) {
        self.listener = Some(listener);
        self.refresh();
    }

    /// Master gain.
    pub fn set_master_volume(&mut self, v: f32) {
        self.master = sanitize_volume(v);
        self.refresh();
    }

    /// The master gain.
    pub fn master_volume(&self) -> f32 {
        self.master
    }

    /// A bus's creation scale: a new sample bakes it in (`CSndMain+0x90`/`+0x94`/`+0x8c`), so a
    /// later call does not move a voice already built. The streams' `GlobalVolume` (`VolumeMusic`)
    /// and `SpeechVolume` are live by the engine's own apply (`0x00955270` re-applies them to every
    /// live stream).
    pub fn set_bus_volume(&mut self, bus: Bus, v: f32) {
        let v = sanitize_volume(v);
        match bus {
            Bus::Sfx => self.sfx = v,
            Bus::Env => self.env = v,
            Bus::Speech => {
                self.speech = v;
                self.stream.speech = v;
            }
            Bus::Music => self.stream.global = v,
        }
        self.refresh();
    }

    /// The stream record's shared volume chain (the four factors and the smooth step).
    pub fn stream_volume(&self) -> StreamVolume {
        self.stream
    }

    /// Where the stream chain's smooth step moves its 2nd volume (`CSndMain+0x98`). The engine's
    /// writer is not decoded (`SOUND-01-35`); the record and its 0.3/s step are here and tested.
    pub fn set_stream_second_target(&mut self, target: f32) {
        self.stream.second_target = sanitize_volume(target);
        self.refresh();
    }

    /// The stream chain's audible gain now (`clamp01(volume * second * base * channel)`).
    pub fn stream_gain(&self) -> f32 {
        self.stream.gain()
    }

    /// The movie stream's gain: the streams' `GlobalVolume` factor (the Sound page's
    /// `VolumeMusic`) and the master gain. Which factor is OURS: the engine's bink volume is the
    /// video controller's own field (`0x007D8120` sets it, 0.5 at creation), not part of
    /// `CSndMain`'s stream chain - `0x00955270` never touches it - and the writer of that field is
    /// not decoded. The music's duck (`2ndVolume`) intentionally does not reach it: the movie is
    /// not the music being ducked under itself.
    pub fn movie_gain(&self) -> f32 {
        clamp01(self.stream.global * self.master)
    }

    /// Open a stream the app feeds (the cutscene's audio, video21): interleaved decoded frames
    /// are pushed from the movie's own thread and rendered by the mixer's callback, so the movie
    /// shares the game's mixer, clock and device-loss path. `source_rate` and `channels` (1 or 2)
    /// describe what will be pushed; it is resampled to the mixer's rate as it is fed.
    pub fn open_fed_stream(&mut self, source_rate: u32, channels: u16) -> R<FedStreamId> {
        if !(8_000..=384_000).contains(&source_rate) {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "fed stream: rate {source_rate} is outside 8000..=384000"
            )));
        }
        if channels == 0 || channels > 2 {
            return Err(Error::new(ErrorKind::Schema)
                .context(format!("fed stream: {channels} channels is outside 1..=2")));
        }
        let id = FedStreamId(self.next_fed);
        self.next_fed = self.next_fed.wrapping_add(1);
        let capacity = FED_STREAM_SECONDS * self.rate as usize;
        self.fed.push(FedStream {
            id,
            source_rate,
            channels,
            ring: vec![0.0; capacity * 2],
            read: 0,
            write: 0,
            len: 0,
            capacity,
            source_frames: 0,
            emitted: 0,
            consumed: 0,
            skipped: 0,
            prev: (0.0, 0.0),
            starved: 0,
            closed: false,
            mixer_rate: self.rate,
        });
        Ok(id)
    }

    /// Push interleaved frames into a fed stream; answers how many source frames were taken.
    /// A short count means the ring is full (the mixer has not pulled them yet): push the rest
    /// later. An unknown or closed stream takes nothing.
    pub fn push_fed_stream(&mut self, id: FedStreamId, samples: &[f32]) -> usize {
        let Some(stream) = self.fed.iter_mut().find(|s| s.id == id && !s.closed) else {
            return 0;
        };
        let channels = usize::from(stream.channels.max(1));
        let mut taken = 0;
        for frame in samples.chunks_exact(channels) {
            let first = frame.first().copied().unwrap_or(0.0);
            let (l, r) = if channels == 1 {
                (first, first)
            } else {
                (first, frame.get(1).copied().unwrap_or(first))
            };
            if !stream.feed((l, r)) {
                break;
            }
            taken += 1;
        }
        taken
    }

    /// A fed stream's played position in mixer frames (what the mixer has rendered), or `None`
    /// for an unknown or closed stream. The picture clock reads it (video21).
    pub fn fed_stream_frames(&self, id: FedStreamId) -> Option<u64> {
        self.fed
            .iter()
            .find(|s| s.id == id && !s.closed)
            .map(|s| s.consumed)
    }

    /// A fed stream's played position in seconds ([`Mixer::fed_stream_frames`] over the rate).
    pub fn fed_stream_seconds(&self, id: FedStreamId) -> Option<f64> {
        self.fed
            .iter()
            .find(|s| s.id == id && !s.closed)
            .map(FedStream::position_seconds)
    }

    /// A fed stream's produced position in mixer frames: every frame pushed so far (played or
    /// still in the ring). A drain waits until [`Mixer::fed_stream_frames`] reaches it.
    pub fn fed_stream_emitted(&self, id: FedStreamId) -> Option<u64> {
        self.fed
            .iter()
            .find(|s| s.id == id && !s.closed)
            .map(|s| s.emitted)
    }

    /// Move a fed stream forward to `position` (mixer frames): the queued frames before it are
    /// dropped unheard and count as played. Never back, and no further than what is queued; the
    /// answer is the position the stream stands at then.
    pub fn skip_fed_stream(&mut self, id: FedStreamId, position: u64) -> Option<u64> {
        let stream = self.fed.iter_mut().find(|s| s.id == id && !s.closed)?;
        let wanted = position.saturating_sub(stream.consumed);
        let drop = usize::try_from(wanted)
            .unwrap_or(usize::MAX)
            .min(stream.len);
        stream.read = (stream.read + drop) % stream.capacity.max(1);
        stream.len -= drop;
        stream.consumed += drop as u64;
        stream.skipped += drop as u64;
        Some(stream.consumed)
    }

    /// How many frames of a fed stream the mix has rendered (its position less what was skipped):
    /// 0 until the device pulls it.
    pub fn fed_stream_heard(&self, id: FedStreamId) -> Option<u64> {
        self.fed
            .iter()
            .find(|s| s.id == id && !s.closed)
            .map(|s| s.consumed - s.skipped)
    }

    /// How many rendered frames a fed stream went without data (it played silence).
    pub fn fed_stream_starved(&self, id: FedStreamId) -> Option<u64> {
        self.fed
            .iter()
            .find(|s| s.id == id && !s.closed)
            .map(|s| s.starved)
    }

    /// Mark a fed stream done; the next render drops it.
    pub fn close_fed_stream(&mut self, id: FedStreamId) {
        if let Some(stream) = self.fed.iter_mut().find(|s| s.id == id) {
            stream.closed = true;
        }
    }

    /// Fed streams open (for the tests and the probe).
    pub fn fed_stream_count(&self) -> usize {
        self.fed.iter().filter(|s| !s.closed).count()
    }

    fn target_for(&self, voice: &Voice) -> (f32, f32) {
        // A stream's gain is the record's own four-factor product (`SOUND-01-29`); every other
        // voice carries the channel scale baked in when it was created.
        let base = if voice.bus == Bus::Music {
            self.stream.gain_with(voice.volume) * self.master
        } else {
            voice.volume * voice.channel * self.master
        };
        match voice.placement {
            Placement::Flat => {
                // A stream is always centred (`AIL_set_stream_volume_pan(handle, gain, 0.5)`).
                let pan = if voice.bus == Bus::Music {
                    0.0
                } else {
                    voice.pan
                };
                crate::spatial::balance_gains(base, pan)
            }
            Placement::World { position, rule } => match &self.listener {
                Some(listener) => {
                    let (l, r) = ear_gains(listener, position, &rule);
                    (l * base, r * base)
                }
                // No listener yet: heard at the listener's origin, centred.
                None => {
                    let (l, r) = crate::spatial::pan_gains(rule.volume, 0.0);
                    (l * base, r * base)
                }
            },
        }
    }

    /// Recompute every voice's target gains from the listener, positions and bus gains. The
    /// smoother then moves the audible gain there over a few milliseconds.
    pub fn refresh(&mut self) {
        let targets: Vec<(f32, f32)> = self.voices.iter().map(|v| self.target_for(v)).collect();
        for (v, t) in self.voices.iter_mut().zip(targets) {
            v.target = t;
        }
    }

    /// Render `out.len() / 2` stereo frames (interleaved L, R) of `f32`, overwriting `out`. A
    /// trailing odd sample is zeroed. Output is clamped to `[-1, 1]`.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / 2;
        let clock = self.clock;
        let smooth = self.smooth;
        // The stream chain's smooth step is the system's own (`0x009559C0`), one step per frame
        // so the value is the same however the frames are split into blocks.
        for _ in 0..frames {
            self.stream.advance_frame(self.rate);
        }
        for voice in &mut self.voices {
            mix_voice(voice, clock, out, frames, smooth);
        }
        // The fed streams (the cutscene's audio): always centred, at the movie's gain. They are
        // in neither sample pool and never steal a voice.
        let movie = self.movie_gain();
        for stream in &mut self.fed {
            if stream.closed {
                continue;
            }
            for i in 0..frames {
                let Some((l, r)) = stream.pop() else {
                    stream.starved += 1;
                    break;
                };
                let o = i * 2;
                if let Some(slot) = out.get_mut(o) {
                    *slot += l * movie;
                }
                if let Some(slot) = out.get_mut(o + 1) {
                    *slot += r * movie;
                }
                stream.consumed += 1;
            }
        }
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        self.clock = self.clock.saturating_add(frames as u64);
        self.voices.retain(|v| !v.finished);
        self.fed.retain(|s| !s.closed);
    }

    /// Render to interleaved `i16` through a caller-provided scratch buffer of `f32`.
    pub fn render_i16(&mut self, scratch: &mut Vec<f32>, out: &mut [i16]) {
        scratch.clear();
        scratch.resize(out.len(), 0.0);
        self.render(scratch);
        for (o, s) in out.iter_mut().zip(scratch.iter()) {
            *o = (s * 32_767.0).round() as i16;
        }
    }
}

fn mix_voice(v: &mut Voice, clock: u64, out: &mut [f32], frames: usize, smooth: f32) {
    if v.finished {
        return;
    }
    let total = v.clip.frames();
    let mono_down = matches!(v.placement, Placement::World { .. });
    for i in 0..frames {
        let now = clock.saturating_add(i as u64);
        if now < v.start_frame {
            continue;
        }
        // Envelope.
        if !v.fades.is_empty() {
            let mut env = v.env;
            let mut stop = false;
            v.fades.retain_mut(|seg| {
                if now < seg.start {
                    return true;
                }
                let from = *seg.from.get_or_insert(env);
                if now >= seg.end {
                    env = seg.to;
                    stop |= seg.stop;
                    return false;
                }
                let span = (seg.end - seg.start) as f32;
                let t = (now - seg.start) as f32 / span;
                env = from + (seg.to - from) * t;
                true
            });
            v.env = env;
            if stop {
                v.finished = true;
                return;
            }
        }
        // Gain smoothing.
        v.cur.0 += (v.target.0 - v.cur.0) * smooth;
        v.cur.1 += (v.target.1 - v.cur.1) * smooth;
        // Sample (linear interpolation).
        let idx = v.pos as usize;
        let frac = (v.pos - idx as f64) as f32;
        let next = if idx + 1 >= total {
            if v.looping {
                0
            } else {
                idx
            }
        } else {
            idx + 1
        };
        let (a_l, a_r) = v.clip.frame(idx);
        let (b_l, b_r) = v.clip.frame(next);
        let mut l = a_l + (b_l - a_l) * frac;
        let mut r = a_r + (b_r - a_r) * frac;
        if mono_down {
            let m = (l + r) * 0.5;
            l = m;
            r = m;
        }
        let o = i * 2;
        if let Some(slot) = out.get_mut(o) {
            *slot += l * v.cur.0 * v.env;
        }
        if let Some(slot) = out.get_mut(o + 1) {
            *slot += r * v.cur.1 * v.env;
        }
        v.pos += v.step;
        if v.pos >= total as f64 {
            if v.looping && total > 0 {
                v.pos %= total as f64;
            } else {
                v.finished = true;
                return;
            }
        }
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

    /// A fresh 2-D sample starts at volume 1.0 and centre, a fresh 3-D one at the cue's own pair
    /// (`0x00952CA0`/`0x00952CF0`: volume 1.0, pan 0.5; near 1.0, far 100.0) - the constructors'
    /// values; a cue's own `FallOffMin`/`FallOffMax` replace the 3-D pair before it plays
    /// (`SOUND-01-23`).
    #[test]
    fn a_fresh_sample_starts_at_the_engines_defaults() {
        let clip = square(8_000, 8, 1_000);
        let flat = PlayRequest::flat(clip.clone());
        assert_eq!((flat.volume, flat.pan), (1.0, 0.0));
        assert!(matches!(flat.placement, Placement::Flat));
        // The engine's centre is pan 0.5 on its 0..1 scale; ours is 0.0 on -1..+1.
        let panned = PlayRequest::flat_panned(clip.clone(), 0.25);
        assert_eq!(panned.pan, 0.25);
        // A 3-D request carries the cue's pair, not the constructor's 1/100.
        let cue = CueSpatial::new(0.8, 15.0, 100.0).unwrap();
        let world = PlayRequest::world(clip, Vec3::new(0.0, 0.0, 1.0), cue, false);
        match world.placement {
            Placement::World { rule, .. } => {
                assert_eq!((rule.ref_distance, rule.max_distance), (15.0, 100.0));
                assert_eq!(rule.volume, 0.8);
            }
            Placement::Flat => panic!("a world request is 3-D"),
        }
    }

    fn square(rate: u32, frames: usize, level: i16) -> Clip {
        Clip::new(rate, 1, vec![level; frames]).unwrap()
    }

    fn mixer() -> Mixer {
        Mixer::new(MixerConfig::default()).unwrap()
    }

    #[test]
    fn a_one_shot_plays_then_is_reaped() {
        let mut m = mixer();
        let id = m
            .play(PlayRequest::flat(square(44_100, 100, 16_384)))
            .unwrap();
        let mut out = vec![0.0f32; 2 * 60];
        m.render(&mut out);
        assert!(m.is_playing(id));
        assert!((out[0] - 0.5).abs() < 1e-6 && (out[1] - 0.5).abs() < 1e-6);
        m.render(&mut out);
        assert!(!m.is_playing(id));
        assert_eq!(out[2 * 39], 0.5);
        assert_eq!(out[2 * 41], 0.0);
        assert_eq!(m.voice_count(), 0);
    }

    #[test]
    fn a_resume_drops_the_stale_one_shots_and_keeps_the_loops() {
        // audio20: a 40 s silence queues every cue of the last seconds; on resume only the looping
        // voices (music, ambience) may start, in the position they were in.
        let mut m = mixer();
        let shot = m
            .play(PlayRequest::flat(square(44_100, 100, 16_384)))
            .unwrap();
        let looped = m
            .play(PlayRequest::flat(square(44_100, 100, 8_192)).looped())
            .unwrap();
        let mut ambience = PlayRequest::flat(square(44_100, 100, 8_192)).looped();
        ambience.bus = Bus::Env;
        let env = m.play(ambience).unwrap();
        let mut music = PlayRequest::flat(square(44_100, 100, 8_192));
        music.bus = Bus::Music;
        let track = m.play(music).unwrap();
        m.stop_one_shots();
        assert!(!m.is_playing(shot), "the queued one-shot is dropped");
        assert!(m.is_playing(looped) && m.is_playing(env) && m.is_playing(track));
    }

    /// The engine's creation scale (`SOUND-01-32`): a sample bakes its bus's option value when it
    /// is built, so the environment slider (`VolumeAtmo`) moves the samples created after it and
    /// not one already playing. The retired expectation was the live bus gain of round 70; the
    /// channel's snapshot at creation is the rule (`0x00958D20`, `0x00959030`).
    #[test]
    fn a_sample_bakes_its_channel_at_creation() {
        let mut m = mixer();
        let mut env = PlayRequest::flat(square(44_100, 20_000, 16_384));
        env.bus = Bus::Env;
        let first = m.play(env).unwrap();
        assert_eq!(m.voice_channel(first), Some(1.0));
        let mut out = vec![0.0f32; 2 * 2000];
        m.render(&mut out);
        assert!((out[0] - 0.5).abs() < 1e-6);
        // The option moves; the playing sample keeps the scale it was built with.
        m.set_bus_volume(Bus::Env, 0.5);
        assert_eq!(m.voice_channel(first), Some(1.0));
        m.render(&mut out);
        assert!(
            (out[out.len() - 1] - 0.5).abs() < 1e-3,
            "{}",
            out[out.len() - 1]
        );
        // A sample created now takes the new scale.
        m.stop(first);
        let mut env = PlayRequest::flat(square(44_100, 20_000, 16_384));
        env.bus = Bus::Env;
        let second = m.play(env).unwrap();
        assert_eq!(m.voice_channel(second), Some(0.5));
        m.render(&mut out);
        assert!(
            (out[out.len() - 1] - 0.25).abs() < 1e-3,
            "{}",
            out[out.len() - 1]
        );
        // The effects bus does not touch an ambience sample.
        m.set_bus_volume(Bus::Sfx, 0.0);
        m.render(&mut out);
        assert!((out[out.len() - 1] - 0.25).abs() < 1e-3);
    }

    /// Speech has its own scale (`CSndSample::SetSpeechVolume`, `+0x8c`), not the effects one: the
    /// dialog and the unit lines are not scaled by `VolumeSFX` as well (SOUND-01-29).
    #[test]
    fn a_speech_sample_takes_the_speech_scale_not_the_effects_one() {
        let mut m = mixer();
        m.set_bus_volume(Bus::Speech, 0.4);
        m.set_bus_volume(Bus::Sfx, 0.0);
        let mut speech = PlayRequest::flat(square(44_100, 20_000, 16_384));
        speech.bus = Bus::Speech;
        let id = m.play(speech).unwrap();
        assert_eq!(m.voice_bus(id), Some(Bus::Speech));
        assert_eq!(m.voice_channel(id), Some(0.4));
        let mut out = vec![0.0f32; 2 * 2000];
        m.render(&mut out);
        assert!(
            (out[out.len() - 1] - 0.2).abs() < 1e-3,
            "{}",
            out[out.len() - 1]
        );
    }

    #[test]
    fn a_loop_keeps_going() {
        let mut m = mixer();
        let id = m
            .play(PlayRequest::flat(square(44_100, 10, 8_192)).looped())
            .unwrap();
        let mut out = vec![0.0f32; 2 * 1000];
        m.render(&mut out);
        assert!(m.is_playing(id));
        assert!(out.iter().all(|s| (*s - 0.25).abs() < 1e-6));
    }

    #[test]
    fn block_size_does_not_change_the_bits() {
        let build = || {
            let mut m = mixer();
            let ramp: Vec<i16> = (0..5000).map(|i| ((i * 7) % 2000 - 1000) as i16).collect();
            let clip = Clip::new(22_050, 1, ramp).unwrap();
            let id = m
                .play(PlayRequest::world(
                    clip.clone(),
                    Vec3::new(3.0, 0.0, 4.0),
                    CueSpatial::default(),
                    false,
                ))
                .unwrap();
            m.fade(id, 100, 400, 0.25, false);
            m.play(PlayRequest::flat(clip).looped()).unwrap();
            m
        };
        let (mut a, mut b) = (build(), build());
        let mut whole = vec![0.0f32; 2 * 3000];
        a.render(&mut whole);
        let mut parts = Vec::new();
        for n in [1usize, 7, 1000, 513, 1479] {
            let mut part = vec![0.0f32; 2 * n];
            b.render(&mut part);
            parts.extend(part);
        }
        assert_eq!(whole.len(), parts.len());
        assert!(whole
            .iter()
            .zip(&parts)
            .all(|(x, y)| x.to_bits() == y.to_bits()));
    }

    #[test]
    fn upsampling_a_half_rate_clip_interpolates() {
        let mut m = mixer();
        let clip = Clip::new(22_050, 1, vec![0, 32_000, 0, 0]).unwrap();
        m.play(PlayRequest::flat(clip)).unwrap();
        let mut out = vec![0.0f32; 2 * 4];
        m.render(&mut out);
        // Frame 1 is halfway between clip samples 0 and 1.
        assert!((out[2] - 0.5 * 32_000.0 / 32_768.0).abs() < 1e-4);
    }

    /// The engine's 3-D pool (`0x00954F50`, `SOUND-01-30`): a play takes the first free entry;
    /// with every entry busy the one with the **smallest start time** ends and its slot is
    /// reused - no loop exemption. (Retired expectation: the old mixer refused when every 3-D
    /// voice was a loop; the engine has no such arm.)
    #[test]
    fn the_3d_pool_steals_the_oldest_play_a_loop_included() {
        let mut m = mixer();
        m.set_world_voice_cap(Some(2));
        let one = |m: &mut Mixer, x: f32, looping: bool| {
            let request = PlayRequest::world(
                square(44_100, 10_000, 1),
                Vec3::new(x, 0.0, 0.0),
                CueSpatial::default(),
                false,
            );
            let request = if looping { request.looped() } else { request };
            m.play(request).unwrap()
        };
        let first = one(&mut m, 1.0, true);
        let second = one(&mut m, 2.0, false);
        assert_eq!(m.pool_counts().0, 2);
        let third = one(&mut m, 3.0, false);
        assert!(
            !m.is_playing(first),
            "the oldest entry ends even though it is a loop"
        );
        assert!(m.is_playing(second) && m.is_playing(third));
        assert_eq!(m.voice_stats().stolen_world, 1);
        assert_eq!(m.pool_counts().0, 2);
    }

    /// The engine's 2-D pool (`0x00954E40`, `SOUND-01-30`): no free entry means the sound is
    /// dropped - a playing 2-D voice is never ended to make room. Music streams are in neither
    /// pool, so a full 2-D pool does not stop the music.
    #[test]
    fn the_2d_pool_never_steals_and_a_full_pool_drops_the_play() {
        let mut m = mixer();
        m.set_flat_voice_cap(2);
        assert_eq!(m.flat_voice_cap(), 2);
        let a = m
            .play(PlayRequest::flat(square(44_100, 10_000, 1)))
            .unwrap();
        let b = m
            .play(PlayRequest::flat(square(44_100, 10_000, 1)))
            .unwrap();
        let third = m.play(PlayRequest::flat(square(44_100, 10_000, 1)));
        assert!(third.is_err(), "a full 2-D pool drops the play");
        assert!(m.is_playing(a) && m.is_playing(b), "nothing is stolen");
        assert_eq!(m.voice_stats().dropped_flat, 1);
        let mut music = PlayRequest::flat(square(44_100, 10_000, 1));
        music.bus = Bus::Music;
        assert!(m.play(music).is_ok(), "a stream is in neither pool");
        assert_eq!(m.pool_counts().1, 2);
    }

    /// The `Channels` count sizes the 3-D pool (`0x005BEF70`: 1 -> 16, 2 -> 24, else 8,
    /// `SOUND-01-34`).
    #[test]
    fn the_channels_count_sizes_the_3d_pool() {
        for channels in [
            crate::Channels::Low,
            crate::Channels::Normal,
            crate::Channels::High,
        ] {
            let mut m = mixer();
            m.set_world_voice_cap(Some(channels.voices()));
            assert_eq!(m.world_voice_cap(), Some(channels.voices()));
            let mut ids = Vec::new();
            for _ in 0..channels.voices() {
                ids.push(
                    m.play(PlayRequest::world(
                        square(44_100, 10_000, 1),
                        Vec3::new(1.0, 0.0, 0.0),
                        CueSpatial::default(),
                        false,
                    ))
                    .unwrap(),
                );
            }
            assert_eq!(m.pool_counts().0, channels.voices());
            m.play(PlayRequest::world(
                square(44_100, 10_000, 1),
                Vec3::new(1.0, 0.0, 0.0),
                CueSpatial::default(),
                false,
            ))
            .unwrap();
            assert!(
                !m.is_playing(ids[0]),
                "{}: the pool steals beyond its size",
                channels.label()
            );
        }
    }

    fn listener_at_origin() -> Listener {
        Listener::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap()
    }

    fn at(distance: f32) -> PlayRequest {
        PlayRequest::world(
            square(44_100, 10_000, 1),
            Vec3::new(0.0, 0.0, distance),
            CueSpatial::new(1.0, 15.0, 100.0).unwrap(),
            false,
        )
    }

    /// The 3-D play gate (`0x00953F10`, `SOUND-01-31`): a sample **farther than** its own
    /// `FallOffMax` is not played at all; at exactly `FallOffMax` it still plays (the Miles ramp's
    /// near end, `SOUND-01-15`).
    #[test]
    fn the_3d_gate_drops_a_sample_past_its_own_far_distance() {
        let mut m = mixer();
        m.set_listener(listener_at_origin());
        assert_eq!(at(100.0).sound_key, None);
        let edge = m.play(at(100.0)).unwrap();
        assert!(m.is_playing(edge), "at the far distance the cue plays");
        let far = m.play(at(100.5)).unwrap();
        assert!(!m.is_playing(far), "past it the cue is not started");
        assert_eq!(m.voice_stats().inaudible, 1);
        assert_eq!(m.voice_count(), 1, "the far play took no voice");
    }

    /// The same-sound lock (`0x00953F10`, `SOUND-01-31`): while it lasts a farther play is dropped,
    /// a nearer or equal one starts and takes it over, and no playing voice is cut.
    #[test]
    fn a_farther_play_of_the_same_sound_waits_for_the_lock() {
        let mut m = mixer();
        m.set_listener(listener_at_origin());
        let key = SoundKey(7);
        let first = m.play(at(40.0).with_sound_key(key)).unwrap();
        let farther = m.play(at(60.0).with_sound_key(key)).unwrap();
        assert!(!m.is_playing(farther) && m.is_playing(first));
        assert_eq!(m.voice_stats().suppressed, 1);
        let equal = m.play(at(40.0).with_sound_key(key)).unwrap();
        let nearer = m.play(at(20.0).with_sound_key(key)).unwrap();
        assert!([first, equal, nearer].iter().all(|v| m.is_playing(*v)));
        // The nearer play holds the lock now.
        let between = m.play(at(30.0).with_sound_key(key)).unwrap();
        assert!(!m.is_playing(between));
        // Another sound has its own.
        let other = m.play(at(30.0).with_sound_key(SoundKey(8))).unwrap();
        assert!(m.is_playing(other));
        // Without a `Length` the lock is gone with the frame, though the voices still sound.
        m.pass_locks(0.016);
        let next = m.play(at(60.0).with_sound_key(key)).unwrap();
        assert!(m.is_playing(next) && m.is_playing(nearer));
    }

    /// `0x009556D0`: the lock lasts the cue's `Length` in seconds, whatever the voice does.
    #[test]
    fn a_cues_length_is_the_time_its_lock_lasts() {
        let mut m = mixer();
        m.set_listener(listener_at_origin());
        let key = SoundKey(7);
        let near = m
            .play(at(20.0).with_sound_key(key).with_lock_seconds(3.0))
            .unwrap();
        m.stop(near);
        m.pass_locks(2.5);
        let early = m.play(at(30.0).with_sound_key(key)).unwrap();
        assert!(!m.is_playing(early), "2.5 of 3 seconds");
        m.pass_locks(0.6);
        let late = m.play(at(30.0).with_sound_key(key)).unwrap();
        assert!(m.is_playing(late));
    }

    #[test]
    fn a_fade_with_stop_ends_the_voice() {
        let mut m = mixer();
        let id = m
            .play(PlayRequest::flat(square(44_100, 100_000, 1_000)))
            .unwrap();
        m.fade(id, 0, 10, 0.0, true);
        let mut out = vec![0.0f32; 2 * 20];
        m.render(&mut out);
        assert!(!m.is_playing(id));
    }

    /// A stream's gain is `clamp01(Volume * 2ndVolume * BaseVolume * (speech ? Speech : Global))`
    /// (`0x00957FB0`, `SOUND-01-29`), clamped at 1, and the stream plays centred: both ears at the
    /// same gain (`AIL_set_stream_volume_pan(handle, gain, 0.5)`).
    #[test]
    fn the_stream_gain_is_the_four_factor_product_clamped_and_centred() {
        let chain = |volume: f32, second: f32, base: f32, global: f32| StreamVolume {
            volume,
            second,
            base,
            global,
            ..StreamVolume::default()
        };
        assert!((chain(0.5, 0.5, 0.5, 0.5).gain() - 0.0625).abs() < 1e-6);
        assert_eq!(chain(2.0, 2.0, 2.0, 2.0).gain(), 1.0, "clamped to 0..1");
        // The speech flag takes SpeechVolume instead of GlobalVolume (the record's `+0`).
        let mut speech = chain(1.0, 1.0, 1.0, 1.0);
        speech.speech = 0.25;
        speech.speech_channel = true;
        assert_eq!(speech.gain(), 0.25);
        // Audible: a music voice at the product's gain, centred on both ears even when the
        // request asks for a pan (a stream has none).
        let mut m = mixer();
        m.set_bus_volume(Bus::Music, 0.5);
        let mut music = PlayRequest::flat_panned(square(44_100, 20_000, 16_384), 1.0);
        music.bus = Bus::Music;
        m.play(music).unwrap();
        let mut out = vec![0.0f32; 2 * 2000];
        m.render(&mut out);
        let tail = out.len() - 2;
        assert!((out[tail] - 0.25).abs() < 1e-3, "{}", out[tail]);
        assert!((out[tail + 1] - 0.25).abs() < 1e-3);
        // `VolumeMusic` is the stream's global volume and applies live (`0x00955270` re-applies
        // it to every live stream; a sample's own scale is the one baked in at creation).
        m.set_bus_volume(Bus::Music, 0.25);
        m.render(&mut out);
        assert!((out[tail] - 0.125).abs() < 1e-3, "{}", out[tail]);
    }

    /// `0x009559C0`: the music gain moves toward its target by 0.3 per second, never past it. The
    /// mixer steps it once per frame, so the value is the same however a render is split.
    #[test]
    fn the_second_volume_smooths_at_three_tenths_per_second() {
        let mut chain = StreamVolume {
            second_target: 0.0,
            ..StreamVolume::default()
        };
        chain.advance(1.0);
        assert!((chain.second - 0.7).abs() < 1e-6);
        chain.advance(1.0);
        assert!((chain.second - 0.4).abs() < 1e-6);
        chain.advance(10.0);
        assert_eq!(chain.second, 0.0, "never past the target");
        chain.second = 0.2;
        chain.second_target = 0.5;
        chain.advance(1.0);
        assert!((chain.second - 0.5).abs() < 1e-6, "upward too, never past");
        // The mixer's own step over one second of frames.
        let mut m = mixer();
        m.set_stream_second_target(0.0);
        let mut out = vec![0.0f32; 2 * 44_100];
        m.render(&mut out);
        let second = m.stream_volume().second;
        assert!((second - 0.7).abs() < 1e-3, "{second}");
    }

    #[test]
    fn a_delayed_voice_is_silent_until_its_frame() {
        let mut m = mixer();
        let mut req = PlayRequest::flat(square(44_100, 100, 16_384));
        req.delay_frames = 10;
        m.play(req).unwrap();
        let mut out = vec![0.0f32; 2 * 20];
        m.render(&mut out);
        assert_eq!(out[2 * 9], 0.0);
        assert_eq!(out[2 * 10], 0.5);
    }

    #[test]
    fn the_3d_voice_cap_steals_the_oldest_world_voice_only() {
        // The `Channels` rule (`0x00954930`): a fixed number of 3D handles; a 2D voice is not
        // counted and not stolen.
        let mut m = mixer();
        m.set_world_voice_cap(Some(2));
        let flat = m.play(PlayRequest::flat(square(44_100, 100, 1))).unwrap();
        let world = |m: &mut Mixer| {
            m.play(PlayRequest::world(
                square(44_100, 100, 1),
                Vec3::new(1.0, 0.0, 0.0),
                CueSpatial::default(),
                false,
            ))
            .unwrap()
        };
        let a = world(&mut m);
        let b = world(&mut m);
        let c = world(&mut m);
        assert!(m.is_playing(flat), "the 2D voice is untouched");
        assert!(!m.is_playing(a), "the oldest 3D voice is stolen");
        assert!(m.is_playing(b) && m.is_playing(c));
        assert_eq!(m.world_voice_cap(), Some(2));
        m.set_world_voice_cap(None);
        assert!(m.is_playing(c));
    }

    /// audio17: the window's focus is the master gain and nothing else. Whatever block the focus
    /// changes in, every bus (music, ambience, effects) is silent while it is lost and audible the
    /// block after it returns, and no voice was dropped in between.
    #[test]
    fn every_bus_is_audible_after_focus_changes_at_any_point() {
        let block = 2 * 2000;
        let level = |out: &[f32]| -> f32 {
            // The tail of a block, past the few-millisecond gain ramp.
            out[out.len() * 3 / 4..]
                .iter()
                .fold(0.0f32, |m, s| m.max(s.abs()))
        };
        for bus in [Bus::Music, Bus::Env, Bus::Sfx] {
            // A focus change in every one of the first eight blocks, lost then regained.
            for lost_at in 0..8 {
                for away in 1..4 {
                    let mut m = mixer();
                    let mut request = PlayRequest::flat(square(44_100, 50_000, 16_384)).looped();
                    request.bus = bus;
                    let id = m.play(request).unwrap();
                    let mut out = vec![0.0f32; block];
                    for step in 0..(lost_at + away + 4) {
                        if step == lost_at {
                            m.set_master_volume(0.0);
                        }
                        if step == lost_at + away {
                            m.set_master_volume(1.0);
                        }
                        m.render(&mut out);
                        let silent = step >= lost_at && step < lost_at + away;
                        if silent && step > lost_at {
                            assert!(level(&out) < 1e-4, "{bus:?} audible while unfocused");
                        } else if !silent && step > lost_at + away {
                            assert!(
                                level(&out) > 0.2,
                                "{bus:?} silent after focus lost at {lost_at} for {away}"
                            );
                        }
                        assert!(m.is_playing(id), "{bus:?} voice lost at step {step}");
                    }
                }
            }
        }
    }

    /// video21: a fed stream plays the frames pushed (one source frame of interpolation delay at
    /// equal rates), its position counts the frames rendered, and a starved stream plays silence
    /// without being dropped.
    #[test]
    fn a_fed_stream_plays_what_was_pushed_and_its_position_follows() {
        let mut m = mixer();
        let id = m.open_fed_stream(44_100, 1).unwrap();
        let pushed: Vec<f32> = (0..8).map(|i| i as f32 * 0.1).collect();
        assert_eq!(m.push_fed_stream(id, &pushed), 8);
        let mut out = vec![0.0f32; 2 * 10];
        m.render(&mut out);
        // Output k interpolates between source k and k+1 at frac 0: it is source k, one frame
        // behind, then silence once the ring is empty.
        for k in 0..7 {
            assert!(
                (out[2 * k] - pushed[k]).abs() < 1e-6,
                "frame {k}: {} != {}",
                out[2 * k],
                pushed[k]
            );
            assert!((out[2 * k + 1] - pushed[k]).abs() < 1e-6, "mono is centred");
        }
        assert_eq!(out[2 * 7], 0.0, "the ring is empty");
        assert_eq!(m.fed_stream_frames(id), Some(7));
        assert_eq!(m.fed_stream_starved(id), Some(1));
        assert_eq!(m.fed_stream_count(), 1);
        m.close_fed_stream(id);
        m.render(&mut out);
        assert_eq!(m.fed_stream_count(), 0);
        assert_eq!(m.fed_stream_frames(id), None);
    }

    /// A fed stream moved forward goes on at the frame asked for, counts the skipped ones as
    /// played but not as heard, never goes back and stops at the end of what is queued
    /// (PERF-01-R27-perf207-4).
    #[test]
    fn a_fed_stream_can_be_moved_forward() {
        let mut m = mixer();
        let id = m.open_fed_stream(44_100, 1).unwrap();
        let pushed: Vec<f32> = (0..10).map(|i| i as f32 * 0.05).collect();
        assert_eq!(m.push_fed_stream(id, &pushed), 10);
        assert_eq!(m.fed_stream_heard(id), Some(0));
        assert_eq!(m.skip_fed_stream(id, 4), Some(4));
        assert_eq!(
            (m.fed_stream_frames(id), m.fed_stream_heard(id)),
            (Some(4), Some(0))
        );
        let mut out = vec![0.0f32; 2 * 2];
        m.render(&mut out);
        assert!((out[0] - pushed[4]).abs() < 1e-6 && (out[2] - pushed[5]).abs() < 1e-6);
        assert_eq!(
            (m.fed_stream_frames(id), m.fed_stream_heard(id)),
            (Some(6), Some(2))
        );
        assert_eq!(m.skip_fed_stream(id, 3), Some(6), "never back");
        assert_eq!(m.skip_fed_stream(id, 1_000), Some(9), "only what is queued");
        assert_eq!(m.fed_stream_emitted(id), Some(9));
        m.close_fed_stream(id);
        assert_eq!(m.skip_fed_stream(id, 1_000), None);
    }

    /// video21: the resampler takes one output frame per `source/device` source frames, and its
    /// output is the same however the render is split into blocks.
    #[test]
    fn a_fed_stream_resamples_and_does_not_depend_on_the_block_split() {
        let frames: Vec<f32> = (0..64).map(|i| (i as f32 / 64.0).sin()).collect();
        let mut one = mixer();
        let mut two = mixer();
        let a = one.open_fed_stream(88_200, 1).unwrap();
        let b = two.open_fed_stream(88_200, 1).unwrap();
        one.push_fed_stream(a, &frames);
        two.push_fed_stream(b, &frames);
        let mut whole = vec![0.0f32; 2 * 32];
        one.render(&mut whole);
        let mut half = vec![0.0f32; 2 * 32];
        two.render(&mut half[..2 * 16]);
        two.render(&mut half[2 * 16..]);
        assert_eq!(whole, half, "the block split changed the output");
        assert_eq!(one.fed_stream_frames(a), two.fed_stream_frames(b));
        // Half the frames: 63 source frames at step 2 give 32 output frames.
        assert_eq!(one.fed_stream_frames(a), Some(32));
    }

    /// video21: a full ring refuses the frame and takes it once the mixer pulled; nothing is
    /// lost or repeated.
    #[test]
    fn a_full_ring_holds_the_pushed_frames_until_the_mixer_pulls() {
        let mut m = mixer();
        let id = m.open_fed_stream(44_100, 2).unwrap();
        // Two seconds of ring: 88_200 frames.
        let chunk = vec![0.25f32; 2 * 100_000];
        let taken = m.push_fed_stream(id, &chunk);
        assert!(taken > 80_000 && taken < 100_000, "took {taken}");
        let mut out = vec![0.0f32; 2 * 100_000];
        m.render(&mut out);
        let more = m.push_fed_stream(id, &chunk[taken * 2..]);
        assert!(more > 0, "the ring took nothing after the render");
        assert_eq!(m.fed_stream_frames(id), Some(88_200));
    }

    /// video21: the movie's gain is the streams' global factor and the master - the music's
    /// duck (2nd volume) does not reach it.
    #[test]
    fn the_movie_gain_follows_the_global_volume_not_the_music_duck() {
        let mut m = mixer();
        m.set_bus_volume(Bus::Music, 0.5);
        assert!((m.movie_gain() - 0.5).abs() < 1e-6);
        m.set_stream_second_target(0.0);
        let mut out = vec![0.0f32; 2 * 44_100];
        m.render(&mut out);
        assert!(m.stream_volume().second < 0.75, "the duck moved");
        assert!(
            (m.movie_gain() - 0.5).abs() < 1e-6,
            "the duck reached the movie"
        );
        m.set_master_volume(0.5);
        assert!((m.movie_gain() - 0.25).abs() < 1e-6);
    }
}
