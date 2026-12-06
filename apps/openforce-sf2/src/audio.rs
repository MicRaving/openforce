// SPDX-License-Identifier: GPL-3.0-or-later
//! Speech and ambience in the SF2 window: the world's spoken lines, their voice files, the
//! one-voice queue, and the map's atmosphere zones.
//!
//! The app hands [`Audio`] the lines the world records ([`sf2_game::Cutscenes::lines`]) once per
//! 100 ms tick and lets it start them. Three rules meet here, each one an entry of
//! `docs/spec/SF2-AUDIO.md`:
//!
//! * **The voice file.** A `Say`/`OutCry` line's text tag is its file, lower-cased
//!   (`SF2-AUDIO-SPEECH-PATH`). A `CutsceneSay` line's text tag is the map's short developer key
//!   (`Bor0`); the voice file is the take name the developer entry names, lower-cased
//!   (`p301_cut_01intro_t001_bor.mp3`, `SF2-AUDIO-SPEECH-CUTSCENE`). The world keeps no speaker
//!   sex, so the plain folder is tried first, then `male/`, then `female/` (a stated stand-in,
//!   `SF2-AUDIO-SPEECH-SEX`).
//! * **One voice at a time.** [`sf2_audio::speech::SpeechScheduler`] queues a line during the
//!   running one's latch and starts it after the clip plus 0.5 s (`SF2-AUDIO-SPEECH-ONE-VOICE`).
//! * **The output.** A normal run opens the default device through
//!   [`sf_sound::SoundSystem::with_device`], the way `apps/openforce` opens it, and plays each
//!   line with [`sf_sound::SoundSystem::play_clip`] on the speech bus. A scripted run (a scenario)
//!   creates **no** system: it resolves and times the same lines through a null path, so a capture
//!   stays deterministic (`SF2-AUDIO-SPEECH-WINDOW`).
//!
//! **Ambience** is the map's chunk-1010 zones (`SF2-AUDIO-ATMO-ZONE`): the listener at the avatar,
//! the world's time of day (`sf2_game::daytime`, `SF2-AUDIO-ATMO-DAY`), the zone hit tests, the
//! span window's day/night pair and the weighted pick all live in [`sf2_audio::ambience`]. This
//! module owns the state around it: the install's [`SoundLibrary`] (the sets and their weights),
//! the map's [`Ambience`] and the ambience's own [`Rng`] - **not** the simulation's stream, so a
//! replay's sim state cannot depend on when the audio asked for a draw. The day fraction is the
//! **world's** (`World::day_time`, `SF2-WORLD-DAYTIME`): the app passes it in, so the audio has no
//! clock of its own and a save resumes at its hour. A script's `AtmoZoneChangeType` overrides the
//! map's sets through [`Audio::atmo_override`] (`SF2-AUDIO-ATMO-ZONE`).
//! The two voices a set starts (one mono variant at the zone, its stereo bed) go through
//! [`sf_sound::PlayRequest`]; the cue source [`Sf2Cues`] resolves the install-relative paths the
//! sets name, which `sf-audio`'s own name rules do not express (`SF2-AUDIO-SETS-PATH`).
//!
//! **Music** is the map's own pair and chunk-1011 zones (`SF2-AUDIO-MUSIC-*`), the engine's fight,
//! death, menu and cutscene tracks and the cross-fade table: the rules live in
//! [`sf2_audio::music`], and this module is the one that plays them - it keeps the map's [`Music`],
//! the [`Director`] and the music's own [`Rng`], hands the director one [`music::Frame`] per tick
//! and starts the track a [`music::Change`] names. The day fraction is the same `DayTime` the
//! ambience reads, so the day clock has one reader in this file. A scripted run makes the same
//! decisions and starts no voice (`SF2-AUDIO-SPEECH-WINDOW`'s rule for the whole module).
//!
//! **The cross-fade.** A change names the table's fade (`SF2-AUDIO-XFADE`); `sf-sound` exposes no
//! public per-voice fade (`Mixer::fade` belongs to its own SF1 stream director), so the window
//! stops the old voice and starts the new one in the same tick - a cut, stated in
//! `SF2-AUDIO-MUSIC-XFADE`.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use sf2_audio::ambience::{self, Ambience};
use sf2_audio::bus::read_cross_fade_durations;
use sf2_audio::cutscene::{self, CutsceneText};
use sf2_audio::music::{self, Director, Fighting, Frame, Music};
use sf2_audio::speech::{self, Latch, Sex, SpeechResolver, SpeechScheduler};
use sf2_audio::{CrossFadeDurations, SoundLibrary, SoundPath};
use sf2_game::{Rng, SpeechKind, SpeechLine};
use sf2_map::Map;
use sf2_pak::ProductMount;
use sf_audio::{CueKind, DecodedAudio};
use sf_core::error::{Error, ErrorKind, R};
use sf_sound::{
    Bus, Clip, CueLoader, PlayRequest, SoundConfig, SoundSystem, StreamLibrary, VoiceId,
};

