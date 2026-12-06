// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscenes, their camera takes, speech lines and dialogue choices as the scripts ask for them.
//!
//! These engine classes record state here, in call order, for the UI and the renderer that
//! consume it:
//!
//! - `CScriptActionCutSceneBegin`: `CutsceneBegin{MusicFile}` starts a cutscene; the constructor
//!   is `()` for the plain form and `(string)` for the music one (`src: 0x00CFABB8/0x00CFAC60
//!   [rtti]`), the execute hands the music file to the cutscene system (`src: 0x00A20480
//!   [decomp]`, `0x00984740`).
//! - `CScriptActionCutSceneEnd`: ends it — a hub event of its own; the camera track's end
//!   (`CameraTrackClear`) and the still camera's stop (`CameraStop`) are **different** events
//!   (`SF2-CUT-END`, `src: 0x00A204C0 [decomp]`, `0x00A20B00`, `0x00A20470`).
//! - `CScriptActionCutSceneSay` / `CScriptActionCutSceneOutCry` / `CScriptActionSay`: a speech
//!   line with its text tag, speaker tag, resolved text and the engine's numeric tail; the
//!   executes start the clip and its on-screen text and do **not** wait
//!   (`SF2-SCRIPT-CMD-CUTSCENESAY`, `src: 0x00A204F0 [decomp]` for the outcry).
//! - `CScriptActionChoice` / `CScriptActionShowChoices`: offer one numbered dialogue choice and
//!   then show the offered set (`src: 0x00A36330/0x00A363C0 [decomp]`, `0x00984AE0` and
//!   `0x00984210`); a dialog then reads the chosen number with `CScriptConditionDialogSelected`
//!   (`SF2-SCRIPT-CMD-SETDIALOG`).
//! - `CScriptActionAddCameraTake` / `-CameraTrackBegin` / `-CameraTrackEnd` /
//!   `-SetStillCamera` / `-StopStillCamera` / `-SetCurrentTake`: the camera track
//!   (`SF2-CUT-TRACK`). The takes, their durations, one clock and the still camera live in
//!   [`CameraTrack`]; [`CameraTrack::tick`] samples the active take into a [`CameraFrame`] the app
//!   draws.
//!
//! Nothing here is applied: there is no speech playback and no dialog screen
//! yet (`SF2-SCRIPT-WORLD-OPEN`), so the state is kept for the UI and reported, and a condition
//! never answers from it except the dialog choice, which the dialog store already carries. The
//! cutscene's own moments are an event stream ([`CutsceneEvent`]) the window reads: `Begin`,
//! `Line { until }`, `Skip` and `End` (`SF2-CUT-SAY`, `-SKIP`, `-LETTERBOX`). The camera track is
//! sampled from the file alone; an offset track on a script entity is the renderer's to place
//! (`SF2-CUT-TAKE-SPACE`).

use crate::codec::{Codec, CodecError, Reader, Writer};

/// What asked for a line: the three classes differ only in which system plays them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpeechKind {
    /// `CScriptActionSay`, a dialogue line of a dialog script.
    Say,
    /// `CScriptActionCutSceneSay`, a line of a cutscene.
    CutSceneSay,
    /// `CScriptActionCutSceneOutCry`, a figure's outcry.
    OutCry,
}

/// One speech line as the script asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechLine {
    /// Which class asked for the line.
    pub kind: SpeechKind,
    /// The text tag (`ktTextTagParam`: the id of the text in the map's text table).
    pub text_tag: String,
    /// The speaker's script tag, empty when the class has none.
    pub speaker: String,
    /// The text the outcry system resolved from the tag (`src: 0x00A204F0 [decomp]` passes the
    /// resolved string); empty when the script constructed the class directly.
    pub text: String,
    /// The class's numeric tail, unnamed (the outcry form passes `2147483647` for `FigureOutcry`
    /// `[trace 2026-12-02-s1 p301]`).
    pub tail: i32,
}

/// One offered dialogue choice (`CScriptActionChoice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The choice's text tag (`ktTextTagParam`).
    pub text_tag: String,
    /// The line the choice shows.
    pub text: String,
    /// The number a `CScriptConditionDialogSelected` will ask for.
    pub number: u32,
}

