// SPDX-License-Identifier: GPL-3.0-or-later
//! The API the game calls: cues by name, sounds at world positions, the listener, the music
//! state, and `update(dt)`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
#[cfg(feature = "device")]
use std::time::Instant;

/// The file the sample cache substitutes for a path the install does not hold
/// (`0x0095BFD0`: `sound\dummy_silence.wav`), in the shape each kind's loader wants its name.
/// `None` for the kinds with their own stream (music) or speech path, where an absent file is a
/// missing line, not a sample request.
fn dummy_silence(kind: CueKind) -> Option<&'static str> {
    match kind {
        CueKind::Sample | CueKind::Environment => Some("dummy_silence"),
        CueKind::Ui => Some("dummy_silence.wav"),
        CueKind::Stream | CueKind::Speech | CueKind::SpeechPc | CueKind::SpeechMessage => None,
    }
}

/// The bus a cue of a kind plays on (`SOUND-01-29`, `SOUND-01-32`): the environment collection is
/// ambience, speech kinds take the speech scale, everything else the effects one. Music goes
/// through the stream records (`Io::start`), never this table.
fn bus_of(kind: CueKind) -> Bus {
    match kind {
        CueKind::Environment => Bus::Env,
        CueKind::Speech | CueKind::SpeechPc | CueKind::SpeechMessage => Bus::Speech,
        CueKind::Sample | CueKind::Ui | CueKind::Stream => Bus::Sfx,
    }
}

use sf_audio::{
    cue_stem, decode, load_cue_mounted, resolve_speech, BattleSounds, CueKind, CueSpatial,
    DecodedAudio, Listener, MusicEvent, ScriptFlags, SpeechBank, StreamLibrary, Vec3,
};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use sf_lua::{LuaFn, State, Value};

use crate::clip::Clip;
use crate::mixer::{
    Bus, FedStreamId, Mixer, MixerConfig, PlayRequest, SoundKey, StreamVolume, VoiceId,
};
use crate::music::{Director, MusicIo, MusicState, StartSpec, TrackLoad};

/// The sample cache's byte budget (the engine's cache trims to a byte count at `+0x8`,
/// `0x0095BE80`; that field's writer is not among the decompiled functions, so the budget is
/// ours: 32 MiB holds every shipped cue, so the trim only ever runs on a modded install).
pub const SAMPLE_CACHE_BYTES: usize = 32 << 20;

/// Makes a [`CueLoader`] on the thread that calls it ([`CueLoader::forker`]).
pub type LoaderMaker = Box<dyn FnOnce() -> Box<dyn CueLoader> + Send>;

/// Where cue bytes come from. The game uses [`VfsLoader`]; tests can supply synthetic audio.
pub trait CueLoader: Send {
    /// Resolve and decode the cue `name` of `kind`.
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio>;

    /// The avatar's own line `name` from the voice bank of its sex: the engine picks the bank
    /// by the avatar's gender (FIG-STAT-T4 rule 9), so a male hero is not read the female
    /// recording. The default loader knows no banks and uses [`CueKind::SpeechPc`]'s own order.
    /// The loads served so far as `kind:name:format` (format `opus` or `mp3`), oldest first: the
    /// proof which file a cue came from. A loader with no record returns none.
    fn sources(&self) -> Vec<String> {
        Vec::new()
    }

    fn load_pc(&mut self, female: bool, name: &str) -> R<DecodedAudio> {
        let _ = female;
        self.load(CueKind::SpeechPc, name)
    }

    /// A maker of another loader over the same files, to run on a thread of its own: the music
    /// director decodes a whole track there instead of on the window thread (PERF-01-FIRST-61).
    /// `None` (the default): the loader cannot be forked, tracks decode where they are asked.
    fn forker(&self) -> Option<LoaderMaker> {
        None
    }

    /// Play the speech from another language's files (ours, LANG-01): `overlay` is the language's
    /// tag and its own mount. A speech file the overlay lacks is read from the install's mount
    /// instead, and the first miss of the language is logged. `None` is the install's language.
    fn set_speech_overlay(&mut self, overlay: Option<(String, Vfs)>) {
        let _ = overlay;
    }

    /// The speech files chosen so far, one line each: `<tag> <name>: <overlay|install>`. The
    /// proof which language's file each line played from.
    fn speech_choices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Cues out of a mounted [`Vfs`], through `sf-audio`'s own resolution rules (so a mod mount that
/// shadows a cue wins).
pub struct VfsLoader {
    vfs: Arc<Vfs>,
    battle: BattleSounds,
    /// Shared with every fork ([`CueLoader::forker`]), so [`CueLoader::sources`] also names what
    /// the music and cutscene-speech threads decoded.
    sources: Arc<Mutex<Vec<String>>>,
    /// The speech language's own mount, tried first for speech (LANG-01).
    overlay: Option<(String, Vfs)>,
    choices: Vec<String>,
    /// Languages that already logged a per-file fallback.
    fallback_logged: BTreeSet<String>,
}

impl VfsLoader {
    /// Own a mount; the battle-sound set is read from it (`DrwSound.lua`'s `GetSoundFile` rule).
    pub fn new(vfs: Vfs) -> Self {
        Self::shared(Arc::new(vfs))
    }

    /// [VfsLoader::new] over a mount that is already shared.
    fn shared(vfs: Arc<Vfs>) -> Self {
        let battle = BattleSounds::from_mount(&vfs);
        Self {
            vfs,
            battle,
            sources: Arc::default(),
            overlay: None,
            choices: Vec::new(),
            fallback_logged: BTreeSet::new(),
        }
    }

    /// Add one served load to the shared record ([`CueLoader::sources`]).
    fn note_source(&self, line: String) {
        self.sources
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(line);
    }

    /// Note which mount a speech line came from; the first fallback of a language is printed.
    fn note_choice(&mut self, name: &str, from_overlay: bool) {
        let Some((tag, _)) = self.overlay.as_ref() else {
            return;
        };
        let tag = tag.clone();
        self.choices.push(format!(
            "{tag} {name}: {}",
            if from_overlay { "overlay" } else { "install" }
        ));
        if !from_overlay && self.fallback_logged.insert(tag.clone()) {
            eprintln!(
                "spellforce: note: speech language {tag}: no file for '{name}', playing the \
                 install language's recording (logged once per language)"
            );
        }
    }

    /// The mount.
    pub fn vfs(&self) -> &Vfs {
        &self.vfs
    }
}

impl CueLoader for VfsLoader {
    fn forker(&self) -> Option<LoaderMaker> {
        let vfs = self.vfs.clone();
        let sources = self.sources.clone();
        Some(Box::new(move || {
            let mut fork = VfsLoader::shared(vfs);
            fork.sources = sources;
            Box::new(fork)
        }))
    }

    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        if kind == CueKind::Speech {
            if let Some((_, overlay)) = self.overlay.as_ref() {
                if let Ok(audio) = load_cue_mounted(overlay, kind, name, &self.battle) {
                    self.note_choice(name, true);
                    self.note_source(format!("{}:{name}:{}", kind.label(), audio.format.label()));
                    return Ok(audio);
                }
            }
        }
        let audio = load_cue_mounted(&self.vfs, kind, name, &self.battle)?;
        if kind == CueKind::Speech {
            self.note_choice(name, false);
        }
        self.note_source(format!("{}:{name}:{}", kind.label(), audio.format.label()));
        Ok(audio)
    }