/// What the audio side has done, for a probe, a log or a test.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioProbe {
    /// Every line the world recorded and this module was handed.
    pub requested: u64,
    /// The lines whose voice file answered and decoded.
    pub resolved: u64,
    /// The lines no voice file answered for (they hold the script for the engine's default).
    pub unvoiced: u64,
    /// The lines whose voice started (silent in a scripted run).
    pub started: u64,
    /// The voice files that resolved but whose clip could not be built.
    pub undecoded: u64,
    /// The mount key of the voice that plays now, empty when silent.
    pub playing: String,
    /// The lines waiting for the voice.
    pub waiting: usize,
    /// Whether a device is open (false for a scripted run).
    pub device: bool,
    /// The mount key of the last voice that resolved.
    pub last_voice: String,
    /// The cutscene entries the map's developer file lists.
    pub cutscene_entries: usize,
    /// The `atmoSet` the ambience plays now (empty when none does or the run is silent).
    pub ambient_set: String,
    /// The zone that set came from (`None`: the world's own day/night pair).
    pub ambient_zone: Option<usize>,
    /// The world's hour of day, `0.0 … 24.0`.
    pub day_hour: f32,
    /// The track the music plays now (empty when nothing does).
    pub music_track: String,
    /// The loop that follows the playing opening jingle, while one waits.
    pub music_follow: String,
    /// The zone the playing track came from (`None`: the map's own track).
    pub music_zone: Option<usize>,
    /// The cross-fade the table gave the last change, in milliseconds.
    pub music_fade_ms: u32,
    /// The category the playing track started under (`SF2-AUDIO-MUSIC-EVENTS`).
    pub music_category: String,
    /// Whether a spoken line ducked the music.
    pub music_ducked: bool,
    /// The cutscene's own track while a scene runs (empty outside one).
    pub music_scene: String,
}

/// The install's sound files as a cue source: an SF2 set names a path relative to the install
/// root (`./base/sound/…`, `addon1/sound/…`), which this resolves through a product's mount and
/// decodes (`SF2-AUDIO-SETS-PATH`). Only ambience is wired to it so far.
///
/// The mixer's loader must be `Send`, so this opens its own mount of the same product and root
/// instead of sharing the window's `Rc` (the mount reads each archive's directory once, and only
/// file lookups follow).
#[derive(Debug)]
struct Sf2Cues {
    mount: Option<ProductMount>,
}

impl CueLoader for Sf2Cues {
    fn load(&mut self, _kind: CueKind, name: &str) -> R<DecodedAudio> {
        let key = SoundPath::new(name).key();
        let Some(mount) = self.mount.as_ref() else {
            return Err(Error::new(ErrorKind::Io)
                .context(format!("sf2 sound: {key}: the install did not mount again")));
        };
        let bytes = mount.read(&key).map_err(|error| {
            Error::new(ErrorKind::Io).context(format!("sf2 sound: {key}: {error}"))
        })?;
        sf_audio::decode(&bytes).map_err(|error| {
            Error::new(ErrorKind::Io).context(format!("sf2 sound: {key}: {error}"))
        })
    }
}