/// A running cutscene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cutscene {
    /// The music file the begin action passed, empty for `CutsceneBegin`'s music-less form.
    pub music: String,
}

/// One event of a cutscene, in call order, as the screen that draws it reads them
/// (`SF2-CUT-SAY`, `SF2-CUT-SKIP`, `SF2-CUT-LETTERBOX`).
///
/// The stream is the seam between the script/world half and the window: `Begin` puts the bars in,
/// `Line` fills the two labels, `Skip` is the app's own command and `End` takes the bars out. The
/// engine broadcasts the same four moments on the session hub (`SF2-CUT-HUB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutsceneEvent {
    /// `CutsceneBegin{MusicFile}`: the bars go in and the scene's track starts.
    Begin {
        /// The music file the begin passed; empty for the music-less form.
        music: String,
    },
    /// A `CutsceneSay` line: the world step its hold ends (`until`) is the line's start plus the
    /// clip and the tail, or the start itself when the skip word is set. `text` is the text the
    /// script passed; the display text comes from the 9050 record of the take (`SF2-CUT-SAY`).
    Line {
        /// The line's text tag (`ktTextTagParam`).
        tag: String,
        /// The speaker's script tag.
        speaker: String,
        /// The text the script passed.
        text: String,
        /// The world step (`SF2-WORLD-TICK`) at which the line's hold ends.
        until: u64,
    },
    /// The app's skip command (`SF2-CUT-SKIP`): the rest of the scene holds nothing.
    Skip,
    /// `CutsceneEnd`: the bars go out.
    End,
}

/// The largest number of events one scene keeps. The window drains the stream every tick, so the
/// bound only stops a script that says lines in a loop from growing the save without end.
pub const MAX_CUTSCENE_EVENTS: usize = 1024;

/// The cutscene, speech and choice store (`SF2-SCRIPT-WORLD-OPEN`: recorded, not applied).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cutscenes {
    /// The cutscene that is running, `None` after its end.
    active: Option<Cutscene>,
    /// Every cutscene, in call order, with the music each began on.
    begun: Vec<Cutscene>,
    lines: Vec<SpeechLine>,
    choices: Vec<Choice>,
    shows: u32,
    /// The events since the window last read them (`SF2-CUT-SAY`).
    events: Vec<CutsceneEvent>,
    /// The line player's skip word (`SF2-CUT-SKIP`): while set, a line plays no speech and holds
    /// nothing, so the whole scene runs out a step at a time.
    skip: bool,
}

impl Cutscenes {
    /// `CutsceneBegin{MusicFile}`: start a cutscene under the music file (`""` permitted).
    pub fn begin(&mut self, music: &str) {
        let run = Cutscene {
            music: music.to_owned(),
        };
        self.begun.push(run.clone());
        self.active = Some(run);
        self.skip = false;
        self.push(CutsceneEvent::Begin {
            music: music.to_owned(),
        });
    }

    /// `CutsceneEnd`: end the running cutscene. `false` when none was running (the engine's call
    /// still sets the camera-track system; nothing to end here).
    pub fn end(&mut self) -> bool {
        if self.active.take().is_none() {
            return false;
        }
        self.skip = false;
        self.push(CutsceneEvent::End);
        true
    }

    /// The cutscene that is running now.
    #[must_use]
    pub fn active(&self) -> Option<&Cutscene> {
        self.active.as_ref()
    }

    /// Every cutscene begun, in call order.
    #[must_use]
    pub fn begun(&self) -> &[Cutscene] {
        &self.begun
    }

    /// Record one speech line in call order.
    pub fn say(&mut self, kind: SpeechKind, text_tag: &str, speaker: &str, text: &str, tail: i32) {
        self.lines.push(SpeechLine {
            kind,
            text_tag: text_tag.to_owned(),
            speaker: speaker.to_owned(),
            text: text.to_owned(),
            tail,
        });
    }

    /// The speech lines, in call order.
    #[must_use]
    pub fn lines(&self) -> &[SpeechLine] {
        &self.lines
    }

    /// `CScriptActionChoice(textTag, text, number)`: offer one choice in call order.
    pub fn choose(&mut self, text_tag: &str, text: &str, number: u32) {
        self.choices.push(Choice {
            text_tag: text_tag.to_owned(),
            text: text.to_owned(),
            number,
        });
    }