    fn sources(&self) -> Vec<String> {
        self.sources
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set_speech_overlay(&mut self, overlay: Option<(String, Vfs)>) {
        self.overlay = overlay;
    }

    fn speech_choices(&self) -> Vec<String> {
        self.choices.clone()
    }

    fn load_pc(&mut self, female: bool, name: &str) -> R<DecodedAudio> {
        // The avatar's bank first, the other for a tag only that bank carries.
        let banks = if female {
            [SpeechBank::PcFemale, SpeechBank::PcMale]
        } else {
            [SpeechBank::PcMale, SpeechBank::PcFemale]
        };
        // The speech language's own files first (LANG-01), then the install's.
        if let Some((_, overlay)) = self.overlay.as_ref() {
            for bank in banks {
                if let Ok(found) = resolve_speech(overlay, bank, name) {
                    if let Ok(bytes) = overlay.read_virtual(&found.virtual_path) {
                        if let Ok(audio) = decode(&bytes) {
                            self.note_choice(name, true);
                            self.note_source(format!("speech_pc:{name}:{}", audio.format.label()));
                            return Ok(audio);
                        }
                    }
                }
            }
            self.note_choice(name, false);
        }
        let mut missing = None;
        for bank in banks {
            match resolve_speech(&self.vfs, bank, name) {
                Ok(found) => {
                    let bytes = self.vfs.read_virtual(&found.virtual_path)?;
                    let audio = decode(&bytes)
                        .map_err(|e| e.context(format!("cue: speech_pc ('{name}')")))?;
                    self.note_source(format!("speech_pc:{name}:{}", audio.format.label()));
                    return Ok(audio);
                }
                Err(e) => missing = missing.or(Some(e)),
            }
        }
        Err(missing.unwrap_or_else(|| Error::new(ErrorKind::Io).context(name.to_string())))
    }
}

/// Read the shipped track list and transition table (`script/sndtracks.lua`,
/// `script/sndtracktransitions.lua`) into a [`StreamLibrary`]. Read these **before** mounting the
/// archives: the archives carry the compiled scripts, the declarative source is the loose tree's.
pub fn load_stream_library(vfs: &Vfs, flags: ScriptFlags) -> R<StreamLibrary> {
    let tracks = vfs.read_virtual("script/sndtracks.lua")?;
    let transitions = vfs.read_virtual("script/sndtracktransitions.lua")?;
    load_stream_library_bytes(&tracks, &transitions, flags)
}

/// [`load_stream_library`] over the two scripts' bytes: the declarative source (a loose tree, the
/// corpus) parsed as before, or a **compiled** Lua 4.0 chunk run through `sf-lua` with a recording
/// host (`qa-reveal-r48`). A retail install ships `SndTracks.lua` and `SndTrackTransitions.lua`
/// only inside its paks, as bytecode, so the source parser finds nothing there; the compiled path
/// runs the chunk and captures the same `Snd*` calls the parser reads from source.
pub fn load_stream_library_bytes(
    tracks: &[u8],
    transitions: &[u8],
    flags: ScriptFlags,
) -> R<StreamLibrary> {
    let mut library = StreamLibrary::default();
    if is_compiled(tracks) {
        run_compiled(&mut library, tracks, flags, CompiledScript::Tracks);
    } else {
        library.read_track_list(&String::from_utf8_lossy(tracks), flags)?;
    }
    if is_compiled(transitions) {
        run_compiled(
            &mut library,
            transitions,
            flags,
            CompiledScript::Transitions,
        );
    } else {
        library.read_transitions(&String::from_utf8_lossy(transitions))?;
    }
    Ok(library)
}

/// The two compiled sound scripts.
#[derive(Clone, Copy)]
enum CompiledScript {
    Tracks,
    Transitions,
}

impl CompiledScript {
    /// The virtual path the chunk came from (its error messages name it).
    fn name(self) -> &'static str {
        match self {
            Self::Tracks => "script/sndtracks.lua",
            Self::Transitions => "script/sndtracktransitions.lua",
        }
    }
}

/// Whether `bytes` are a compiled Lua chunk (Lua 4.0's `luaU_dump` signature).
fn is_compiled(bytes: &[u8]) -> bool {
    bytes.starts_with(&sf_lua::bytecode::SIGNATURE)
}

/// The globals the sound scripts ask for the add-ons: the sound system's constructor runs
/// `SndAddonInstalled = 1` and `SndAddon2Installed = 1`, each only with its add-on installed
/// (`0x005BDDD0`, words `+0x1A0`/`+0x1A4`). Without it the name stays unset: 0 is true in Lua 4.0.
pub(crate) fn set_addon_globals(st: &mut State, flags: ScriptFlags) {
    for (name, on) in [
        ("SndAddonInstalled", flags.addon_installed),
        ("SndAddon2Installed", flags.addon2_installed),
    ] {
        if on {
            st.set_global(name, Value::num(1.0));
        }
    }
}

/// Run one compiled sound script and record its `Snd*` calls into `library`. The script branches on
/// the add-on globals (`SndTracks.lua:42-48`), so they are set from `flags` first; a chunk that
/// fails keeps whatever it recorded and logs the reason (one unsupported call must not cost the
/// whole music library).
fn run_compiled(
    library: &mut StreamLibrary,
    bytes: &[u8],
    flags: ScriptFlags,
    which: CompiledScript,
) {
    let host = std::rc::Rc::new(std::cell::RefCell::new(std::mem::take(library)));
    let mut st = State::new();
    sf_lua::install(&mut st);
    set_addon_globals(&mut st, flags);
    st.set_global(
        "ms",
        native("ms", |_, args| Ok(vec![Value::num(ms_of(args))])),
    );
    match which {
        CompiledScript::Tracks => {
            for name in [
                "SndAddTrackType",
                "SndAddTrack",
                "SndDefineMapPlain",
                "SndDefineLocationTrack",
            ] {
                let host = std::rc::Rc::clone(&host);
                st.set_global(
                    name,
                    native(name, move |_, args| {
                        host.borrow_mut()
                            .add_track_call(name, &recorded_fields(args.first()));
                        Ok(Vec::new())
                    }),
                );
            }
            // `SndAddUiSample` fills `sf-sound`'s own UI cue table, not the stream library.
            st.set_global(
                "SndAddUiSample",
                native("SndAddUiSample", |_, _| Ok(Vec::new())),
            );
        }
        CompiledScript::Transitions => {
            let host = std::rc::Rc::clone(&host);
            st.set_global(
                "SndAddTransition",
                native("SndAddTransition", move |_, args| {
                    host.borrow_mut()
                        .add_transition_call(&recorded_fields(args.first()));
                    Ok(Vec::new())
                }),
            );
        }
    }
    let name = which.name();
    let ran = if is_compiled(bytes) {
        sf_lua::run_bytecode(&mut st, name, bytes)
    } else {
        sf_lua::run(&mut st, name, bytes)
    };
    if let Err(e) = ran {
        eprintln!(
            "sound: {name}: {} (the stream library keeps the calls it recorded)",
            e.message
        );
    }
    drop(st);
    *library = std::rc::Rc::try_unwrap(host)
        .map(std::cell::RefCell::into_inner)
        .unwrap_or_else(|rc| rc.borrow().clone());
}

/// A recorded call's table as named fields (a `SndAddTrack{...}` argument is always a record).
fn recorded_fields(value: Option<&Value>) -> Vec<(String, sf_audio::ScriptArg)> {
    let Some(Value::Table(table)) = value else {
        return Vec::new();
    };
    let mut out: Vec<(String, sf_audio::ScriptArg)> = Vec::new();
    for (key, item) in table.borrow().pairs() {
        let (Some(name), Some(arg)) = (key_name(&key), recorded_arg(&item)) else {
            continue;
        };
        out.push((name, arg));
    }
    out
}

/// A table key as a field name: only a **string** key names a field (`to_bytes` would coerce a
/// numeric key to `"1"`, which would turn a positional list into bogus named fields).
fn key_name(key: &Value) -> Option<String> {
    if matches!(key, Value::Str(_)) {
        lua_text(key)
    } else {
        None
    }
}

