// SPDX-License-Identifier: GPL-3.0-or-later
//! Speech lines: the dialog tag's voice file, the line's length, and the one-voice queue.
//!
//! A line reaches this module as a **dialog tag** - `P301_DLG_EINAR_001PC` in a `Say` call, the
//! `TextTag` of a `CutsceneSay` - and leaves it as a decoded clip plus the number of 0.1 s ticks
//! the script is held. Three rules decide that, and each one is an entry of
//! `docs/spec/SF2-AUDIO.md`:
//!
//! * **The file is the tag, lower-cased** under `<layer>/sound/speech/`, with the speaker's sex
//!   folder first for a figure: `speech/[male|female/]<tag>.mp3`, probed under `base` and then
//!   under `addon1` (`src: 0x00642090 [decomp]`, literals `0x00C9DEEC`..`0x00C9DEFC`).
//!   SF2-AUDIO-SPEECH-PATH.
//! * **The length is the decoded MP3's own**, plus 0.5 s, latched as
//!   `round((length + 0.5) * 10)` in 0.1 s ticks; a line without a readable clip takes 5.0 s
//!   (`src: 0x00642E10 [decomp]`, `0x008ED8B0`/`0x008ED8F0` open and measure the stream,
//!   `0x00468170`/`0x00468270` store the latch). SF2-AUDIO-SPEECH-PLAY.
//! * **One voice at a time**: while a line's latch runs, the next line is queued and its text is
//!   shown without a voice (`src: 0x00642E10 [decomp]`, `0x00643480` queues it). SF2-AUDIO-SPEECH-ONE-VOICE.
//!
//! The scheduler is pure: it owns no clock, no thread and no device. The app calls
//! [`SpeechScheduler::request`] when a script says a line and [`SpeechScheduler::advance`] once per
//! frame with the current tick; a line it starts is played with
//! [`SpeechSystem::play_clip`](sf_sound::SoundSystem::play_clip) and the [`PlayRequest`] this
//! module builds. `render_line` is the same path without a device, over an
//! [`sf_audio::MemorySink`], which is how the tests prove the rendered length.
//!
//! The speech **language** is its own global setting, separate from the text language (owner
//! decision, `SF2-TEXT-SETTINGS`): it names the voice set the install speaks (`language.xml`).
//! No shipped install adds a per-language folder under `speech/` - the tree is
//! `speech/[male|female/]<tag>.mp3` in every one of Gold, Faith in Destiny and Demons of the Past
//! [data] - so a per-language folder is probed first only when the setting names a language the
//! mount does not install (a stand-in for a mod that ships one; SF2-AUDIO-SPEECH-LANGUAGE).

use std::collections::VecDeque;
use std::fmt;

use sf2_data::text::language::{language_name, LANGUAGE_XML};
use sf2_data::text::SpeechLanguage;
use sf2_pak::{Layer, Mount, ProductMount};

/// The extension a voice file carries (`src: 0x00C9DEFC [data]`).
pub const SPEECH_EXTENSION: &str = ".mp3";

/// The face/morph track that sits beside a voice file with the same stem. Optional: 231 shipped
/// lines have no `.ska` and still play (SF2-AUDIO-SPEECH-SKA).
pub const COMPANION_EXTENSION: &str = ".ska";

/// The length a line takes when no readable clip answers, in seconds
/// (`src: 0x00642E10 [decomp]`).
pub const NO_CLIP_SECONDS: f32 = 5.0;

/// The pause added to every line's clip, in seconds (`src: 0x00642E10 [decomp]`).
pub const LINE_TAIL_SECONDS: f32 = 0.5;

/// The latch's tick rate: `round((length + 0.5) * 10)` is in 0.1 s ticks
/// (`src: 0x00468170`/`0x00468270 [decomp]`).
pub const TICKS_PER_SECOND: u32 = 10;