    /// The offered choices, in call order (the dialog UI consumes and clears them, `open`).
    #[must_use]
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// `CScriptActionShowChoices`: one show request, counted.
    pub fn show(&mut self) {
        self.shows += 1;
    }

    /// How many show requests the script made.
    #[must_use]
    pub fn shows(&self) -> u32 {
        self.shows
    }

    /// A `CutsceneSay` line (`SF2-CUT-SAY`): the line record and its event, whose `until` is the
    /// world step the hold ends at. The line player's own rule decides what `until` is; the
    /// world's adapter computes it from the voice clip (`sf2_script`'s `speech_seconds`).
    pub fn cutscene_line(
        &mut self,
        text_tag: &str,
        speaker: &str,
        text: &str,
        tail: i32,
        until: u64,
    ) {
        self.say(SpeechKind::CutSceneSay, text_tag, speaker, text, tail);
        self.push(CutsceneEvent::Line {
            tag: text_tag.to_owned(),
            speaker: speaker.to_owned(),
            text: text.to_owned(),
            until,
        });
    }

    /// The app's skip command (`SF2-CUT-SKIP`): arm the line player's skip word. The engine's own
    /// key stops the current speech; the word makes every following line hold nothing. It is
    /// cleared by the scene's end.
    pub fn set_skip(&mut self, skip: bool) {
        if skip && !self.skip {
            self.push(CutsceneEvent::Skip);
        }
        self.skip = skip;
    }

    /// The skip word (`SF2-CUT-SKIP`).
    #[must_use]
    pub fn skip(&self) -> bool {
        self.skip
    }

    /// The scene events since the beginning, in call order.
    #[must_use]
    pub fn events(&self) -> &[CutsceneEvent] {
        &self.events
    }

    /// Take the scene events for the window to read; the world keeps none.
    pub fn take_events(&mut self) -> Vec<CutsceneEvent> {
        std::mem::take(&mut self.events)
    }

    fn push(&mut self, event: CutsceneEvent) {
        if self.events.len() < MAX_CUTSCENE_EVENTS {
            self.events.push(event);
        }
    }
}

// ---------------------------------------------------------------- the camera track

/// The largest number of takes one track holds. The corpus adds one per script state; the bound
/// keeps a script that adds takes in a loop from growing the world without end.
pub const MAX_TRACK_TAKES: usize = 256;

/// A camera placement read from a take (`SF2-CUT-CAMERA`): eye, look-at point, field of view and
/// up angle, all of them the file's own values (map world units, y up; the field of view and the
/// up angle in radians).
pub use sf2_assets::tak::Camera;

/// One camera take a script added to the track (`SF2-CUT-TRACK`).
///
/// The take's **name, tag, target and duration** are the world's state and are saved; the parsed
/// `.tak` is the install's data and is not (it is re-read through the world's take loader after a
/// load, the way the speech clips are).
#[derive(Debug, Clone)]
pub struct ListedTake {
    /// The file the script named (`CameraTakeAddToTrack{File}`, e.g. `CS_A_01_Take06`).
    pub name: String,
    /// `Tag`: the entity the take hangs on; `"default"` in 702 of the 703 SW calls.
    pub tag: String,
    /// `TargetTag`: the entity the look-at track hangs on.
    pub target: String,
    /// How long it lasts, in seconds: the source track's last key (`SF2-CUT-TAKEDUR`). Zero when
    /// no loader resolved the file (the take then holds its single placement).
    pub duration: f64,
    /// The parsed file, `None` until the world's take loader resolves it.
    pub take: Option<std::rc::Rc<sf2_assets::tak::Take>>,
}