/// A second mount of the same product and root, for the mixer's `Send` loader (the window keeps
/// its own `Rc` mount).
fn reopened_mount(mount: &ProductMount, notes: &mut Vec<String>) -> Option<ProductMount> {
    match ProductMount::open(mount.product(), mount.root()) {
        Ok(own) => Some(own),
        Err(error) => {
            notes.push(format!("sound: the cue source did not mount: {error}"));
            None
        }
    }
}

/// The ambience voices that play for one set.
#[derive(Debug, Clone, Default)]
struct Sounding {
    /// The zone the set came from; `None` is the world's own pair.
    zone: Option<usize>,
    /// The `atmoSet` path.
    set: String,
    /// The mono variant's looping voice.
    voice: Option<VoiceId>,
    /// The stereo bed's looping voice.
    bed: Option<VoiceId>,
}

/// The music the director chose and what plays for it.
#[derive(Debug, Clone, Default)]
struct MusicSounding {
    /// The track the director chose (the opening when the record has one).
    track: String,
    /// The zone that track came from; `None` is the map's own track.
    zone: Option<usize>,
    /// The voice that plays.
    voice: Option<VoiceId>,
    /// The loop that starts once the opening's clip has played out: its path and the tick.
    follow: Option<(String, u64)>,
    /// The category of the last change (`SF2-AUDIO-MUSIC-EVENTS`).
    category: String,
    /// The table's cross-fade for it, in milliseconds.
    fade_ms: u32,
}

/// The window's audio: the installed voice tree, the map's cutscene takes and ambience, and the
/// queues that play them.
pub struct Audio {
    mount: Rc<ProductMount>,
    /// The device output; `None` is a scripted run (lines are resolved and timed, not played).
    system: Option<SoundSystem>,
    /// The install's sound documents: the atmo sets and their variant weights.
    library: SoundLibrary,
    /// The resolved cue source the ambience decodes through (the system owns its own copy).
    cues: Sf2Cues,
    scheduler: SpeechScheduler,
    cutscene: CutsceneText,
    /// The current map, as the campaign names it.
    map: String,
    /// The current map's atmosphere zones and the world record's day/night pair.
    ambience: Option<Ambience>,
    /// The day fraction the world last reported (`World::day_time`, `SF2-WORLD-DAYTIME`): the
    /// audio keeps no clock, it is handed the simulation's.
    day_fraction: f32,
    /// The ambience's own random stream: the simulation's is never consumed by audio.
    ambient_rng: Rng,
    /// The set that plays now, if any.
    ambient: Option<Sounding>,
    /// The current map's music zones and the world record's own pair.
    music: Option<Music>,
    /// The music state machine (`SF2-AUDIO-MUSIC-EVENTS`).
    music_director: Director,
    /// The music director's own random stream: the ambience's and the sim's stay untouched.
    music_rng: Rng,
    /// The install's music cross-fade table (`SF2-AUDIO-XFADE`).
    music_table: CrossFadeDurations,
    /// Whether the add-on's music layer is mounted (the third and fourth fight picks).
    music_addon: bool,
    /// What the music plays now.
    music_sounding: MusicSounding,
    /// The running cutscene's track (`""` for a scene that began without music).
    music_scene: Option<String>,
    /// The death melody's own voice, played over the music (`src: 0x00783A60`).
    music_death: Option<VoiceId>,
    /// The clip of every voice that resolved, by the mount key it came from.
    clips: BTreeMap<String, Clip>,
    notes: Vec<String>,
    requested: u64,
    resolved: u64,
    unvoiced: u64,
    started: u64,
    undecoded: u64,
    last_voice: String,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("device", &self.system.is_some())
            .field("map", &self.map)
            .field("cutscene_entries", &self.cutscene.len())
            .finish_non_exhaustive()
    }
}