/// A recorded Lua value as [`sf_audio::ScriptArg`]. A table with named fields is a record, one with
/// only positional entries is a list (kept in the call's own order).
fn recorded_arg(value: &Value) -> Option<sf_audio::ScriptArg> {
    use sf_audio::ScriptArg;
    match value {
        Value::Number(n) => Some(ScriptArg::Num(*n)),
        Value::Int(n) => Some(ScriptArg::Num(*n as f64)),
        Value::Bool(b) => Some(ScriptArg::Ident(
            if *b { "true" } else { "false" }.to_string(),
        )),
        Value::Str(_) => lua_text(value).map(ScriptArg::Text),
        Value::Table(table) => {
            let table = table.borrow();
            let mut named: Vec<(String, ScriptArg)> = Vec::new();
            let mut list: Vec<(f64, ScriptArg)> = Vec::new();
            for (key, item) in table.pairs() {
                let Some(arg) = recorded_arg(&item) else {
                    continue;
                };
                if let Some(name) = key_name(&key) {
                    named.push((name, arg));
                } else if let Some(index) = key.as_number() {
                    list.push((index, arg));
                }
            }
            if !named.is_empty() {
                Some(ScriptArg::Fields(named))
            } else {
                list.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                Some(ScriptArg::List(list.into_iter().map(|(_, v)| v).collect()))
            }
        }
        _ => None,
    }
}

/// A string value's bytes as text (the shipped names are ASCII).
pub(crate) fn lua_text(value: &Value) -> Option<String> {
    value
        .to_bytes()
        .map(|bytes| bytes.iter().map(|&c| char::from(c)).collect())
}

/// `ms(min, sec, milli)` as milliseconds (`SndSystemInit.lua:8-10`), the `ms` the transition
/// script's `Skip` lists use.
fn ms_of(args: &[Value]) -> f64 {
    let n = |i: usize| args.get(i).and_then(Value::as_number).unwrap_or(0.0) as i64;
    sf_audio::ms(n(0), n(1), n(2)) as f64
}

/// A host function's body.
type HostFn = dyn Fn(&mut State, &[Value]) -> sf_lua::R<Vec<Value>>;

/// A host function for the recording host.
struct RecordedNative {
    name: String,
    body: Box<HostFn>,
}

impl LuaFn for RecordedNative {
    fn call(&self, st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        (self.body)(st, args)
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}

/// A [`Value::Function`] the recording host registers under a global name.
pub(crate) fn native(
    name: &str,
    body: impl Fn(&mut State, &[Value]) -> sf_lua::R<Vec<Value>> + 'static,
) -> Value {
    Value::Function(std::rc::Rc::new(RecordedNative {
        name: name.to_string(),
        body: Box::new(body),
    }))
}

/// System settings.
#[derive(Clone, Copy, Debug)]
pub struct SoundConfig {
    /// Mixing rate for the offline backend (the device backend uses the device's rate).
    pub sample_rate: u32,
    /// Voice cap.
    pub max_voices: usize,
    /// Seed for the music director's random choices.
    pub seed: u64,
}

impl Default for SoundConfig {
    fn default() -> Self {
        // The mixer's own defaults carry the tuning keys (`audio.sample_rate`, `audio.max_voices`),
        // clamped to the mixer's bounds.
        let mixer = MixerConfig::default();
        Self {
            sample_rate: mixer.sample_rate,
            max_voices: mixer.max_voices,
            seed: 0x5F5F_0001,
        }
    }
}

/// Lock a mixer, recovering from poison (an audio callback must not panic).
pub(crate) fn lock(mixer: &Mutex<Mixer>) -> MutexGuard<'_, Mixer> {
    match mixer.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

/// The engine's sample cache (`0x0095BFD0`, `0x0095BE80`, `0x0095C510`): one decoded clip per
/// cache key, with the clip's byte size and the millisecond count of its last use. The engine's
/// entry holds its sample at `+0x20` and that count at `+0x24`; a hit takes the sample and stores
/// the current count, a miss loads the file and adds the sample's size to the used counter
/// (`+0xC`), and the cache then trims to its byte budget (`+0x8`) by erasing the entry with the
/// smallest last-use count.
struct Cache {
    clips: BTreeMap<(&'static str, String), Cached>,
    /// The used bytes (the engine's `+0xC`).
    used_bytes: usize,
    /// The byte budget (the engine's `+0x8`).
    budget: usize,
    /// Cache hits (the engine's `+0x10`) and loads (`+0x14`).
    hits: u64,
    loads: u64,
    /// The engine's `AIL_ms_count`; ours advances once per hit and per load.
    clock: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            clips: BTreeMap::new(),
            used_bytes: 0,
            budget: SAMPLE_CACHE_BYTES,
            hits: 0,
            loads: 0,
            clock: 0,
        }
    }
}

/// One cache entry: the decoded clip, its size in bytes and the count of its last use.
struct Cached {
    clip: Clip,
    bytes: usize,
    last_use: u64,
}

/// The sound system. With the offline backend the owner pulls audio with [`SoundSystem::render`];
/// with a device the audio thread pulls it.
pub struct SoundSystem {
    mixer: Arc<Mutex<Mixer>>,
    loader: Box<dyn CueLoader>,
    cache: Cache,
    director: Director,
    /// The script's `random()` stream for the cue-file pick (`SndPlayDrw`, SOUND-01-1):
    /// presentation only, never the sim's RNG.
    pub(crate) picks: crate::music::SplitMix,
    /// Varied sounds (ours, SOUND-01-48): the switch and the pitch draws' own stream, so the
    /// file picks are the same with it on and off.
    pub(crate) varied: bool,
    pub(crate) pitches: crate::music::SplitMix,
    music: MusicDecoder,
    cues: CueDecoder,
    standard_camera: bool,
    /// The avatar's sex, which picks the voice bank of its own lines.
    pc_female: bool,
    /// Cues a load refused, by kind and name, once each (a missing file is reported, not
    /// dropped silently).
    missing: BTreeSet<(String, String)>,
    /// The id of every loaded sound the session played (`0x0095BEE0`'s word): two plays of one
    /// file share it, so the 3-D gate holds them to one voice at the nearest distance.
    keys: BTreeMap<(String, String), u64>,
    next_key: u64,
    nanos: u128,
    now_ms: i64,
    #[cfg(feature = "device")]
    device: Option<crate::watch::DeviceGuard>,
    /// What the output device did, as log lines the owner drains ([`SoundSystem::take_notes`]).
    notes: Vec<String>,
}

/// A handle to the game's mixer for feeding the cutscene's audio stream from the movie's own
/// thread (video21): every call locks the mixer for the length of one push, never across a
/// decode, so the device callback is never held up by the movie. It is what replaces the
/// cutscene's own output device - one mixer, one clock, one device-loss path.
#[derive(Clone)]
pub struct MixerHandle {
    mixer: Arc<Mutex<Mixer>>,
}

impl MixerHandle {
    /// A handle over a mixer the caller owns (tests and tools that pull it themselves, e.g. the
    /// offline mixer a scenario renders).
    pub fn new(mixer: Arc<Mutex<Mixer>>) -> Self {
        Self { mixer }
    }

    /// The mixer's rate, in frames a second.
    pub fn rate(&self) -> u32 {
        lock(&self.mixer).sample_rate()
    }

    /// Open a fed stream for interleaved `channels`-channel (1 or 2) frames at `source_rate`.
    pub fn open_stream(&self, source_rate: u32, channels: u16) -> R<FedStreamId> {
        lock(&self.mixer).open_fed_stream(source_rate, channels)
    }

    /// Push interleaved frames; the count taken. A short count means the ring is full (the
    /// mixer has not pulled them yet): push the rest later.
    pub fn push(&self, id: FedStreamId, samples: &[f32]) -> usize {
        lock(&self.mixer).push_fed_stream(id, samples)
    }