impl ListedTake {
    /// A take with a resolved file (its duration is the file's, `SF2-CUT-TAKEDUR`).
    #[must_use]
    pub fn resolved(
        name: &str,
        tag: &str,
        target: &str,
        take: std::rc::Rc<sf2_assets::tak::Take>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            tag: tag.to_owned(),
            target: target.to_owned(),
            duration: take.duration(),
            take: Some(take),
        }
    }

    /// A take whose file is not loaded: the script's record, no geometry (`duration` 0).
    #[must_use]
    pub fn unresolved(name: &str, tag: &str, target: &str) -> Self {
        Self {
            name: name.to_owned(),
            tag: tag.to_owned(),
            target: target.to_owned(),
            duration: 0.0,
            take: None,
        }
    }

    /// Parse one `.tak` and pick the take the script named.
    ///
    /// The file names its take in `Name`; the script names it in `File`, and the two are the same
    /// string in the corpus (`CS_A_01_Take06`). A file without a matching `Name` falls back to its
    /// only take, because a `camera\` file holds exactly one (`SF2-ASSETS-TAK`). A malformed file
    /// is `None`: the take is still recorded, just with no geometry.
    #[must_use]
    pub fn parse(name: &str, bytes: &[u8]) -> Option<std::rc::Rc<sf2_assets::tak::Take>> {
        let takes = sf2_assets::tak::Takes::parse(bytes).ok()?;
        let take = takes
            .take(name)
            .or_else(|| {
                takes
                    .takes
                    .iter()
                    .find(|take| take.name.eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                if takes.len() == 1 {
                    takes.takes.first()
                } else {
                    None
                }
            })?;
        Some(std::rc::Rc::new(take.clone()))
    }

    /// The camera this take shows at `seconds` into it, when its file is loaded and both tracks
    /// are in the file (`Take::camera_at`).
    #[must_use]
    pub fn placement(&self, seconds: f64) -> Option<Camera> {
        self.take.as_ref().and_then(|take| take.camera_at(seconds))
    }
}

/// The `PartialEq` of the saved record: the parsed file is data, not state.
impl PartialEq for ListedTake {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.tag == other.tag
            && self.target == other.target
            && self.duration == other.duration
    }
}

/// A still camera (`SF2-CUT-STILL`): `CameraSet{X, Y, Z, LookAtX, LookAtY, LookAtZ}` puts an
/// unmoving camera at the point, looking at the look-at point. No field of view: it is not a
/// take, so the client keeps its own projection.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StillCamera {
    /// Where the camera stands, in map world units (y up).
    pub position: [f32; 3],
    /// The point it looks at.
    pub look_at: [f32; 3],
}

/// What `SetCamera` asked of the tutorial camera (`SF2-CUT-TUTORIALCAM`): the class is
/// `CScriptActionSetCamera(string, value)`, bound as `TutorialCameraCenterOnEntity{Tag}` (a tag
/// and `ktValueDoubleTrueConstant`) and `TutorialCameraSetZoom{Zoom}` (an empty tag and
/// `ktZoomParam`). `center` is empty for the zoom form, and `value` is the definition's second
/// parameter unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct TutorialCamera {
    /// The entity the iso camera centres on; empty for the zoom form.
    pub center: String,
    /// The second parameter: `ktValueDoubleTrueConstant` for the centre form, the zoom step for
    /// the zoom form.
    pub value: f64,
}

/// What the camera track shows at one instant (`Staging::tick`).
#[derive(Debug, Clone, PartialEq)]
pub struct CameraFrame {
    /// The active take's file name, `None` when no take is playing.
    pub take: Option<String>,
    /// The sampled placement of the active take (`Take::camera_at`), when its file is loaded and
    /// both of its tracks carry keys.
    pub placement: Option<Camera>,
    /// The still camera underneath (`CameraSet`), if one is set.
    pub still: Option<StillCamera>,
    /// Is the track playing?
    pub playing: bool,
}

impl CameraFrame {
    /// The camera the picture should use when it has no other source: the take's placement,
    /// otherwise the still camera's own placement. `None`: the player's own camera.
    ///
    /// A still camera has no field of view of its own (it is not a take); the `0.0` means "keep
    /// the client's projection", which is what the engine does for it (`SF2-CUT-STILL`).
    #[must_use]
    pub fn placement_or_still(&self) -> Option<Camera> {
        self.placement.or_else(|| {
            self.still.map(|still| Camera {
                position: still.position.map(f64::from),
                look_at: still.look_at.map(f64::from),
                fov: 0.0,
                up: 0.0,
            })
        })
    }
}