/// The two roots the engine tries, in its order (`src: 0x00642090 [decomp]`): `base` first,
/// then `addon1`.
const ENGINE_LAYERS: [Layer; 2] = [Layer::Base, Layer::Addon1];

/// The speaker's sex, which picks the voice folder of a figure's line.
///
/// The engine takes it from the figure (`src: 0x00642090 [decomp]`: class word `+8 == 1`, female
/// when the flag word `+0xc4` has bit `0x40`). The world keeps no sex yet, so the caller decides;
/// `None` is a speaker that is not a figure (an object) and has no sex folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sex {
    /// The `male/` folder.
    Male,
    /// The `female/` folder.
    Female,
}

impl Sex {
    /// The folder name the path uses.
    #[must_use]
    pub const fn folder(self) -> &'static str {
        match self {
            Sex::Male => "male",
            Sex::Female => "female",
        }
    }
}

impl fmt::Display for Sex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.folder())
    }
}

/// A line's latch: `round((length + 0.5) * 10)` ticks, never negative.
///
/// `src: 0x00642E10 [decomp]` adds the half second and `0x00468170`/`0x00468270` store
/// `round(duration * 10)`; a missing or unreadable clip takes [`NO_CLIP_SECONDS`] first.
#[must_use]
pub fn latch_ticks(seconds: f32) -> u32 {
    let ticks = (seconds.max(0.0) + LINE_TAIL_SECONDS) * TICKS_PER_SECOND as f32;
    if !ticks.is_finite() {
        return 0;
    }
    ticks.round().clamp(0.0, u32::MAX as f32) as u32
}

/// The latch of a line no clip answers for: the engine's 5.0 s default plus the tail.
#[must_use]
pub fn no_clip_ticks() -> u32 {
    latch_ticks(NO_CLIP_SECONDS)
}

/// One resolved line: its tag, the voice file that answered, the decoded audio and the optional
/// face/morph track beside it.
#[derive(Debug)]
pub struct SpeechLine {
    tag: String,
    path: String,
    audio: sf_audio::DecodedAudio,
    companion: Option<String>,
}

impl SpeechLine {
    /// The dialog tag as the script spelled it.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The mount key the line resolved to (lower case, backslashes).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The decoded clip.
    #[must_use]
    pub fn audio(&self) -> &sf_audio::DecodedAudio {
        &self.audio
    }

    /// The `.ska` beside the voice file, when the install ships one.
    #[must_use]
    pub fn companion(&self) -> Option<&str> {
        self.companion.as_deref()
    }

    /// The decoded clip's own length in seconds (SF2-AUDIO-SPEECH-PLAY).
    #[must_use]
    pub fn seconds(&self) -> f32 {
        let rate = self.audio.sample_rate;
        if rate == 0 {
            return 0.0;
        }
        self.audio.frames as f32 / rate as f32
    }

    /// The line's latch in 0.1 s ticks: its length plus 0.5 s.
    #[must_use]
    pub fn ticks(&self) -> u32 {
        latch_ticks(self.seconds())
    }

    /// The line as the mixer takes it.
    pub fn clip(&self) -> sf_core::error::R<sf_sound::Clip> {
        sf_sound::Clip::from_decoded(&self.audio)
    }

    /// The play request for this line: a one-shot on the speech bus, near-field (the dialog
    /// camera sits close to the speaker; the engine plays the line through the speaker's vis
    /// object, `src: 0x00642E10 [decomp]`).
    pub fn play_request(&self) -> sf_core::error::R<sf_sound::PlayRequest> {
        self.clip().map(play_request)
    }

    /// The scheduler's view of this line: what plays and how long it holds.
    #[must_use]
    pub fn latch(&self) -> Latch {
        Latch {
            tag: self.tag.clone(),
            path: self.path.clone(),
            ticks: self.ticks(),
        }
    }
}