impl Audio {
    /// Open the output unless `silent` (a scripted run), over the product's mount. A device that
    /// will not open is reported in the notes and the run goes on silent.
    #[must_use]
    pub fn open(mount: Rc<ProductMount>, silent: bool) -> Self {
        let mut notes = Vec::new();
        let library = SoundLibrary::read(mount.mount());
        if !library.failed.is_empty() {
            notes.push(format!(
                "sound: {} document(s) did not read, first: {:?}",
                library.failed.len(),
                library.failed.first()
            ));
        }
        let cues = Sf2Cues {
            mount: reopened_mount(&mount, &mut notes),
        };
        // The music cross-fade table and whether the add-on's music layer is mounted: both are
        // data the director needs, read once here (`SF2-AUDIO-XFADE`, `SF2-AUDIO-MUSIC-EVENTS`).
        let music_table = match mount.read("base/sound/crossfadedurationtable.xml") {
            Ok(bytes) => match read_cross_fade_durations(&bytes) {
                Ok(table) => table,
                Err(error) => {
                    notes.push(format!("music: the cross-fade table: {error}"));
                    CrossFadeDurations::default()
                }
            },
            Err(error) => {
                notes.push(format!("music: the cross-fade table: {error}"));
                CrossFadeDurations::default()
            }
        };
        let music_addon = mount.mount().keys().into_iter().any(|key| {
            key.eq_ignore_ascii_case("addon1\\sound\\00_music\\ds_09_battle_the_evil.mp3")
        });
        let system = if silent {
            None
        } else {
            match SoundSystem::with_device(
                SoundConfig::default(),
                Box::new(Sf2Cues {
                    mount: reopened_mount(&mount, &mut notes),
                }),
                StreamLibrary::default(),
            ) {
                Ok(mut system) => {
                    notes.append(&mut system.take_notes());
                    Some(system)
                }
                Err(error) => {
                    notes.push(format!("speech: no output device: {error}"));
                    None
                }
            }
        };
        Self {
            mount,
            system,
            library,
            cues,
            scheduler: SpeechScheduler::new(),
            cutscene: CutsceneText::new(),
            map: String::new(),
            ambience: None,
            day_fraction: 0.0,
            ambient_rng: Rng::stand_in(),
            ambient: None,
            music: None,
            music_director: Director::new(),
            music_rng: Rng::stand_in(),
            music_table,
            music_addon,
            music_sounding: MusicSounding::default(),
            music_scene: None,
            music_death: None,
            clips: BTreeMap::new(),
            notes,
            requested: 0,
            resolved: 0,
            unvoiced: 0,
            started: 0,
            undecoded: 0,
            last_voice: String::new(),
        }
    }

    /// A new world is on the stage: drop the old map's cutscene takes and the lines still queued.
    /// The clock is the world's (`SF2-WORLD-DAYTIME`), so there is none to reset here.
    pub fn reset(&mut self) {
        self.scheduler = SpeechScheduler::new();
        self.clips.clear();
        self.cutscene = CutsceneText::new();
        self.map.clear();
        self.ambience = None;
        self.ambient = None;
        self.stop_music();
        self.music = None;
        self.music_director.reset();
        self.music_scene = None;
        self.music_sounding = MusicSounding::default();
    }