/// The world's camera track (`SF2-CUT-TRACK`): the takes the script added, one clock, the take
/// that is playing and the still camera.
///
/// The clock is the world's game time in seconds (`SF2-WORLD-TICK`), given to
/// [`CameraTrack::play`] and [`CameraTrack::tick`] by the caller, so a replay reproduces the same
/// take at the same tick. Nothing blends: a take is cut to when the clock passes its duration
/// (`src: 0x007477D0 [decomp]`), and after the last take the track holds its last placement.
#[derive(Debug, Clone, Default)]
pub struct CameraTrack {
    takes: Vec<ListedTake>,
    playing: bool,
    /// When `CameraTrackPlay` ran, in seconds of game time.
    started: Option<f64>,
    still: Option<StillCamera>,
    /// `CameraTakePlay{File}`: one take, immediately (no SW script calls it; a lead).
    current: Option<ListedTake>,
    current_started: Option<f64>,
}

impl CameraTrack {
    /// `CameraTakeAddToTrack{File, Tag, TargetTag}`: append one take, in call order.
    pub fn add(&mut self, take: ListedTake) {
        if self.takes.len() < MAX_TRACK_TAKES {
            self.takes.push(take);
        }
    }

    /// `CameraTrackPlay{}`: start the clock and play the takes in order.
    pub fn play(&mut self, now: f64) {
        self.playing = true;
        self.started = Some(now);
    }

    /// `CameraTrackClear{}`: empty the pending list and stop the clock. It does **not** stop the
    /// still camera (`SF2-CUT-END`: a different event).
    pub fn clear(&mut self) {
        self.takes.clear();
        self.playing = false;
        self.started = None;
    }

    /// `CameraSet{X, Y, Z, LookAtX, LookAtY, LookAtZ}`.
    pub fn set_still(&mut self, position: [f32; 3], look_at: [f32; 3]) {
        self.still = Some(StillCamera { position, look_at });
    }

    /// `CameraStop{}`: drop the still camera. The take track is untouched (`SF2-CUT-END`).
    pub fn stop_still(&mut self) {
        self.still = None;
    }

    /// `CameraTakePlay{File}`: one take, immediately.
    pub fn set_current(&mut self, take: ListedTake, now: f64) {
        self.current = Some(take);
        self.current_started = Some(now);
    }

    /// The parsed files of the takes already on the track, keyed by the script's name; after a
    /// load the names are there but the geometry is not.
    pub fn resolve(&mut self, loader: &dyn Fn(&str) -> Option<Vec<u8>>) {
        for take in &mut self.takes {
            Self::resolve_one(take, loader);
        }
        if let Some(current) = &mut self.current {
            Self::resolve_one(current, loader);
        }
    }

    /// Read one take's file when it is not loaded yet, and take its duration from it.
    fn resolve_one(take: &mut ListedTake, loader: &dyn Fn(&str) -> Option<Vec<u8>>) {
        if take.take.is_some() {
            return;
        }
        let Some(bytes) = loader(&take.name) else {
            return;
        };
        if let Some(resolved) = ListedTake::parse(&take.name, &bytes) {
            take.duration = resolved.duration();
            take.take = Some(resolved);
        }
    }

    /// The takes on the track, in call order.
    #[must_use]
    pub fn takes(&self) -> &[ListedTake] {
        &self.takes
    }

    /// Is the track playing?
    #[must_use]
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// When the track started, in seconds of game time.
    #[must_use]
    pub fn started(&self) -> Option<f64> {
        self.started
    }

    /// The still camera, when `CameraSet` set one.
    #[must_use]
    pub fn still(&self) -> Option<StillCamera> {
        self.still
    }

    /// The `CameraTakePlay` take, when one was set.
    #[must_use]
    pub fn current(&self) -> Option<&ListedTake> {
        self.current.as_ref()
    }

    /// The take that is active `elapsed` seconds into the track, with its own local time.
    ///
    /// A take is cut when the clock **passes** its duration, so at exactly `duration` the next
    /// take is active; a take of duration 0 is passed at once; the last take is held.
    fn active(&self, elapsed: f64) -> Option<(&ListedTake, f64)> {
        let mut before = 0.0;
        let count = self.takes.len();
        for (index, take) in self.takes.iter().enumerate() {
            let end = before + take.duration.max(0.0);
            if elapsed < end || index + 1 == count {
                return Some((take, (elapsed - before).max(0.0)));
            }
            before = end;
        }
        None
    }