    /// The stream's played position in seconds, or `None` once it is closed.
    pub fn position_seconds(&self, id: FedStreamId) -> Option<f64> {
        lock(&self.mixer).fed_stream_seconds(id)
    }

    /// The stream's played position in mixer frames, or `None` once it is closed.
    pub fn position_frames(&self, id: FedStreamId) -> Option<u64> {
        lock(&self.mixer).fed_stream_frames(id)
    }

    /// Move the stream forward to `position` (mixer frames) without playing what lies before it:
    /// a movie's sound that comes up late. The position it stands at then.
    pub fn skip_to(&self, id: FedStreamId, position: u64) -> Option<u64> {
        lock(&self.mixer).skip_fed_stream(id, position)
    }

    /// The frames of the stream the device has pulled: 0 until it plays.
    pub fn heard_frames(&self, id: FedStreamId) -> Option<u64> {
        lock(&self.mixer).fed_stream_heard(id)
    }

    /// The stream's produced position in mixer frames (played or still in the ring).
    pub fn pushed_frames(&self, id: FedStreamId) -> Option<u64> {
        lock(&self.mixer).fed_stream_emitted(id)
    }

    /// Mark the stream done (the next render drops it).
    pub fn close(&self, id: FedStreamId) {
        lock(&self.mixer).close_fed_stream(id)
    }
}

/// The engine's music duck (`0x00954BA0`, called from `CAppSound::Trigger` at `0x005BF7B9`-
/// `0x005BF7DF`): the system's stream gain target (`+0x98`) is **0.5** while a game runs or a
/// cutscene/movie is up, and **1.0** in the menu. `0x009559C0` then smooths `+0x9C` toward it at
/// 0.3/s and writes it to every stream as its `2ndVolume` (SOUND-01-38).
pub fn music_duck(game_running: bool, bink_running: bool) -> f32 {
    if game_running || bink_running {
        0.5
    } else {
        1.0
    }
}

impl SoundSystem {
    /// A system with no output device: the owner calls [`SoundSystem::render`].
    pub fn offline(
        config: SoundConfig,
        loader: Box<dyn CueLoader>,
        library: StreamLibrary,
    ) -> R<Self> {
        let mixer = Mixer::new(MixerConfig {
            sample_rate: config.sample_rate,
            max_voices: config.max_voices,
        })?;
        Ok(Self::assemble(
            Arc::new(Mutex::new(mixer)),
            loader,
            library,
            config.seed,
            #[cfg(feature = "device")]
            None,
        ))
    }

    /// A system playing through the default output device (cpal). The mixer runs at the device's
    /// rate; `config.sample_rate` is ignored.
    #[cfg(feature = "device")]
    pub fn with_device(
        config: SoundConfig,
        loader: Box<dyn CueLoader>,
        library: StreamLibrary,
    ) -> R<Self> {
        let (device, rate) = crate::device::probe()?;
        let mixer = Mixer::new(MixerConfig {
            sample_rate: rate,
            max_voices: config.max_voices,
        })?;
        let mixer = Arc::new(Mutex::new(mixer));
        let output = crate::device::DeviceOutput::start(device, Arc::clone(&mixer))?;
        let description = output.description().to_string();
        let watch = crate::watch::DeviceGuard::new(
            Box::new(crate::device::CpalBackend),
            output.into_open(),
            Arc::clone(&mixer),
            Instant::now(),
        );
        let mut system = Self::assemble(mixer, loader, library, config.seed, Some(watch));
        system
            .notes
            .push(format!("sound: output device {description}"));
        Ok(system)
    }

    /// A system playing through a given output backend (audio20): the game uses
    /// [`crate::device::CpalBackend`] through [`SoundSystem::with_device`]; this constructor lets a
    /// test (or a device probe) drive a scripted backend, and fixes the mixer's rate up front
    /// because a scripted backend does not probe one.
    #[cfg(feature = "device")]
    #[doc(hidden)]
    pub fn with_backend(
        config: SoundConfig,
        rate: u32,
        loader: Box<dyn CueLoader>,
        library: StreamLibrary,
        mut backend: Box<dyn crate::device::OutputBackend>,
    ) -> R<Self> {
        let mixer = Mixer::new(MixerConfig {
            sample_rate: rate,
            max_voices: config.max_voices,
        })?;
        let mixer = Arc::new(Mutex::new(mixer));
        let open = backend.open(Arc::clone(&mixer))?;
        let description = open.description.clone();
        let watch =
            crate::watch::DeviceGuard::new(backend, open, Arc::clone(&mixer), Instant::now());
        let mut system = Self::assemble(mixer, loader, library, config.seed, Some(watch));
        system
            .notes
            .push(format!("sound: output device {description}"));
        Ok(system)
    }

    /// The device's log lines since the last call: what it opened, the first proof it is pulled
    /// (callbacks and peak level), and every time it was lost, opened again or switched device.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Look at the output stream once (called from [`SoundSystem::update`]): the first proof, the
    /// lost/reopened/default-device state, and the cues queued while nothing played.
    #[cfg(feature = "device")]
    fn watch_device(&mut self) {
        let Self {
            device,
            mixer,
            notes,
            ..
        } = self;
        let Some(guard) = device.as_mut() else {
            return;
        };
        guard.tick(Instant::now());
        notes.append(&mut guard.take_notes());
        if let Some(gap_ms) = guard.take_resume_gap_ms() {
            // The mixer did not render while the output was dead, so every cue queued meanwhile is
            // still at its first frame; starting them all now would play a minute of stale answers
            // at once. The looping voices (music, ambience) and their positions are kept, and
            // [`SoundSystem::update`] held the clock and the director, so the track continues where
            // it stopped.
            if gap_ms > 1_500 {
                lock(mixer).stop_one_shots();
                notes.push(format!(
                    "sound: the one-shots queued during the {:.1} s silence are dropped",
                    gap_ms as f64 / 1000.0
                ));
            }
        }
    }

    fn assemble(
        mixer: Arc<Mutex<Mixer>>,
        loader: Box<dyn CueLoader>,
        library: StreamLibrary,
        seed: u64,
        #[cfg(feature = "device")] device: Option<crate::watch::DeviceGuard>,
    ) -> Self {
        #[cfg(feature = "device")]
        let async_music = device.is_some();
        #[cfg(not(feature = "device"))]
        let async_music = false;
        let music = MusicDecoder::new(async_music, loader.as_ref());
        let cues = CueDecoder::new(async_music, loader.as_ref());
        Self {
            mixer,
            loader,
            cache: Cache::default(),
            director: Director::new(library, seed),
            picks: crate::music::SplitMix(seed ^ 0x0000_534E_4450_4943),
            varied: false,
            pitches: crate::music::SplitMix(seed ^ 0x0000_5049_5443_4853),
            music,
            cues,
            standard_camera: false,
            pc_female: false,
            missing: BTreeSet::new(),
            keys: BTreeMap::new(),
            next_key: 0,
            nanos: 0,
            now_ms: 0,
            #[cfg(feature = "device")]
            device,
            notes: Vec::new(),
        }
    }

    /// The mixing rate.
    pub fn sample_rate(&self) -> u32 {
        lock(&self.mixer).sample_rate()
    }

    /// Which bank the avatar's own lines (`CueKind::SpeechPc`) come from: the avatar's sex.
    /// Male until told (the hero block of a save carries no sex; the default hero is male).
    pub fn set_pc_female(&mut self, female: bool) {
        self.pc_female = female;
    }