/// A one-shot line request on the speech bus, the shape
/// [`sf_sound::SoundSystem::play_clip`] takes.
#[must_use]
pub fn play_request(clip: sf_sound::Clip) -> sf_sound::PlayRequest {
    sf_sound::PlayRequest {
        bus: sf_sound::Bus::Speech,
        ..sf_sound::PlayRequest::flat(clip)
    }
}

/// Render one line into a sink: the headless path (an [`sf_audio::MemorySink`]) and the shape a
/// device backend uses. Near-field, like [`SpeechLine::play_request`].
pub fn render_line(
    sink: &mut dyn sf_audio::Sink,
    line: &SpeechLine,
) -> sf_core::error::R<sf_audio::PlayReport> {
    sf_audio::play_into(
        sink,
        &line.audio,
        None,
        None,
        sf_audio::PositionalRule::default(),
    )
}

/// The install's speech tree, resolved: `sound/speech/[<sex>/]<tag>.mp3` under each layer, the
/// speaker's folder before the plain one, `base` before `addon1` (`SF2-AUDIO-SPEECH-PATH`).
#[derive(Debug, Clone)]
pub struct SpeechResolver<'m> {
    mount: &'m Mount,
    layers: &'m [Layer],
    installed: SpeechLanguage,
    language: SpeechLanguage,
}

impl<'m> SpeechResolver<'m> {
    /// The engine's own search order: `base`, then `addon1` (`src: 0x00642090 [decomp]`).
    #[must_use]
    pub fn new(mount: &'m Mount) -> Self {
        Self::with_layers(mount, &ENGINE_LAYERS)
    }

    /// A product's slot table as the search order: the stand-in for Faith in Destiny and Demons of
    /// the Past, whose executables name all their layers in one string block but whose *tried*
    /// order was not read (`target/sf2-effort/sf2audioR/REPORT.md` open question 3). The speech
    /// language is the install's own statement ([`SpeechLanguage::installed`]).
    #[must_use]
    pub fn for_product(product: &'m ProductMount) -> Self {
        Self::with_layers(product.mount(), product.layers())
    }

    /// A resolver over a mount with an explicit layer order (the tests use it for the add-ons).
    #[must_use]
    pub fn with_layers(mount: &'m Mount, layers: &'m [Layer]) -> Self {
        let installed = installed_language(mount);
        Self {
            mount,
            layers,
            installed: installed.clone(),
            language: installed,
        }
    }

    /// The language the install's `language.xml` names (`SF2-TEXT-LANGUAGE`).
    #[must_use]
    pub fn installed(&self) -> &SpeechLanguage {
        &self.installed
    }

    /// The speech language the player chose; defaults to the installed one
    /// (`SF2-TEXT-SETTINGS`: speech follows the install).
    #[must_use]
    pub fn language(&self) -> &SpeechLanguage {
        &self.language
    }

    /// Set the speech language (the Options picker is a later UI lane).
    pub fn set_language(&mut self, language: SpeechLanguage) {
        self.language = language;
    }

    /// The candidate mount keys for a tag, in the engine's order.
    ///
    /// Per layer: a per-language folder (only when the setting names a language the mount does not
    /// install), then the speaker's sex folder, then the plain folder. Every key is lower case -
    /// the tags in the scripts are upper case and the shipped files are lower case
    /// (SF2-TEXT-SPEECH), and a mount key is lower case (`SF2-PAK-MOUNT`).
    #[must_use]
    pub fn candidates(&self, tag: &str, sex: Option<Sex>) -> Vec<String> {
        let tag = tag.to_ascii_lowercase();
        let mut out = Vec::with_capacity(self.layers.len() * 4);
        for layer in self.layers {
            let root = format!("{}\\sound\\speech\\", layer.name());
            if self.language != self.installed {
                let language = self.language.as_str().to_ascii_lowercase();
                if let Some(sex) = sex {
                    out.push(format!(
                        "{root}{language}\\{}\\{tag}{SPEECH_EXTENSION}",
                        sex.folder()
                    ));
                }
                out.push(format!("{root}{language}\\{tag}{SPEECH_EXTENSION}"));
            }
            if let Some(sex) = sex {
                out.push(format!("{root}{}\\{tag}{SPEECH_EXTENSION}", sex.folder()));
            }
            out.push(format!("{root}{tag}{SPEECH_EXTENSION}"));
        }
        out
    }