    /// The picture at `now` (seconds of game time): the active take and its sampled placement,
    /// plus the still camera underneath.
    ///
    /// The caller passes the sim clock, never a frame time, so two replays of the same run report
    /// the same frames at the same tick (`SF2-WORLD-TICK`).
    #[must_use]
    pub fn tick(&self, now: f64) -> CameraFrame {
        let mut frame = CameraFrame {
            take: None,
            placement: None,
            still: self.still,
            playing: self.playing,
        };
        if self.playing {
            if let Some(start) = self.started {
                let elapsed = (now - start).max(0.0);
                if let Some((take, at)) = self.active(elapsed) {
                    frame.take = Some(take.name.clone());
                    frame.placement = take.placement(at);
                }
            }
        } else if let (Some(current), Some(start)) = (&self.current, self.current_started) {
            let elapsed = (now - start).max(0.0);
            frame.take = Some(current.name.clone());
            frame.placement = current.placement(elapsed);
        }
        frame
    }
}

/// The saved part of the track: the parsed `.tak` files are install data, not world state
/// (`SF2-SAVE-WORLD`). A loaded track lists the same takes and the same clock; the world's take
/// loader resolves the geometry again (`GameWorld::set_take_files`).
impl Codec for ListedTake {
    fn put(&self, w: &mut Writer) {
        self.name.put(w);
        self.tag.put(w);
        self.target.put(w);
        self.duration.put(w);
    }

    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(Self {
            name: String::get(r)?,
            tag: String::get(r)?,
            target: String::get(r)?,
            duration: f64::get(r)?,
            take: None,
        })
    }
}

impl Codec for CameraTrack {
    fn put(&self, w: &mut Writer) {
        self.takes.put(w);
        self.playing.put(w);
        self.started.put(w);
        self.still.put(w);
        self.current.put(w);
        self.current_started.put(w);
    }

    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(Self {
            takes: Vec::<ListedTake>::get(r)?,
            playing: bool::get(r)?,
            started: Option::<f64>::get(r)?,
            still: Option::<StillCamera>::get(r)?,
            current: Option::<ListedTake>::get(r)?,
            current_started: Option::<f64>::get(r)?,
        })
    }
}

