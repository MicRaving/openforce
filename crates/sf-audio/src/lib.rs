// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-audio — decoding, the audio census, and the playback front (WP-12).
//!
//! Two layers live here, and `docs/ARCHITECTURE.md` §2 records why: the **decoder and census**
//! are layer 2, so they can be measured headlessly in CI, and the **playback front** (device,
//! positional rule, capture) is layer 4, the same layer as the renderer. Nothing in the layer-2
//! half knows a device exists.
//!
//! # The format, in one paragraph
//!
//! The engine ships two audio containers, `.wav` (RIFF/PCM) and `.mp3` (MPEG audio). Both live
//! loose in the unpacked corpus and inside the `MASSIVE PAKFILE V 4.0` archives. **The PAK MP3
//! payloads are not raw frames** (`[RW]`, re-measured in `tests/census.rs`): 13,348 of the
//! 15,853 audio entries carry an ID3v2 tag before the first MPEG frame, and 13,347 of those put
//! the tag at offset 1024, i.e. behind a 1 KiB prefix the MPEG stream does not own. The reader
//! must therefore skip the tag and find the frame sync - see [`mpeg`]. Five speech `.wav` files
//! in the corpus have damaged tails, and their outcome is
//! [`DecodedAudio::skipped_bytes`](decode::DecodedAudio::skipped_bytes), never a silent "clean"
//! end. Loop points, when the engine uses them, come from engine data and not from the files.
//!
//! A third payload is read for the cutscenes (`docs/DECISIONS.md` D22): **ADTS AAC**, the audio
//! half of the pair `video.extract` writes, decoded through the same [`decode`] path and cut to
//! the container's exact sample window by [`adts::fit_to_duration`].
//!
//! # The playback front, in one paragraph
//!
//! [`playback::render`] turns a decoded cue into the interleaved `i16` a [`sink::Sink`] is handed
//! at that sink's own format. When the format matches and no position is given the samples are
//! the decoder's own, byte for byte; every other case is a stated conversion the
//! [`playback::RenderReport`] names (channel map, positional rule, linear resample). The
//! positional rule's **endpoints are the engine's own cue data** — the `Volume`/`FallOffMin`/
//! `FallOffMax` every `script\DrwSound.lua` cue carries, re-exposed as [`spatial::CueSpatial`] —
//! while the curve *between* them is **ours** (the engine's Miles 3D model is not recovered;
//! `docs/PARITY.md` §4 / E-18). [`capture::capture`] writes the same render as a WAV, which is
//! the audible evidence a review sheet uses (`docs/PARITY.md` §5).
//!
//! # Cue resolution, in one paragraph
//!
//! A cue is named by a stem, and [`cues`] implements the engine's own name → path rule from the
//! shipped scripts (`DrwSound.lua`'s `GetSoundFile`, `SndEnvSounds.lua`, `SndPlayUi`,
//! `SndTracks.lua`, and the dialogue `Tag`). Every lookup goes through [`sf_io::vfs::Vfs`], so a
//! mod mount that shadows a cue wins exactly as it shadows every other resource, and a miss is a
//! clean refusal that names the cue and the paths tried. [`cues::census_cues`] measures how many
//! references resolve over a corpus.
//!
//! # Music, streams and the speech banks
//!
//! [`stream`] reads the streaming-music rules out of the shipped scripts: the track list and its
//! per-map plain/opener pairs (`SndTracks.lua`), the transition table with its fades and skips
//! (`SndTrackTransitions.lua`), the selection rule (`SndBuildTrackList`), and the one loop
//! mechanism the data has — a **self-transition**, not a loop flag. [`speech`] models the four
//! shipped speech banks and the language rule (`sound\speech\langid.lua`): the player-character
//! bank `sound/speech/{female,male}/` is where the `Answer`/`OfferAnswer` `…PC` tags and the
//! avatar's cutscene lines actually ship, which takes the PC class from 0 resolved tags to 2,174
//! of 2,786. [`pak_index`] mounts the archives by their name table alone, so a census over the
//! **shipped** layout costs megabytes instead of the corpus's 3.17 GB.
//!
//! # Out of scope
//!
//! `.bik` (Bink 1, 7 files in the corpus). The sanctioned path is a transcode at install time
//! (`docs/FORMATS.md` §13), not a decoder here; see the module note in [`census`]. Mixing and
//! effect parity are outside D19 (`docs/DECISIONS.md`): sound must play, effects need not be
//! faithful.
//!
//! # Reading the numbers
//!
//! Every count this crate produces is reported with its denominator, population and read
//! semantics (`AGENTS.md` section 3, "Every number comes from the game data or an engine address"). The two censuses cover two different populations and are
//! never added together:
//!
//! | census | population | on this machine |
//! |---|---|---|
//! | [`census::census`] | loose `.wav`/`.mp3` under a corpus root | 14,909 files |
//! | [`census::census_pak`] | `.wav`/`.mp3` entries in the 23 main-game archives | 15,853 entries |

pub mod adts;
pub mod capture;
pub mod census;
pub mod cues;
pub mod decode;
#[cfg(feature = "device")]
pub mod device;
pub mod mpeg;
pub mod opus;
pub mod pak_index;
pub mod playback;
pub mod riff;
pub mod sink;
pub mod spatial;
pub mod speech;
pub mod stream;

pub use adts::{fit_to_duration, is_adts, FittedAudio, AAC_ENCODER_DELAY_FRAMES};
pub use capture::{capture, hash_samples, Capture};
pub use census::{
    census, census_classified, census_pak, census_pak_entry, census_pak_sampled, AudioCensus,
    AudioFileCensus, Failure,
};
pub use cues::{
    census_cues, cue_candidates, cue_stem, load_cue_mounted, read_cue, resolve_candidates,
    resolve_cue, shadowed, BattleSounds, CueCensus, CueKind, CueProbe, ResolvedCue,
};
pub use decode::{
    classify, decode, decode_adts, decode_flac, decode_mp3, decode_wav, detect, AudioFormat,
    DecodedAudio,
};
pub use mpeg::{frame_offset, framing, Framing};
pub use opus::{decode_opus, encode_opus, is_ogg_opus, Content, OPUS_COMPLEXITY, OPUS_RATE};
pub use pak_index::{mount_pak_indices, PakIndexMount};
pub use playback::{
    load_cue, render, samples_i16, Listener, OutputFormat, PositionalRule, RenderOptions,
    RenderReport, RenderedAudio, Rolloff, Source, Vec3,
};
pub use riff::{parse as parse_wav, WavInfo};
pub use sink::{play_into, probe_default_output, MemorySink, OutputProbe, PlayReport, Sink};
pub use spatial::{CueSpatial, DEFAULT_FALLOFF_MAX, DEFAULT_FALLOFF_MIN, DEFAULT_VOLUME};
pub use speech::{
    bank_counts, census_pc, census_pc_answers, language_banks, npc_tags, pc_answers, pc_tags,
    resolve_speech, resolve_speech_relaxed, speech_alias_candidates, speech_candidates,
    speech_candidates_all, AnswerCensus, AnswerVoice, BankCount, LangId, Language, PcAnswer,
    PcCensus, SpeechBank,
};
pub use stream::{
    declarative_calls, default_plan, ms, start_plan, DeclCall, Effect, EffectKind, FirstPick,
    LocationTrack, MapPlain, MusicEvent, Pick, ScriptArg, ScriptFlags, Selection, SelectionInput,
    Skip, StreamLibrary, StreamPlan, Track, TrackReason, TrackType, Transition,
};