    /// The voice file a tag resolves to, when the install carries one.
    #[must_use]
    pub fn resolve_key(&self, tag: &str, sex: Option<Sex>) -> Option<String> {
        self.candidates(tag, sex)
            .into_iter()
            .find(|key| self.mount.source(key).is_some())
    }

    /// The `.ska` beside the file a tag resolves to, when it ships (SF2-AUDIO-SPEECH-SKA).
    #[must_use]
    pub fn companion_key(&self, tag: &str, sex: Option<Sex>) -> Option<String> {
        let key = self.resolve_key(tag, sex)?;
        let stem = key.strip_suffix(SPEECH_EXTENSION)?;
        let companion = format!("{stem}{COMPANION_EXTENSION}");
        self.mount.source(&companion).is_some().then_some(companion)
    }

    /// Read and decode one line. A tag the install does not ship is a refusal that names the
    /// candidates that were tried, never a silent default.
    pub fn line(&self, tag: &str, sex: Option<Sex>) -> sf_core::error::R<SpeechLine> {
        let candidates = self.candidates(tag, sex);
        let Some(path) = candidates
            .iter()
            .find(|key| self.mount.source(key).is_some())
            .cloned()
        else {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(format!(
                    "speech: no voice file for tag {tag} (tried {})",
                    candidates.join(", ")
                )),
            );
        };
        let bytes = self.mount.read(&path).map_err(|error| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("speech: {path}: {error}"))
        })?;
        let audio = sf_audio::decode(&bytes).map_err(|error| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Parse)
                .context(format!("speech: {path}"))
                .context(error.to_string())
        })?;
        let companion = self.companion_key(tag, sex);
        Ok(SpeechLine {
            tag: tag.to_string(),
            path,
            audio,
            companion,
        })
    }
}

/// The speech language an install states in `base/sound/speech/language.xml`, else the reader's
/// default (`english`; `src: 0x006f3850 [decomp]`, `SF2-TEXT-LANGUAGE`).
#[must_use]
pub fn installed_language(mount: &Mount) -> SpeechLanguage {
    mount
        .read(LANGUAGE_XML)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .and_then(|xml| language_name(&xml))
        .map_or_else(SpeechLanguage::default, SpeechLanguage::new)
}

/// One line the scheduler holds: the tag, the file it resolved to, and its latch in 0.1 s ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latch {
    /// The dialog tag, as the script spelled it.
    pub tag: String,
    /// The mount key of the voice file.
    pub path: String,
    /// `round((length + 0.5) * 10)`.
    pub ticks: u32,
}

/// The one-voice rule as a pure queue the app drives (`SF2-AUDIO-SPEECH-ONE-VOICE`).
///
/// A line that arrives while another's latch runs waits in arrival order; its text is shown and
/// its voice starts when the current latch is over. Nothing here reads a clock: [`Self::request`]
/// and [`Self::advance`] take the current tick, so a replay produces the same order.
///
/// ```ignore
/// // `line` is a resolved `SpeechLine`; `now` is the app's tick (0.1 s).
/// let mut scheduler = SpeechScheduler::new();
/// if scheduler.request(line.latch(), now) {
///     system.play_clip(line.play_request()?)?;
/// }
/// while let Some(next) = scheduler.advance(now) {
///     // the app keeps each decoded line beside its latch and plays it here
/// }
/// ```
#[derive(Debug, Default)]
pub struct SpeechScheduler {
    playing: Option<Latch>,
    waiting: VecDeque<Latch>,
    /// The tick at which the playing line's latch ends.
    ends_at: u64,
}