/// The equality of the saved state; see [`ListedTake`]'s `PartialEq`.
impl PartialEq for CameraTrack {
    fn eq(&self, other: &Self) -> bool {
        self.takes == other.takes
            && self.playing == other.playing
            && self.started == other.started
            && self.still == other.still
            && self.current == other.current
            && self.current_started == other.current_started
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(StillCamera { position, look_at });
crate::codec::codec_struct!(TutorialCamera { center, value });

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(SpeechKind { 0 => Say {}, 1 => CutSceneSay {}, 2 => OutCry {} });
crate::codec::codec_enum!(CutsceneEvent {
    0 => Begin { music: music },
    1 => Line { tag: tag, speaker: speaker, text: text, until: until },
    2 => Skip {},
    3 => End {}
});
crate::codec::codec_struct!(SpeechLine {
    kind,
    text_tag,
    speaker,
    text,
    tail
});
crate::codec::codec_struct!(Choice {
    text_tag,
    text,
    number
});
crate::codec::codec_struct!(Cutscene { music });
crate::codec::codec_struct!(Cutscenes {
    active,
    begun,
    lines,
    choices,
    shows,
    events,
    skip
});

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_cutscene_runs_from_begin_until_end() {
        let mut cutscenes = Cutscenes::default();
        assert!(cutscenes.active().is_none());
        cutscenes.begin("base/sound/00_music/cutscene_music/x.mp3");
        assert_eq!(
            cutscenes.active().map(|run| run.music.as_str()),
            Some("base/sound/00_music/cutscene_music/x.mp3")
        );
        assert!(cutscenes.end());
        assert!(cutscenes.active().is_none());
        assert!(!cutscenes.end(), "nothing left to end");
        assert_eq!(cutscenes.begun().len(), 1);
    }

    #[test]
    fn a_scene_is_a_begin_lines_a_skip_and_an_end_in_order() {
        // SF2-CUT-SAY / SF2-CUT-SKIP: the window reads the same moments the engine broadcasts.
        let mut cutscenes = Cutscenes::default();
        cutscenes.begin("");
        cutscenes.cutscene_line("T1", "Bor", "", 99, 40);
        cutscenes.cutscene_line("T2", "pl_HumanAvatar", "Hm.", 99, 55);
        cutscenes.set_skip(true);
        cutscenes.set_skip(true);
        cutscenes.cutscene_line("T3", "Bor", "", 99, 56);
        assert!(cutscenes.end());
        assert_eq!(
            cutscenes.events(),
            [
                CutsceneEvent::Begin {
                    music: String::new()
                },
                CutsceneEvent::Line {
                    tag: "T1".to_string(),
                    speaker: "Bor".to_string(),
                    text: String::new(),
                    until: 40,
                },
                CutsceneEvent::Line {
                    tag: "T2".to_string(),
                    speaker: "pl_HumanAvatar".to_string(),
                    text: "Hm.".to_string(),
                    until: 55,
                },
                // One `Skip` per command, not per call.
                CutsceneEvent::Skip,
                CutsceneEvent::Line {
                    tag: "T3".to_string(),
                    speaker: "Bor".to_string(),
                    text: String::new(),
                    until: 56,
                },
                CutsceneEvent::End,
            ]
        );
        // The window takes the stream and the world keeps none.
        let taken = cutscenes.take_events();
        assert_eq!(taken.len(), 6);
        assert!(cutscenes.events().is_empty());
        // The skip word belongs to the scene and goes with it.
        assert!(!cutscenes.skip());
    }

    #[test]
    fn the_skip_word_is_armed_only_and_cleared_by_the_end() {
        // SF2-CUT-SKIP: the line player's word; the app sets it, the scene's end clears it.
        let mut cutscenes = Cutscenes::default();
        cutscenes.begin("");
        assert!(!cutscenes.skip());
        cutscenes.set_skip(true);
        assert!(cutscenes.skip());
        cutscenes.set_skip(false);
        assert!(!cutscenes.skip());
        assert_eq!(
            cutscenes.events(),
            [
                CutsceneEvent::Begin {
                    music: String::new()
                },
                CutsceneEvent::Skip,
            ],
            "clearing the word is no event of its own"
        );
        cutscenes.set_skip(true);
        cutscenes.end();
        assert!(!cutscenes.skip(), "the next scene starts unskipped");
    }

    #[test]
    fn the_event_stream_is_saved_and_restored() {
        // SF2-SAVE-WORLD: a save carries the cutscene store; a version added the events
        // (`version NEXT` in SF2-SAVE.md).
        let mut cutscenes = Cutscenes::default();
        cutscenes.begin("m.mp3");
        cutscenes.cutscene_line("T1", "Bor", "Hi", 1, 12);
        cutscenes.set_skip(true);
        let mut writer = Writer::new();
        writer.put(&cutscenes);
        let bytes = writer.finish();
        let restored = Cutscenes::get(&mut Reader::new(&bytes)).expect("the store decodes");
        assert_eq!(restored, cutscenes);
    }

    #[test]
    fn lines_and_choices_keep_call_order() {
        let mut cutscenes = Cutscenes::default();
        cutscenes.say(
            SpeechKind::OutCry,
            "P301_CRY_01_T001",
            "Bor",
            "Wohl wahr.",
            i32::MAX,
        );
        cutscenes.say(SpeechKind::CutSceneSay, "LINE", "pl_HumanAvatar", "", 99);
        cutscenes.choose("P300_DLG_KARA_004PC", "Er wäre sicherlich ...", 1);
        cutscenes.choose("P300_DLG_KARA_005PC", "Zweite Antwort", 2);
        cutscenes.show();
        let kinds: Vec<SpeechKind> = cutscenes.lines().iter().map(|line| line.kind).collect();
        assert_eq!(kinds, [SpeechKind::OutCry, SpeechKind::CutSceneSay]);
        let numbers: Vec<u32> = cutscenes.choices().iter().map(|c| c.number).collect();
        assert_eq!(numbers, [1, 2]);
        assert_eq!(cutscenes.shows(), 1);
    }

    /// A take from two keys, its own duration the last key's time (`SF2-CUT-TAKEDUR`).
    fn take_of(name: &str, seconds: f64) -> ListedTake {
        let source = sf2_assets::tak::Track::new(sf2_assets::tak::TrackKind::Interpolated)
            .with_key(sf2_assets::tak::KeyFrame::new([0.0, 1.0, 0.0], 0.0, 0.8))
            .with_key(sf2_assets::tak::KeyFrame::new(
                [seconds * 2.0, 1.0, 0.0],
                seconds,
                0.8,
            ));
        let target = sf2_assets::tak::Track::new(sf2_assets::tak::TrackKind::FixedPosition)
            .with_key(sf2_assets::tak::KeyFrame::new([1.0, 2.0, 3.0], 0.0, 0.8));
        ListedTake::resolved(
            name,
            "default",
            "default",
            std::rc::Rc::new(sf2_assets::tak::Take::new(name, source, target)),
        )
    }

    #[test]
    fn the_track_cuts_to_the_next_take_exactly_at_a_duration() {
        let mut track = CameraTrack::default();
        track.add(take_of("A", 2.0));
        track.add(take_of("B", 3.0));
        track.play(10.0);
        // Take A's own key at 1 s puts the camera at x = 2, B's at x = 6 (`seconds * 2`).
        let frame = track.tick(10.0);
        assert_eq!(frame.take.as_deref(), Some("A"));
        assert_eq!(frame.placement.map(|camera| camera.position[0]), Some(0.0));
        let frame = track.tick(11.9);
        assert_eq!(frame.take.as_deref(), Some("A"));
        // Exactly at A's duration the next take is cut to (`src: 0x007477D0 [decomp]`).
        let frame = track.tick(12.0);
        assert_eq!(frame.take.as_deref(), Some("B"));
        assert_eq!(frame.placement.map(|camera| camera.position[0]), Some(0.0));
        // The take's own clock restarts, and after the last take the placement is held.
        let frame = track.tick(13.5);
        assert_eq!(frame.take.as_deref(), Some("B"));
        assert_eq!(frame.placement.map(|camera| camera.position[0]), Some(3.0));
        let held = track.tick(60.0);
        assert_eq!(held.take.as_deref(), Some("B"));
        assert_eq!(held.placement.map(|camera| camera.position[0]), Some(6.0));
    }

    #[test]
    fn clearing_ends_the_takes_but_not_the_still_camera() {
        let mut track = CameraTrack::default();
        track.add(take_of("A", 2.0));
        track.play(0.0);
        track.set_still([1.0, 2.0, 3.0], [4.0, 5.0, 6.0]);
        assert!(track.playing());
        track.clear();
        assert!(!track.playing());
        assert!(track.takes().is_empty());
        assert!(track.still().is_some(), "SF2-CUT-END: a different event");
        let frame = track.tick(5.0);
        assert!(frame.take.is_none());
        assert_eq!(
            frame.still,
            Some(StillCamera {
                position: [1.0, 2.0, 3.0],
                look_at: [4.0, 5.0, 6.0]
            })
        );
        track.stop_still();
        assert!(track.tick(5.0).placement_or_still().is_none());
    }

    #[test]
    fn a_take_without_its_file_lists_but_shows_nothing() {
        let mut track = CameraTrack::default();
        track.add(ListedTake::unresolved(
            "CS_A_01_Take06",
            "default",
            "default",
        ));
        track.play(0.0);
        let frame = track.tick(1.0);
        assert_eq!(frame.take.as_deref(), Some("CS_A_01_Take06"));
        assert!(frame.placement.is_none(), "no file, no geometry");
        assert_eq!(track.takes()[0].duration, 0.0);
    }

    #[test]
    fn the_saved_track_restores_without_its_geometry() {
        let mut track = CameraTrack::default();
        track.add(take_of("CS_A_01_Take06", 10.0));
        track.play(4.0);
        let mut writer = Writer::new();
        writer.put(&track);
        let bytes = writer.finish();
        let restored = CameraTrack::get(&mut Reader::new(&bytes)).expect("the track decodes");
        assert_eq!(restored, track, "the saved record is the same");
        assert!(restored.takes()[0].take.is_none(), "the file is not saved");
        assert_eq!(restored.started(), Some(4.0));
    }
}