    /// Take the map the campaign is on: read its `dialog\cutscenetext.lua`, the developer file
    /// that names a cutscene line's take (`SF2-AUDIO-SPEECH-CUTSCENE`), its atmosphere zones
    /// (`SF2-AUDIO-ATMO-ZONE`) and its music zones and own track pair (`SF2-AUDIO-MUSIC-ZONE`,
    /// `-WORLD`).
    pub fn set_map(&mut self, map: &str) {
        self.map = map.to_string();
        match CutsceneText::read(self.mount.mount(), map) {
            Ok(text) => self.cutscene = text,
            Err(why) => {
                self.cutscene = CutsceneText::new();
                self.note(why);
            }
        }
        self.stop_music();
        self.music_director.reset();
        self.ambience = None;
        self.music = None;
        let bytes = match self.mount.read(map) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.note(format!("sound: {map}: {error}"));
                return;
            }
        };
        let parsed = match Map::parse(&bytes) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.note(format!("sound: {map}: {error}"));
                return;
            }
        };
        match Ambience::read(&parsed) {
            Ok(ambience) => self.ambience = Some(ambience),
            Err(error) => self.note(format!("ambience: {map}: {error}")),
        }
        match Music::read(&parsed) {
            Ok(music) => self.music = Some(music),
            Err(error) => self.note(format!("music: {map}: {error}")),
        }
    }

    /// The **9050** key of a cutscene line's take (`P301_CUT_01INTRO_T001_BOR`), whose record is
    /// the line's display text. `None` for a tag the map's developer file does not list.
    #[must_use]
    pub fn text_key(&self, text_tag: &str) -> Option<String> {
        let line = self.cutscene.entry(text_tag)?;
        cutscene::text_key(&self.map, line)
    }

    /// Hand one line from the world to the queue. A line whose voice starts at once is played
    /// here; one during another's latch waits for [`Self::advance`].
    pub fn request(&mut self, line: &SpeechLine, now: u64) {
        self.requested = self.requested.saturating_add(1);
        let voice_tag = self.voice_tag(line);
        let found = voice_tag.and_then(|tag| self.voice(&tag));
        let (path, ticks, clip) = match found {
            Some((path, voice)) => {
                let ticks = voice.ticks();
                match Clip::from_decoded(voice.audio()) {
                    Ok(clip) => (path, ticks, Some(clip)),
                    Err(error) => {
                        self.undecoded = self.undecoded.saturating_add(1);
                        self.note(format!("speech: {path}: {error}"));
                        (path, speech::no_clip_ticks(), None)
                    }
                }
            }
            None => {
                self.unvoiced = self.unvoiced.saturating_add(1);
                (String::new(), speech::no_clip_ticks(), None)
            }
        };
        if !path.is_empty() {
            self.resolved = self.resolved.saturating_add(1);
            self.last_voice.clone_from(&path);
            if let Some(clip) = clip {
                self.clips.insert(path.clone(), clip);
            }
        }
        let latch = Latch {
            tag: line.text_tag.clone(),
            path,
            ticks,
        };
        if self.scheduler.request(latch.clone(), now) {
            self.play(&latch);
        }
    }

    /// Move the queue to tick `now`, starting every line the running latch has freed.
    pub fn advance(&mut self, now: u64) {
        while let Some(latch) = self.scheduler.advance(now) {
            self.play(&latch);
        }
        // The chapter is over: nothing waits and nothing plays, so the decoded clips can go.
        if self.scheduler.playing().is_none() && self.scheduler.waiting() == 0 {
            self.clips.clear();
        }
    }

    /// Advance the device's own clock (the audio thread pulls the mixer; this keeps the music
    /// director's time and drains the device's notes).
    pub fn update(&mut self, elapsed: Duration) {
        let Some(system) = self.system.as_mut() else {
            return;
        };
        system.update(elapsed);
        for note in system.take_notes() {
            self.note(note);
        }
    }

    /// One simulation tick of ambience: `day_fraction` is the **world's** time of day
    /// (`World::day_time`, `SF2-WORLD-DAYTIME`), the zones are tested at `listener` (the avatar;
    /// `None` before one exists), and the set that wins the weighted pick replaces the one that
    /// played (`SF2-AUDIO-ATMO-ZONE`).
    ///
    /// A scripted run records the choice in [`Self::probe`] and starts no voice.
    pub fn ambience_tick(
        &mut self,
        listener: Option<[f32; 3]>,
        day_fraction: f32,
        tick: u64,
        in_cutscene: bool,
    ) {
        self.day_fraction = if day_fraction.is_finite() {
            day_fraction.rem_euclid(1.0)
        } else {
            0.0
        };
        self.music_tick(listener, tick, in_cutscene);
        let Some(listener) = listener else {
            return;
        };
        if self.ambience.is_none() {
            return;
        }
        let draw = u32::from(self.ambient_rng.draw(u16::MAX));
        // The selection borrows the map's zones; take the owned pieces out before the mutable
        // calls that follow.
        let (set, zone, position) = {
            let Some(ambience) = self.ambience.as_ref() else {
                return;
            };
            let selected = ambience.select(&self.library, listener, self.day_fraction, draw);
            (selected.set.to_string(), selected.zone, selected.position)
        };
        if self
            .ambient
            .as_ref()
            .is_some_and(|playing| playing.set == set && playing.zone == zone)
        {
            return;
        }
        self.stop_ambient();
        let Some(data) = self.library.atmo(&set).cloned() else {
            self.note(format!("ambience: {set} is not in the install"));
            self.ambient = Some(Sounding {
                zone,
                set,
                voice: None,
                bed: None,
            });
            return;
        };
        let mut notes = Vec::new();
        let voice_play =
            match ambience::pick_variant(&data, draw >> 8).and_then(|at| data.variants.get(at)) {
                Some(variant) => match self.clip(variant.path.as_str()) {
                    Ok(clip) => Some(ambience::voice_request(clip, variant, position)),
                    Err(error) => {
                        notes.push(format!("ambience: {set}: {error}"));
                        None
                    }
                },
                None => None,
            };
        let bed_play = match data.stereo.as_ref() {
            Some(bed) => match self.clip(bed.as_str()) {
                Ok(clip) => Some(ambience::bed_request(clip, &data)),
                Err(error) => {
                    notes.push(format!("ambience: bed: {error}"));
                    None
                }
            },
            None => None,
        };
        let mut sounding = Sounding {
            zone,
            set: set.clone(),
            voice: None,
            bed: None,
        };
        if let Some(system) = self.system.as_mut() {
            if let Some(request) = voice_play {
                match system.play_clip(request) {
                    Ok(id) => sounding.voice = Some(id),
                    Err(error) => notes.push(format!("ambience: {set}: {error}")),
                }
            }
            if let Some(request) = bed_play {
                match system.play_clip(request) {
                    Ok(id) => sounding.bed = Some(id),
                    Err(error) => notes.push(format!("ambience: bed: {error}")),
                }
            }
        }
        self.ambient = Some(sounding);
        for note in notes {
            self.note(note);
        }
    }

    /// A script's `AtmoZoneChange{Tag, AtmoDay, AtmoNight}` (`CScriptActionAtmoZoneChangeType`,
    /// `SF2-SCRIPT-CMD-ATMOZONE`) replaces the two sets of the zone the map names, so the
    /// ambience picks the script's set from the next tick on. A tag the map has no zone for
    /// changes nothing.
    pub fn atmo_override(&mut self, tag: &str, day: &str, night: &str) {
        let Some(ambience) = self.ambience.as_mut() else {
            return;
        };
        if ambience.change_sets(tag, day, night) == 0 {
            self.note(format!(
                "ambience: {tag} is not a zone of {map}",
                map = self.map
            ));
        }
    }

    /// Stop the voices of the set that played.
    fn stop_ambient(&mut self) {
        let Some(playing) = self.ambient.take() else {
            return;
        };
        let Some(system) = self.system.as_mut() else {
            return;
        };
        for id in [playing.voice, playing.bed].into_iter().flatten() {
            system.stop(id);
        }
    }

    /// Decode one install-relative sound file the sets name.
    fn clip(&mut self, path: &str) -> R<Clip> {
        let audio = self.cues.load(CueKind::Environment, path)?;
        Clip::from_decoded(&audio).map_err(|error| {
            Error::new(ErrorKind::Io).context(format!("sf2 sound: {path}: {error}"))
        })
    }

    /// The cutscene's own track, as `CutsceneBegin{MusicFile}` handed it to the world
    /// (`SF2-CUT-MUSIC`). The empty string is a scene that began without music, which leaves the
    /// map's track alone.
    pub fn scene_music(&mut self, track: &str) {
        self.music_scene = Some(track.to_string());
        self.note(format!("music: the cutscene plays {track:?}"));
    }

    /// One tick of the music director (`SF2-AUDIO-MUSIC-*`): the map's own track or the zone's,
    /// the fight rule, the death melody and the scene's own track, with the map's clock as the
    /// battle cooldown's time base and the same `DayTime` the ambience reads.
    ///
    /// The fight rule needs the combat system's two team records, and the death melody a death
    /// event; the world exposes neither yet, so both reach the director empty here and the rule is
    /// proven by `sf2_audio::music`'s tests (backlog: `SF2-AUDIO-MUSIC-EVENTS`).
    fn music_tick(&mut self, listener: Option<[f32; 3]>, tick: u64, in_cutscene: bool) {
        // The loop that follows a zone's opening starts when the opening's clip has played out.
        if let Some((path, at)) = self.music_sounding.follow.clone() {
            if tick >= at {
                self.music_sounding.follow = None;
                self.start_music_voice(&path, true);
            }
        }
        let Some(listener) = listener else {
            return;
        };
        let Some(music) = self.music.as_ref() else {
            return;
        };
        let draw = u32::from(self.music_rng.draw(u16::MAX));
        let selection = music.select(listener, self.day_fraction, draw);
        let scene = in_cutscene.then(|| self.music_scene.clone().unwrap_or_default());
        let speaking = self.scheduler.playing().is_some();
        let change = {
            let frame = Frame {
                now: tick as f64 * 0.1,
                selection: &selection,
                // No world query for the two team records yet (see the note above).
                fighting: Fighting::None,
                death: None,
                scene: scene.as_deref(),
                addon: self.music_addon,
                draw,
                table: &self.music_table,
                speaking,
            };
            self.music_director.tick(&frame)
        };
        if let Some(change) = change {
            self.apply_music(&change, selection.zone, tick);
        }
        // A spoken line ducks the music (`src: 0x00494E40`; the amount is the stated stand-in).
        let gain = music::gain(self.music_director.ducked());
        if let Some(system) = self.system.as_mut() {
            system.set_music_volume(gain);
        }
    }

    /// Carry out one director decision: stop what plays, then start the track (and remember the
    /// loop that follows an opening jingle).
    fn apply_music(&mut self, change: &music::Change, zone: Option<usize>, tick: u64) {
        if change.one_shot {
            // The death melody plays over the music and leaves the state alone
            // (`src: 0x00783A60 [decomp]`).
            let Some(track) = change.track.clone() else {
                return;
            };
            if self.system.is_none() {
                return;
            }
            match self.clip(&track) {
                Ok(clip) => {
                    let Some(system) = self.system.as_mut() else {
                        return;
                    };
                    if let Some(old) = self.music_death.take() {
                        system.stop(old);
                    }
                    let mut request = PlayRequest::flat(clip);
                    request.bus = Bus::Music;
                    match system.play_clip(request) {
                        Ok(id) => self.music_death = Some(id),
                        Err(error) => self.note(format!("music: {track}: {error}")),
                    }
                }
                Err(error) => self.note(format!("music: {track}: {error}")),
            }
            return;
        }
        self.stop_music();
        self.music_sounding = MusicSounding {
            track: change.track.clone().unwrap_or_default(),
            zone: if change.track.is_some() { zone } else { None },
            category: format!("{:?}", change.category),
            fade_ms: change.fade_ms,
            ..MusicSounding::default()
        };
        // A scripted run keeps the decision (the probe reports the sequence) and decodes nothing.
        if self.system.is_none() {
            return;
        }
        let Some(track) = change.track.clone() else {
            return;
        };
        let Some(follow) = change.follow.clone() else {
            // The track itself loops (the map's own, a zone's loop, a fight or scene track).
            self.start_music_voice(&track, true);
            return;
        };
        // A zone's opening jingle: play it once and schedule the loop after its own length.
        let length = match self.clip(&track) {
            Ok(clip) => Some(clip.length_ms().max(0) as u64),
            Err(error) => {
                self.note(format!("music: {track}: {error}"));
                None
            }
        };
        self.start_music_voice(&track, false);
        if let Some(length) = length {
            let at = tick
                .saturating_add(length / 100)
                .max(tick.saturating_add(1));
            self.music_sounding.follow = Some((follow, at));
        }
    }

    /// Start one music track: a flat voice on the music bus, looped or once.
    fn start_music_voice(&mut self, path: &str, looping: bool) {
        if self.system.is_none() {
            // A scripted run starts no voice and decodes nothing.
            return;
        }
        let clip = match self.clip(path) {
            Ok(clip) => clip,
            Err(error) => {
                self.note(format!("music: {path}: {error}"));
                return;
            }
        };
        let Some(system) = self.system.as_mut() else {
            return;
        };
        if let Some(old) = self.music_sounding.voice.take() {
            system.stop(old);
        }
        let mut request = PlayRequest::flat(clip);
        request.bus = Bus::Music;
        if looping {
            request = request.looped();
        }
        match system.play_clip(request) {
            Ok(id) => self.music_sounding.voice = Some(id),
            Err(error) => self.note(format!("music: {path}: {error}")),
        }
    }

    /// Stop the music's voices and forget the track that played.
    fn stop_music(&mut self) {
        let voice = self.music_sounding.voice.take();
        self.music_sounding = MusicSounding::default();
        let Some(system) = self.system.as_mut() else {
            return;
        };
        if let Some(id) = voice {
            system.stop(id);
        }
        if let Some(id) = self.music_death.take() {
            system.stop(id);
        }
    }

    /// What the audio side has done.
    #[must_use]
    pub fn probe(&self) -> AudioProbe {
        AudioProbe {
            requested: self.requested,
            resolved: self.resolved,
            unvoiced: self.unvoiced,
            started: self.started,
            undecoded: self.undecoded,
            playing: self
                .scheduler
                .playing()
                .map(|latch| latch.path.clone())
                .filter(|path| !path.is_empty())
                .unwrap_or_default(),
            waiting: self.scheduler.waiting(),
            device: self.system.is_some(),
            last_voice: self.last_voice.clone(),
            cutscene_entries: self.cutscene.len(),
            ambient_set: self
                .ambient
                .as_ref()
                .map(|playing| playing.set.clone())
                .unwrap_or_default(),
            ambient_zone: self.ambient.as_ref().and_then(|playing| playing.zone),
            day_hour: self.day_fraction * 24.0,
            music_track: self.music_sounding.track.clone(),
            music_follow: self
                .music_sounding
                .follow
                .as_ref()
                .map(|(path, _)| path.clone())
                .unwrap_or_default(),
            music_zone: self.music_sounding.zone,
            music_fade_ms: self.music_sounding.fade_ms,
            music_category: self.music_sounding.category.clone(),
            music_ducked: self.music_director.ducked(),
            music_scene: self
                .music_director
                .playing()
                .filter(|playing| matches!(playing.category, sf2_audio::SoundCategory::CutScene))
                .map(|playing| playing.track.clone())
                .unwrap_or_default(),
        }
    }

    /// The log lines since the last call: the device's own, and every line that did not resolve.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The voice tag a line is resolved as: the text tag itself, or the cutscene take's stem.
    fn voice_tag(&self, line: &SpeechLine) -> Option<String> {
        match line.kind {
            SpeechKind::CutSceneSay => match self.cutscene.entry(&line.text_tag) {
                Some(entry) => cutscene::voice_stem(&self.map, entry),
                // A mod (or a newer script) may pass the take name itself, which needs no entry.
                None => Some(line.text_tag.clone()),
            },
            SpeechKind::Say | SpeechKind::OutCry => Some(line.text_tag.clone()),
        }
    }

    /// The decoded voice a tag answers with. The speaker's sex is not in the world, so the plain
    /// folder comes first, then `male/`, then `female/` (SF2-AUDIO-SPEECH-SEX).
    fn voice(&self, tag: &str) -> Option<(String, speech::SpeechLine)> {
        let resolver = SpeechResolver::for_product(&self.mount);
        for sex in [None, Some(Sex::Male), Some(Sex::Female)] {
            if let Ok(line) = resolver.line(tag, sex) {
                return Some((line.path().to_string(), line));
            }
        }
        None
    }

    /// Start one line's voice, when there is a device and a clip for it.
    fn play(&mut self, latch: &Latch) {
        self.started = self.started.saturating_add(1);
        if latch.path.is_empty() {
            return;
        }
        let Some(system) = self.system.as_mut() else {
            return;
        };
        let Some(clip) = self.clips.get(&latch.path).cloned() else {
            return;
        };
        let request = speech::play_request(clip);
        if let Err(error) = system.play_clip(request) {
            self.note(format!("speech: {}: {error}", latch.path));
        }
    }

    fn note(&mut self, what: String) {
        eprintln!("openforce-sf2: {what}");
        if self.notes.len() < 256 {
            self.notes.push(what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pure tags of a cutscene line are covered by `sf2_audio::cutscene`'s own tests; here only
    /// the probe's shape is checked without an install.
    #[test]
    fn an_empty_probe_says_nothing_plays() {
        let probe = AudioProbe::default();
        assert_eq!(probe.requested, 0);
        assert!(!probe.device);
        assert!(probe.playing.is_empty());
    }
}