    /// Play the speech from `overlay`'s files (the language's tag and its mount; ours, LANG-01),
    /// or the install language's with `None`. Decoded speech clips are dropped so the next line
    /// reads the new language's file. Applies at once, between two lines.
    pub fn set_speech_overlay(&mut self, overlay: Option<(String, Vfs)>) {
        self.loader.set_speech_overlay(overlay);
        let speech = |label: &str| label.starts_with("speech");
        let gone: Vec<(&'static str, String)> = self
            .cache
            .clips
            .keys()
            .filter(|(label, _)| speech(label))
            .cloned()
            .collect();
        for key in gone {
            if let Some(entry) = self.cache.clips.remove(&key) {
                self.cache.used_bytes = self.cache.used_bytes.saturating_sub(entry.bytes);
            }
        }
        self.missing.retain(|(kind, _)| !kind.starts_with("speech"));
    }

    /// The speech files chosen so far with the mount each came from (`<tag> <name>: overlay` or
    /// `install`): the log that proves which language's file played.
    pub fn speech_choices(&self) -> Vec<String> {
        self.loader.speech_choices()
    }

    /// The cache key of a cue: its kind (the avatar's bank by sex) and lower-cased name.
    fn cue_key(&self, kind: CueKind, name: &str) -> (&'static str, String) {
        let label = match (kind == CueKind::SpeechPc, self.pc_female) {
            (true, true) => "speech_pc_female",
            (true, false) => "speech_pc_male",
            (false, _) => kind.label(),
        };
        (label, name.trim().to_ascii_lowercase())
    }

    /// The key of a loaded sound: the engine matches the same-sound list by the sample's own word
    /// (`0x0095BEE0`, the word the 3-D upload binds the file with; `SOUND-01-31`), and one id per
    /// resolved file is ours for it - two cues whose pick is the same file share a key, so a
    /// nearer play of it holds the one voice.
    fn sound_key(&mut self, kind: CueKind, name: &str) -> SoundKey {
        let (label, name) = self.cue_key(kind, name);
        let key = (label.to_string(), name);
        if let Some(id) = self.keys.get(&key) {
            return SoundKey(*id);
        }
        self.next_key = self.next_key.saturating_add(1);
        self.keys.insert(key, self.next_key);
        SoundKey(self.next_key)
    }

    /// The engine's `_AIL_ms_count` stand-in: a count that advances on every use.
    fn cache_clock(&mut self) -> u64 {
        self.cache.clock = self.cache.clock.saturating_add(1);
        self.cache.clock
    }

    /// Keep a decoded clip and trim the cache to [`SAMPLE_CACHE_BYTES`] (the engine's insert then
    /// `0x0095BE80`). The new entry is the newest, so the trim never drops it while an older one
    /// is there to go.
    fn cache_insert(&mut self, key: (&'static str, String), clip: &Clip) {
        let now = self.cache_clock();
        let bytes = clip.bytes();
        if let Some(old) = self.cache.clips.remove(&key) {
            self.cache.used_bytes = self.cache.used_bytes.saturating_sub(old.bytes);
        }
        self.cache.used_bytes = self.cache.used_bytes.saturating_add(bytes);
        self.cache.loads = self.cache.loads.saturating_add(1);
        self.cache.clips.insert(
            key,
            Cached {
                clip: clip.clone(),
                bytes,
                last_use: now,
            },
        );
        self.cache_trim();
    }

    /// Erase the least recently used entries until the used bytes fit the budget.
    fn cache_trim(&mut self) {
        while self.cache.used_bytes > self.cache.budget {
            let Some(oldest) = self
                .cache
                .clips
                .iter()
                .min_by_key(|(_, entry)| entry.last_use)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(entry) = self.cache.clips.remove(&oldest) {
                self.cache.used_bytes = self.cache.used_bytes.saturating_sub(entry.bytes);
            }
        }
    }

    /// A cached clip, counting the hit and storing the current count (the engine's `+0x24`).
    fn cache_get(&mut self, key: &(&'static str, String)) -> Option<Clip> {
        let now = self.cache_clock();
        let entry = self.cache.clips.get_mut(key)?;
        entry.last_use = now;
        self.cache.hits = self.cache.hits.saturating_add(1);
        Some(entry.clip.clone())
    }

    /// The cache's counters: `(clips, used bytes, hits, loads)`. The probe and the tests read it.
    pub fn cache_stats(&self) -> (usize, usize, u64, u64) {
        (
            self.cache.clips.len(),
            self.cache.used_bytes,
            self.cache.hits,
            self.cache.loads,
        )
    }

    /// Set the sample cache's byte budget and trim to it at once (the engine's `+0x8`, set once
    /// when the sound system opens; ours also lets a test or a low-memory install shrink it).
    pub fn set_sample_cache_bytes(&mut self, bytes: usize) {
        self.cache.budget = bytes;
        self.cache_trim();
    }

    /// [`SoundSystem::play_cue`] that decodes on a thread of its own when the clip is not cached
    /// and an output device is in use (PERF-01-FIRST-61: a cutscene line is 50-120 ms of MP3 decode
    /// on the window thread): `Ok(None)` means the decode was asked for and [`SoundSystem::poll_cue`]
    /// starts the voice when it is done. Offline it plays at once, as `play_cue`.
    pub fn request_cue(&mut self, kind: CueKind, name: &str) -> R<Option<VoiceId>> {
        let key = self.cue_key(kind, name);
        if !self.cues.enabled || self.cache.clips.contains_key(&key) || !self.cues.start() {
            return self.play_cue(kind, name).map(Some);
        }
        let female = self.pc_female;
        let sent = self
            .cues
            .to_worker
            .as_ref()
            .is_some_and(|tx| tx.send((kind, name.to_string(), female)).is_ok());
        if !sent {
            return self.play_cue(kind, name).map(Some);
        }
        Ok(None)
    }

    /// The voice of a [`SoundSystem::request_cue`] whose decode finished (`None` while it runs).
    pub fn poll_cue(&mut self) -> Option<(String, R<VoiceId>)> {
        let (kind, name, female, clip) = self.cues.from_worker.as_ref()?.try_recv().ok()?;
        let answer = match clip {
            Some(clip) => {
                let previous = std::mem::replace(&mut self.pc_female, female);
                let key = self.cue_key(kind, &name);
                self.pc_female = previous;
                self.cache_insert(key, &clip);
                let mut request = PlayRequest::flat(clip);
                request.bus = bus_of(kind);
                lock(&self.mixer).play(request)
            }
            None => {
                self.missing
                    .insert((kind.label().to_string(), name.trim().to_string()));
                Err(Error::new(ErrorKind::Io)
                    .context(format!("{} cue '{name}' could not be loaded", kind.label())))
            }
        };
        Some((name, answer))
    }

    fn clip_for(&mut self, kind: CueKind, name: &str) -> R<Clip> {
        let pc = kind == CueKind::SpeechPc;
        let key = self.cue_key(kind, name);
        if let Some(clip) = self.cache_get(&key) {
            return Ok(clip);
        }
        let loaded = if pc {
            self.loader.load_pc(self.pc_female, name)
        } else {
            self.loader.load(kind, name)
        };
        let audio = match loaded {
            Ok(audio) => audio,
            Err(e) => {
                self.missing
                    .insert((kind.label().to_string(), name.trim().to_string()));
                // `0x0095BFD0`: the path is asked of the install's file catalogue first, and a
                // path it does not hold plays `sound\dummy_silence.wav` instead. The substitute
                // is a sample-cache entry of its own, so every absent file shares it.
                let Some(substitute) = dummy_silence(kind) else {
                    return Err(e);
                };
                let sub_key = self.cue_key(kind, substitute);
                if let Some(clip) = self.cache_get(&sub_key) {
                    return Ok(clip);
                }
                let Ok(audio) = self.loader.load(kind, substitute) else {
                    return Err(e);
                };
                let Ok(clip) = Clip::from_decoded(&audio) else {
                    return Err(e);
                };
                self.cache_insert(sub_key, &clip);
                return Ok(clip);
            }
        };
        let clip = match Clip::from_decoded(&audio) {
            Ok(clip) => clip,
            Err(e) => {
                self.missing
                    .insert((kind.label().to_string(), name.trim().to_string()));
                return Err(e);
            }
        };
        self.cache_insert(key, &clip);
        Ok(clip)
    }

    /// Play a cue once, 2D, by name (`CueKind` picks the engine's name-to-path rule and the channel
    /// scale: speech takes `VolumeSpeech`, the environment collection `VolumeAtmo`, the rest
    /// `VolumeSFX`).
    pub fn play_cue(&mut self, kind: CueKind, name: &str) -> R<VoiceId> {
        let clip = self.clip_for(kind, name)?;
        let mut request = PlayRequest::flat(clip);
        request.bus = bus_of(kind);
        lock(&self.mixer).play(request)
    }

    /// The cues the loader refused, one entry per `(kind, name)`, in name order. A front prints
    /// these once, so a missing file is reported by name rather than dropped silently.
    pub fn missing_cues(&self) -> Vec<(String, String)> {
        self.missing.iter().cloned().collect()
    }

    /// Which file kind each load came from (`kind:name:format`): the log that proves a cue
    /// played from its `.opus` or from the original MP3.
    pub fn loaded_sources(&self) -> Vec<String> {
        self.loader.sources()
    }

    /// Take the refused cues (the shell reports them).
    pub fn take_missing_cues(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.missing).into_iter().collect()
    }

    /// Play a cue looping (an ambience), 2D. Stop it with [`SoundSystem::stop`].
    pub fn play_cue_looped(&mut self, kind: CueKind, name: &str) -> R<VoiceId> {
        let clip = self.clip_for(kind, name)?;
        let mut request = PlayRequest::flat(clip).looped();
        request.bus = bus_of(kind);
        lock(&self.mixer).play(request)
    }

    /// Play a cue once, 2D, at a voice gain and a stereo balance (`-1` left .. `+1` right): the
    /// environment collection's one-shots (`AIL_set_sample_volume_pan`, SOUND-01-9).
    pub fn play_cue_flat(
        &mut self,
        kind: CueKind,
        name: &str,
        volume: f32,
        pan: f32,
    ) -> R<VoiceId> {
        let clip = self.clip_for(kind, name)?;
        let mut request = PlayRequest::flat_panned(clip, pan).with_volume(volume);
        request.bus = bus_of(kind);
        lock(&self.mixer).play(request)
    }

    /// Play a cue at a world position with the script's default attenuation data
    /// (`Volume 1`, `FallOffMin 15`, `FallOffMax 100`).
    pub fn play_cue_at(&mut self, kind: CueKind, name: &str, position: Vec3) -> R<VoiceId> {
        self.play_cue_at_with(kind, name, position, CueSpatial::default(), false)
    }

    /// Play a cue at a world position with the cue's own `Volume`/`FallOffMin`/`FallOffMax`.
    pub fn play_cue_at_with(
        &mut self,
        kind: CueKind,
        name: &str,
        position: Vec3,
        spatial: CueSpatial,
        looped: bool,
    ) -> R<VoiceId> {
        self.play_cue_at_voiced(kind, name, position, spatial, looped, false)
    }

    /// [`SoundSystem::play_cue_at_with`] with the cue's `DrwSound.lua` `Atmo` flag: a `DrwSound`
    /// cue whose `Atmo` is 1 is built on the ambience channel scale (`VolumeAtmo`,
    /// `CAppSound::PlayDrw` -> `CreateSample3D(path, atmo)`, `0x005BE530`); every other cue on the
    /// effects one. The scale is the option's value **now**, baked into the voice: a later option
    /// change does not reach it (`SOUND-01-32`).
    pub fn play_cue_at_voiced(
        &mut self,
        kind: CueKind,
        name: &str,
        position: Vec3,
        spatial: CueSpatial,
        looped: bool,
        atmo: bool,
    ) -> R<VoiceId> {
        let request = self.world_request(kind, name, position, spatial, looped, atmo)?;
        lock(&self.mixer).play(request)
    }

    /// The request [`SoundSystem::play_cue_at_voiced`] plays.
    pub(crate) fn world_request(
        &mut self,
        kind: CueKind,
        name: &str,
        position: Vec3,
        spatial: CueSpatial,
        looped: bool,
        atmo: bool,
    ) -> R<PlayRequest> {
        if !position.is_finite() {
            return Err(
                Error::new(ErrorKind::Schema).context("play_cue_at: position must be finite")
            );
        }
        let clip = self.clip_for(kind, name)?;
        let key = self.sound_key(kind, name);
        let mut request = PlayRequest::world(clip, position, spatial, self.standard_camera);
        request.looping = looped;
        request.sound_key = Some(key);
        // The cue's own `Atmo` field picks the channel (`0x005BE530`); a cue without it sounds on
        // the effects scale, a loop or not.
        request.bus = if atmo { Bus::Env } else { Bus::Sfx };
        Ok(request)
    }

    /// Play an already-decoded clip (UI beeps, generated sounds).
    pub fn play_clip(&mut self, request: PlayRequest) -> R<VoiceId> {
        lock(&self.mixer).play(request)
    }

    /// Move a world voice (a unit walking).
    pub fn move_voice(&mut self, id: VoiceId, position: Vec3) {
        lock(&self.mixer).set_position(id, position);
    }

    /// Stop a voice.
    pub fn stop(&mut self, id: VoiceId) {
        lock(&self.mixer).stop(id);
    }

    /// Whether a voice is alive.
    pub fn is_playing(&self, id: VoiceId) -> bool {
        lock(&self.mixer).is_playing(id)
    }

    /// Place the listener (the camera / avatar). Left-handed, as `sf_audio::Listener` documents.
    pub fn set_listener(&mut self, listener: Listener) {
        lock(&self.mixer).set_listener(listener);
    }

    /// Place the listener from a position and facing, with `+Y` up.
    pub fn set_listener_pose(&mut self, position: Vec3, forward: Vec3) -> R<()> {
        self.set_listener(Listener::new(position, forward, Vec3::new(0.0, 1.0, 0.0))?);
        Ok(())
    }

    /// Varied sounds (ours, SOUND-01-48): short repeating noises change their pitch slightly.
    pub fn set_varied(&mut self, on: bool) {
        self.varied = on;
    }

    /// The engine's `iCamStd` override (fall-off `10..70`), for cues started from now on.
    pub fn set_standard_camera(&mut self, on: bool) {
        self.standard_camera = on;
    }

    /// Master volume.
    pub fn set_master_volume(&mut self, v: f32) {
        lock(&self.mixer).set_master_volume(v);
    }

    /// The master volume (ROBUST-01-05: 0 while the window is inactive).
    pub fn master_volume(&self) -> f32 {
        lock(&self.mixer).master_volume()
    }

    /// Effects-bus volume: the `VolumeSFX` scale a new sample bakes in (`CSndMain+0x90`).
    pub fn set_sfx_volume(&mut self, v: f32) {
        lock(&self.mixer).set_bus_volume(Bus::Sfx, v);
    }

    /// Ambience-bus volume: the `VolumeAtmo` scale an `Atmo = 1` cue bakes in (`+0x94`,
    /// SOUND-01-32). A cue already built keeps the scale it was created with.
    pub fn set_env_volume(&mut self, v: f32) {
        lock(&self.mixer).set_bus_volume(Bus::Env, v);
    }

    /// Speech volume: the `VolumeSpeech` scale a speech sample bakes in (`+0x8c`) and the streams'
    /// `SpeechVolume` (live for a speech stream, `0x00955270`).
    pub fn set_speech_volume(&mut self, v: f32) {
        lock(&self.mixer).set_bus_volume(Bus::Speech, v);
    }

    /// The `Channels` voice cap on simultaneously playing 3D voices (`0x00954930`).
    pub fn set_world_voice_cap(&mut self, cap: Option<usize>) {
        lock(&self.mixer).set_world_voice_cap(cap);
    }

    /// The 2-D sample pool's size (the Miles budget's half, `0x00954930`); a play into a full pool
    /// is dropped, never stolen from (`0x00954E40`).
    pub fn set_flat_voice_cap(&mut self, cap: usize) {
        lock(&self.mixer).set_flat_voice_cap(cap);
    }

    /// The 2-D sample pool's size in force.
    pub fn flat_voice_cap(&self) -> usize {
        lock(&self.mixer).flat_voice_cap()
    }

    /// The two sample pools' occupancy, `(3D, 2D)`; music streams are in neither.
    pub fn pool_counts(&self) -> (usize, usize) {
        lock(&self.mixer).pool_counts()
    }

    /// The bus a 3-D cue's voice was created on (`Sfx`, `Env` for an `Atmo = 1` cue), for the
    /// tests and the probe.
    pub fn voice_bus(&self, id: VoiceId) -> Option<Bus> {
        lock(&self.mixer).voice_bus(id)
    }

    /// A voice's channel scale, the option's value at its creation (`SOUND-01-32`).
    pub fn voice_channel(&self, id: VoiceId) -> Option<f32> {
        lock(&self.mixer).voice_channel(id)
    }

    /// The `SpeakerType` output layout (`0x00954930`'s `AIL_set_3D_speaker_type`).
    pub fn set_output_layout(&mut self, layout: crate::output::SpeakerType) {
        lock(&self.mixer).set_output_layout(layout);
    }

    /// The 3D voice cap in force (`Channels`), for the scenario probe.
    pub fn world_voice_cap(&self) -> Option<usize> {
        lock(&self.mixer).world_voice_cap()
    }

    /// The output layout in force (`SpeakerType`), for the scenario probe.
    pub fn output_layout(&self) -> crate::output::SpeakerType {
        lock(&self.mixer).output_layout()
    }

    /// Music-bus volume: the streams' `GlobalVolume` (`VolumeMusic`, `CSndMain+0x88`). Streams are
    /// live: `0x00955270` re-applies it to every playing stream.
    pub fn set_music_volume(&mut self, v: f32) {
        lock(&self.mixer).set_bus_volume(Bus::Music, v);
    }

    /// The stream chain's four factors (`SOUND-01-29`), for the probe and the tests.
    pub fn stream_volume(&self) -> StreamVolume {
        lock(&self.mixer).stream_volume()
    }

    /// Where the stream chain's 0.3/s smooth step moves its 2nd volume (`CSndMain+0x98`). No read
    /// engine code writes that target (`SOUND-01-35`); a caller that wants a music fade can.
    pub fn set_stream_second_target(&mut self, target: f32) {
        lock(&self.mixer).set_stream_second_target(target);
    }

    /// A single voice's own gain (a live per-voice multiplier).
    pub fn set_voice_volume(&mut self, id: VoiceId, v: f32) {
        lock(&self.mixer).set_voice_volume(id, v);
    }

    /// Replace the music state (what the game is doing); pending events are kept.
    pub fn set_music_state(&mut self, mut state: MusicState) {
        let pending = std::mem::take(&mut self.director.state_mut().events);
        // The engine's music duck (`0x00954BA0`, called by `CAppSound::Trigger`): the system's
        // stream gain target is half while a game runs or a cutscene is up (SOUND-01-R26-
        // sound26-2). It is set with the state so every caller gets it.
        let duck = music_duck(state.game_running, state.bink_running);
        state.events.splice(0..0, pending);
        *self.director.state_mut() = state;
        lock(&self.mixer).set_stream_second_target(duck);
    }

    /// Edit the music state in place.
    pub fn music_state_mut(&mut self) -> &mut MusicState {
        self.director.state_mut()
    }

    /// Queue a one-shot music event (platform entered, avatar died, ...).
    pub fn push_music_event(&mut self, event: MusicEvent) {
        self.director.state_mut().events.push(event);
    }

    /// The avatar's cell for the music (`SndSetAvatarPosition`, SOUND-01-28): recomputes
    /// the region the director should play a location track for. The shell feeds it every
    /// frame while a game runs, as `CAppSound::Trigger` calls `0x005BCEA0` per frame.
    pub fn set_avatar_position(&mut self, x: i32, y: i32) {
        self.director.set_avatar_position(x, y);
    }

    /// The region the avatar stands in, as its `(OpenerId, LoopId)` pair (the scenario
    /// probe's `music.region`).
    pub fn music_region(&self) -> Option<(u32, u32)> {
        self.director.region()
    }

    /// The track the director is playing (or about to).
    pub fn current_track(&self) -> Option<u32> {
        self.director.current_track()
    }

    /// The music director's clock in milliseconds (the sum of the update deltas taken while the
    /// output was pulling the mixer).
    pub fn music_clock_ms(&self) -> i64 {
        self.now_ms
    }

    /// Advance the music clock by `dt` and run the director. Call once per frame.
    ///
    /// The clock is the mixer's clock (audio20): while no output stream pulls the mixer (audio lost,
    /// or a fresh stream that has not proven it pulls yet) neither the clock nor the director
    /// advances, so a ten-minute loss cannot run the playing track past its end, start transitions
    /// nobody heard or replace the track: it continues exactly where it stopped when the sound
    /// comes back.
    pub fn update(&mut self, dt: Duration) {
        #[cfg(feature = "device")]
        let pulled = self
            .device
            .as_ref()
            .is_none_or(crate::watch::DeviceGuard::is_playing);
        #[cfg(not(feature = "device"))]
        let pulled = true;
        if pulled {
            self.nanos = self.nanos.saturating_add(dt.as_nanos());
            self.now_ms = i64::try_from(self.nanos / 1_000_000).unwrap_or(i64::MAX);
        }
        lock(&self.mixer).pass_locks(dt.as_secs_f32());
        #[cfg(feature = "device")]
        self.watch_device();
        if !pulled {
            return;
        }
        let Self {
            mixer,
            loader,
            director,
            now_ms,
            music,
            ..
        } = self;
        lock(mixer).refresh();
        // The mixer is locked per call, never across a decode: the audio thread must not wait on
        // an MP3 being read.
        let mut io = Io {
            mixer,
            loader: loader.as_mut(),
            loaded: BTreeMap::new(),
            decoder: music,
        };
        director.update(*now_ms, &mut io);
    }

    /// Offline: render `out.len() / 2` stereo `f32` frames.
    pub fn render(&mut self, out: &mut [f32]) {
        lock(&self.mixer).render(out);
    }

    /// Offline: render interleaved stereo `i16`.
    pub fn render_i16(&mut self, out: &mut [i16]) {
        let mut scratch = Vec::new();
        lock(&self.mixer).render_i16(&mut scratch, out);
    }

    /// What the output device has pulled and played since it started (audio17, audio20); `None`
    /// for the offline mixer or while no stream is open.
    #[cfg(feature = "device")]
    pub fn device_report(&self) -> Option<crate::device::DeviceReport> {
        self.device.as_ref().and_then(|guard| guard.report())
    }

    /// A handle to the mixer, for a movie's audio thread (video21): the cutscene's stream then
    /// plays through the game's own mixer, clock and device-loss path.
    pub fn mixer_handle(&self) -> MixerHandle {
        MixerHandle {
            mixer: Arc::clone(&self.mixer),
        }
    }

    /// The voice counters (started, stolen, refused).
    pub fn voice_stats(&self) -> crate::mixer::VoiceStats {
        lock(&self.mixer).voice_stats()
    }

    /// Voices alive.
    pub fn voice_count(&self) -> usize {
        lock(&self.mixer).voice_count()
    }
}

/// Decodes the director's music tracks on a thread of its own (PERF-01-FIRST-61): a track is
/// one whole MP3/Opus file, 0.8-0.9 s of decode, which stalled the window thread at the first
/// in-game frame and at every track change. Only with an output device: the offline mixer (tests,
/// `--no-audio`) decodes where it is asked, so a replay is the same every time.
struct MusicDecoder {
    enabled: bool,
    forker: Option<LoaderMaker>,
    to_worker: Option<std::sync::mpsc::Sender<(u32, String)>>,
    from_worker: Option<std::sync::mpsc::Receiver<(u32, Option<Clip>)>>,
    requested: BTreeSet<u32>,
    ready: BTreeMap<u32, Clip>,
    failed: BTreeSet<u32>,
}

impl MusicDecoder {
    fn new(enabled: bool, loader: &dyn CueLoader) -> Self {
        Self {
            enabled,
            forker: if enabled { loader.forker() } else { None },
            to_worker: None,
            from_worker: None,
            requested: BTreeSet::new(),
            ready: BTreeMap::new(),
            failed: BTreeSet::new(),
        }
    }

    /// The thread, started at the first request.
    fn start(&mut self) -> bool {
        if self.to_worker.is_some() {
            return true;
        }
        let Some(make) = self.forker.take() else {
            return false;
        };
        let (request_tx, request_rx) = std::sync::mpsc::channel::<(u32, String)>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("music-decode".into())
            .spawn(move || {
                let mut loader = make();
                while let Ok((track, file)) = request_rx.recv() {
                    let clip = cue_stem(&file)
                        .and_then(|stem| loader.load(CueKind::Stream, &stem).ok())
                        .and_then(|audio| Clip::from_decoded(&audio).ok());
                    if done_tx.send((track, clip)).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            return false;
        }
        self.to_worker = Some(request_tx);
        self.from_worker = Some(done_rx);
        true
    }

    /// Where `track` stands: the clip when decoded, else asked for.
    fn poll(&mut self, track: u32, file: &str) -> Option<TrackLoad> {
        if !self.enabled || !self.start() {
            return None;
        }
        if let Some(rx) = self.from_worker.as_ref() {
            while let Ok((done, clip)) = rx.try_recv() {
                self.requested.remove(&done);
                match clip {
                    Some(clip) => {
                        self.ready.insert(done, clip);
                    }
                    None => {
                        self.failed.insert(done);
                    }
                }
            }
        }
        if self.failed.remove(&track) {
            return Some(TrackLoad::Failed);
        }
        if self.ready.contains_key(&track) {
            return Some(TrackLoad::Ready(0));
        }
        if self.requested.insert(track) {
            let sent = self
                .to_worker
                .as_ref()
                .is_some_and(|tx| tx.send((track, file.to_string())).is_ok());
            if !sent {
                self.requested.remove(&track);
                return None;
            }
        }
        Some(TrackLoad::Pending)
    }
}

/// Decodes cue clips (cutscene speech) on a thread of its own, with an output device only
/// (PERF-01-FIRST-61; see [`SoundSystem::request_cue`]).
/// A decoded cue from the cue thread: kind, name, the avatar's sex at the request, the clip.
type CueDone = (CueKind, String, bool, Option<Clip>);

struct CueDecoder {
    enabled: bool,
    forker: Option<LoaderMaker>,
    to_worker: Option<std::sync::mpsc::Sender<(CueKind, String, bool)>>,
    from_worker: Option<std::sync::mpsc::Receiver<CueDone>>,
}

impl CueDecoder {
    fn new(enabled: bool, loader: &dyn CueLoader) -> Self {
        Self {
            enabled,
            forker: if enabled { loader.forker() } else { None },
            to_worker: None,
            from_worker: None,
        }
    }

    fn start(&mut self) -> bool {
        if self.to_worker.is_some() {
            return true;
        }
        let Some(make) = self.forker.take() else {
            return false;
        };
        let (request_tx, request_rx) = std::sync::mpsc::channel::<(CueKind, String, bool)>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("cue-decode".into())
            .spawn(move || {
                let mut loader = make();
                while let Ok((kind, name, female)) = request_rx.recv() {
                    let loaded = if kind == CueKind::SpeechPc {
                        loader.load_pc(female, &name)
                    } else {
                        loader.load(kind, &name)
                    };
                    let clip = loaded
                        .ok()
                        .and_then(|audio| Clip::from_decoded(&audio).ok());
                    if done_tx.send((kind, name, female, clip)).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            return false;
        }
        self.to_worker = Some(request_tx);
        self.from_worker = Some(done_rx);
        true
    }
}

struct Io<'a> {
    mixer: &'a Mutex<Mixer>,
    loader: &'a mut dyn CueLoader,
    loaded: BTreeMap<u32, Clip>,
    decoder: &'a mut MusicDecoder,
}

impl MusicIo for Io<'_> {
    fn track_load(&mut self, track: u32, file: &str) -> TrackLoad {
        match self.decoder.poll(track, file) {
            Some(TrackLoad::Ready(_)) => match self.decoder.ready.remove(&track) {
                Some(clip) => {
                    let length = clip.length_ms();
                    self.loaded.insert(track, clip);
                    TrackLoad::Ready(length)
                }
                None => TrackLoad::Failed,
            },
            Some(other) => other,
            None => match self.track_length_ms(track, file) {
                Some(length) => TrackLoad::Ready(length),
                None => TrackLoad::Failed,
            },
        }
    }

    fn track_length_ms(&mut self, track: u32, file: &str) -> Option<i64> {
        let stem = cue_stem(file)?;
        let audio = self.loader.load(CueKind::Stream, &stem).ok()?;
        let clip = Clip::from_decoded(&audio).ok()?;
        let len = clip.length_ms();
        self.loaded.insert(track, clip);
        Some(len)
    }

    fn start(&mut self, spec: &StartSpec) -> Option<VoiceId> {
        let StartSpec {
            track,
            delay_ms,
            skip_ms,
            volume,
            initial_envelope,
            fades,
        } = spec;
        let (track, delay_ms, skip_ms, volume, initial_envelope) =
            (*track, *delay_ms, *skip_ms, *volume, *initial_envelope);
        let clip = self.loaded.remove(&track)?;
        let mut mixer = lock(self.mixer);
        let rate = u64::from(clip.rate());
        let mut request = PlayRequest::flat(clip);
        request.bus = Bus::Music;
        request.volume = volume;
        request.envelope = initial_envelope;
        request.delay_frames = mixer.ms_to_frames(delay_ms);
        request.skip_frames = u64::try_from(skip_ms).unwrap_or(0).saturating_mul(rate) / 1000;
        let id = mixer.play(request).ok()?;
        for f in fades {
            let at = mixer.ms_to_frames(delay_ms.saturating_add(f.delay_ms));
            let dur = mixer.ms_to_frames(f.duration_ms);
            mixer.fade(id, at, dur, f.to, false);
        }
        Some(id)
    }

    fn fade(&mut self, voice: VoiceId, delay_ms: i64, duration_ms: i64, to: f32, stop: bool) {
        let mut mixer = lock(self.mixer);
        let at = mixer.ms_to_frames(delay_ms);
        let dur = mixer.ms_to_frames(duration_ms);
        mixer.fade(voice, at, dur, to, stop);
    }

    fn is_playing(&self, voice: VoiceId) -> bool {
        lock(self.mixer).is_playing(voice)
    }
}

#[cfg(test)]
mod tests {
    use super::music_duck;

    /// The engine's duck is a two-step: half while a game or a cutscene runs, full in the menu
    /// (`0x00954BA0`; SOUND-01-38).
    #[test]
    fn the_music_duck_is_the_engines_two_step() {
        assert_eq!(music_duck(false, false), 1.0);
        assert_eq!(music_duck(true, false), 0.5);
        assert_eq!(music_duck(false, true), 0.5);
        assert_eq!(music_duck(true, true), 0.5);
    }
}