impl SpeechScheduler {
    /// An empty scheduler.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A line was requested at tick `now`. When nothing's latch runs and nothing waits it starts
    /// at once and `true` is answered; otherwise it is queued and `false` is answered (the engine
    /// shows the text without a voice then). A stale `playing` whose latch is over is replaced
    /// when the queue is empty, so a caller that skips one [`Self::advance`] still does not drop
    /// the oldest waiting line.
    pub fn request(&mut self, latch: Latch, now: u64) -> bool {
        let busy = self.playing.is_some() && (now < self.ends_at || !self.waiting.is_empty());
        if busy {
            self.waiting.push_back(latch);
            return false;
        }
        self.begin(latch, now);
        true
    }

    /// Move the clock to `now`: starts the next queued line when the playing latch is over.
    /// Call it until it answers `None` when a frame was long enough for more than one line.
    pub fn advance(&mut self, now: u64) -> Option<Latch> {
        if self.playing.is_some() && now < self.ends_at {
            return None;
        }
        self.playing = None;
        let next = self.waiting.pop_front()?;
        self.begin(next.clone(), now);
        Some(next)
    }

    /// The line whose latch is running.
    #[must_use]
    pub fn playing(&self) -> Option<&Latch> {
        self.playing.as_ref()
    }

    /// Whether a line's latch is still running at tick `now`.
    #[must_use]
    pub fn is_speaking(&self, now: u64) -> bool {
        self.playing.is_some() && now < self.ends_at
    }

    /// Lines waiting for the voice.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Ticks until the playing latch is over (0 when silent).
    #[must_use]
    pub fn remaining(&self, now: u64) -> u64 {
        if self.playing.is_none() {
            return 0;
        }
        self.ends_at.saturating_sub(now)
    }

    /// The tick the playing line's latch ends at.
    #[must_use]
    pub fn ends_at(&self) -> u64 {
        self.ends_at
    }

