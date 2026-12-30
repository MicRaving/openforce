// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-sound — the game's sound system: a deterministic software mixer with 2D and 3D voices,
//! music with cross-fades, and an output backend (layer 6, beside render and ui).
//!
//! * [`mixer::Mixer`] mixes voices into stereo `f32` frames at a fixed rate. It is deterministic
//!   and block-size independent: a fixed script of calls gives the same bits however the output
//!   is chunked, so it can be tested without a device.
//! * [`system::SoundSystem`] is the API the game calls: [`play_cue`](system::SoundSystem::play_cue)
//!   by engine cue name (resolved by `sf-audio`), [`play_cue_at`](system::SoundSystem::play_cue_at)
//!   at a world position, [`set_listener`](system::SoundSystem::set_listener),
//!   [`set_music_state`](system::SoundSystem::set_music_state) and
//!   [`update`](system::SoundSystem::update).
//! * [`music::Director`] runs the engine's music rules (selection, interrupts, transitions with
//!   their fades and skips, looping by self-transition) from `sf_audio::stream`.
//! * Output: [`system::SoundSystem::offline`] (the owner calls `render`) or, with feature
//!   `device` (default), [`system::SoundSystem::with_device`] on cpal.
//!
//! # Engine-faithful and chosen
//!
//! Faithful (data or script rules): cue name-to-path resolution; per-cue `Volume`, `FallOffMin`,
//! `FallOffMax` and the `iCamStd` override (10/70); the music selection, interrupt, transition,
//! fade-time, skip, lock and gap rules; looping as a transition. **Chosen** (the engine's Miles
//! model is not recovered, `docs/PARITY.md` §4): the attenuation curve between the endpoints
//! (inverse distance by default), the pan projection and constant-power law (both from
//! `sf_audio::playback`), 44.1 kHz, linear resampling, linear fades, a 5 ms gain smoother, a
//! 64-voice cap, and the tie-breaks listed in [`music`].

pub mod ambience;
pub mod clip;
pub mod combat;
pub mod coverage;
#[cfg(feature = "device")]
pub mod device;
pub mod families;
pub mod footsteps;
pub mod mixer;
pub mod music;
pub mod output;
pub mod rules;
pub mod spatial;
pub mod spell;
pub mod system;
pub mod ui;
pub mod variety;
#[cfg(feature = "device")]
pub mod watch;
pub mod work;

pub use clip::Clip;
pub use combat::{hit_cue, miss_cue, voice_cues, CueDef, CueTable, Voice};
pub use coverage::{coverage, family_of, CoverageReport, Family, FamilyReport};
pub use footsteps::{footstep_cue, stride};
pub use mixer::{
    Bus, FedStreamId, Mixer, MixerConfig, Placement, PlayRequest, SoundKey, StreamVolume, VoiceId,
    VoiceStats,
};
pub use music::{Director, MusicState, SplitMix};
pub use output::{Channels, SpeakerType};
pub use rules::{disposition, Disposition, Rule, UnusedReason};
pub use sf_audio::{CueKind, CueSpatial, Listener, MusicEvent, StreamLibrary, Vec3};
pub use spell::{cast_cue, impact_cue};
pub use system::{
    load_stream_library, CueLoader, MixerHandle, SoundConfig, SoundSystem, VfsLoader,
};
pub use ui::UiCue;
pub use work::WorkCue;