    fn begin(&mut self, latch: Latch, now: u64) {
        self.ends_at = now.saturating_add(u64::from(latch.ticks));
        self.playing = Some(latch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latch(tag: &str, ticks: u32) -> Latch {
        Latch {
            tag: tag.to_string(),
            path: format!("base\\sound\\speech\\{}.mp3", tag.to_ascii_lowercase()),
            ticks,
        }
    }

    #[test]
    fn a_line_is_its_length_plus_half_a_second_in_tenths() {
        assert_eq!(latch_ticks(0.0), 5);
        assert_eq!(latch_ticks(0.04), 5);
        assert_eq!(latch_ticks(1.0), 15);
        assert_eq!(latch_ticks(5.0), 55);
        assert_eq!(no_clip_ticks(), 55);
        // A negative or non-finite length never underflows or inflates the latch.
        assert_eq!(latch_ticks(-3.0), 5);
        assert_eq!(latch_ticks(f32::NAN), 5);
        assert_eq!(latch_ticks(f32::INFINITY), 0);
    }

    #[test]
    fn the_first_candidates_are_the_sex_folder_then_the_plain_one_base_before_addon1() {
        let layer = [Layer::Base, Layer::Addon1];
        let resolver = SpeechResolver {
            mount: &Mount::new(),
            layers: &layer,
            installed: SpeechLanguage::new("english"),
            language: SpeechLanguage::new("english"),
        };
        assert_eq!(
            resolver.candidates("P301_DLG_EINAR_001PC", Some(Sex::Female)),
            [
                "base\\sound\\speech\\female\\p301_dlg_einar_001pc.mp3",
                "base\\sound\\speech\\p301_dlg_einar_001pc.mp3",
                "addon1\\sound\\speech\\female\\p301_dlg_einar_001pc.mp3",
                "addon1\\sound\\speech\\p301_dlg_einar_001pc.mp3",
            ]
        );
        // A speaker without a sex folder is probed in the plain folder of each layer.
        assert_eq!(
            resolver.candidates("P301_DLG_EINAR_002", None),
            [
                "base\\sound\\speech\\p301_dlg_einar_002.mp3",
                "addon1\\sound\\speech\\p301_dlg_einar_002.mp3",
            ]
        );
    }

    #[test]
    fn a_language_the_mount_does_not_install_is_probed_as_a_folder_first() {
        let layer = [Layer::Base];
        let resolver = SpeechResolver {
            mount: &Mount::new(),
            layers: &layer,
            installed: SpeechLanguage::new("english"),
            language: SpeechLanguage::new("german"),
        };
        assert_eq!(
            resolver.candidates("T", Some(Sex::Male)),
            [
                "base\\sound\\speech\\german\\male\\t.mp3",
                "base\\sound\\speech\\german\\t.mp3",
                "base\\sound\\speech\\male\\t.mp3",
                "base\\sound\\speech\\t.mp3",
            ]
        );
        // The installed language adds nothing: the tree is the same folder (measured).
        let installed = SpeechResolver {
            mount: &Mount::new(),
            layers: &layer,
            installed: SpeechLanguage::new("english"),
            language: SpeechLanguage::new("english"),
        };
        assert_eq!(
            installed.candidates("T", None),
            ["base\\sound\\speech\\t.mp3"]
        );
    }

    #[test]
    fn a_second_line_waits_for_the_first_latch_and_then_starts() {
        let mut speech = SpeechScheduler::new();
        assert!(speech.request(latch("A", 15), 100));
        assert_eq!(speech.waiting(), 0);
        assert!(speech.is_speaking(100));
        assert_eq!(speech.remaining(100), 15);
        // A line during the first is queued, not dropped.
        assert!(!speech.request(latch("B", 20), 105));
        assert_eq!(speech.waiting(), 1);
        assert_eq!(speech.playing().map(|l| l.tag.as_str()), Some("A"));
        // The latch is exact: nothing starts at its last tick, the next starts on the tick after.
        assert_eq!(speech.advance(114), None);
        assert!(speech.is_speaking(114));
        assert_eq!(
            speech.advance(115).map(|l| l.tag),
            Some("B".to_string()),
            "the queued line starts when A's latch is over"
        );
        assert_eq!(speech.remaining(115), 20);
        assert_eq!(speech.advance(135), None);
        assert!(!speech.is_speaking(135));
        assert_eq!(speech.advance(135), None, "the queue is empty");
    }

    #[test]
    fn a_line_after_the_latch_starts_at_once() {
        let mut speech = SpeechScheduler::new();
        assert!(speech.request(latch("A", 5), 0));
        assert!(!speech.is_speaking(5), "A's latch is over at tick 5");
        assert!(
            speech.request(latch("B", 7), 6),
            "A's latch is over and nothing waits, so B starts"
        );
        assert_eq!(speech.playing().map(|l| l.tag.as_str()), Some("B"));
        assert_eq!(speech.remaining(6), 7);
        assert_eq!(speech.ends_at(), 13);
    }

    #[test]
    fn a_frame_long_enough_for_two_lines_yields_one_per_advance() {
        let mut speech = SpeechScheduler::new();
        assert!(speech.request(latch("A", 1), 0));
        assert!(!speech.request(latch("B", 1), 0));
        assert!(!speech.request(latch("C", 1), 0));
        // B starts at tick 1 and ends at 2, C at 3 and ends at 4.
        assert_eq!(speech.advance(1).map(|l| l.tag), Some("B".to_string()));
        assert_eq!(speech.advance(2).map(|l| l.tag), Some("C".to_string()));
        assert_eq!(speech.advance(3), None);
        assert!(!speech.is_speaking(4));
        assert_eq!(speech.waiting(), 0);
    }
}
