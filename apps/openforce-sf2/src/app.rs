// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Sf2Game`]: the game behind the window. Each frame it runs the due 100 ms ticks of the
//! campaign, follows the world on the stage, moves the camera and hands the renderer the frame.
//!
//! Hand-over order of `sf_render::run_live`: a changed scene is polled ([`LiveApp::take_scene`])
//! **before** the frame. What the stage grows during a frame's ticks is therefore not in the
//! renderer yet, so [`Sf2Game`] cuts transforms and pose updates to what it has handed over.

use std::path::{Path, PathBuf};
use std::time::Instant;

use sf2_game::{
    Command, CutsceneEvent, EntityClass, EntityId, JobKind, SpeechKind, SpeechLine, DEFAULT_PLAYER,
    TICK_MS,
};
use sf2_render::stage::MapStage;
use sf2_save::campaign::{CampaignGame, Journey};
use sf_render::gpu::{standard_shadow_half, THIRD_PERSON_SHADOW_HALF};
use sf_render::std_camera::HeroPose;
use sf_render::weather::WeatherKind;
use sf_render::{LiveApp, LiveEvent, LiveFrame, Mat4, MeshUpdate, PointerLock, Scene, StdCamera};

use crate::audio::{Audio, AudioProbe};
use crate::boot::{boot, BootError, BootOptions, Install};
use crate::camera::{map_extent, CameraRig};
use crate::clock::FixedStep;
use crate::cutscene::Picture;
use crate::cutscene_screen::{Caption, Screen};
use crate::input::{Action, InputState};
use crate::overlay::{Content, Overlay};
use crate::probe::{AvatarProbe, CameraProbe, Probe, IN_GAME};
use crate::text::Texts;

/// The tag scripts address the player's avatar by (`SF2-WORLD-AVATAR`).
const AVATAR_TAG: &str = "pl_HumanAvatar";
/// The quicksave's file name.
pub const QUICKSAVE: &str = "quicksave.of2c";
/// How long a script line stays on screen, in ticks.
const LINE_TICKS: u64 = 80;
/// The most script lines on screen.
const MAX_LINES: usize = 6;
/// The most errors on screen.
const MAX_SHOWN_ERRORS: usize = 4;
/// The most errors kept.
const MAX_ERRORS: usize = 256;
/// Keys held move the camera at most this much time per frame, seconds.
const MAX_CAMERA_DT: f32 = 0.1;

/// How a game behaves beyond its boot.
#[derive(Debug, Clone)]
pub struct GameOptions {
    /// Where F5 writes and F9 reads.
    pub save_dir: PathBuf,
    /// A scripted run: the weather is held clear and close requests are ignored.
    pub scripted: bool,
}

impl Default for GameOptions {
    fn default() -> Self {
        Self {
            save_dir: default_save_dir(),
            scripted: false,
        }
    }
}

/// OpenForce's folder for SpellForce 2 saves: under the user's local data, else the working
/// directory.
#[must_use]
pub fn default_save_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from("sf2-saves"),
            |base| {
                PathBuf::from(base)
                    .join("OpenForce")
                    .join("sf2")
                    .join("saves")
            },
        )
}

/// What a run did, for its closing report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunStats {
    /// Frames the app produced.
    pub frames: u64,
    /// Ticks it ran.
    pub ticks: u64,
    /// Scene growths handed to the renderer.
    pub growths: u64,
    /// Whole scenes handed over after the first.
    pub rebuilds: u64,
    /// The time between frames, ms (the first frame has none).
    pub frame_ms: Vec<f32>,
    /// What the app itself did in each frame, in step with `frame_ms` but one frame earlier: the
    /// gap `frame_ms[i]` follows the work `work[i]`.
    pub work: Vec<FrameWork>,
}

/// The app's own share of one frame, ms.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameWork {
    /// Taking a grown or rebuilt scene for the renderer.
    pub scene_ms: f32,
    /// Whether a scene was handed over.
    pub handed: bool,
    /// The due ticks (world, scripts and the stage following them).
    pub ticks_ms: f32,
    /// Posing the figures and the transforms.
    pub pose_ms: f32,
    /// Laying out and painting the text overlay.
    pub text_ms: f32,
    /// The whole of `frame`.
    pub frame_ms: f32,
}

/// One of the slowest frames: the gap before frame `frame` and the work before the gap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlowFrame {
    /// 1-based number of the frame the gap ends at.
    pub frame: u64,
    /// The gap, ms.
    pub gap_ms: f32,
    /// What the app did inside it.
    pub work: FrameWork,
}

impl RunStats {
    /// The `count` longest gaps between frames, longest first.
    #[must_use]
    pub fn slowest(&self, count: usize) -> Vec<SlowFrame> {
        let mut all: Vec<SlowFrame> = self
            .frame_ms
            .iter()
            .zip(&self.work)
            .enumerate()
            .map(|(at, (&gap_ms, &work))| SlowFrame {
                frame: at as u64 + 2,
                gap_ms,
                work,
            })
            .collect();
        all.sort_by(|a, b| b.gap_ms.total_cmp(&a.gap_ms));
        all.truncate(count);
        all
    }

    /// The least, median and greatest frame time, ms.
    #[must_use]
    pub fn frame_times(&self) -> Option<(f32, f32, f32)> {
        let mut sorted = self.frame_ms.clone();
        sorted.sort_by(f32::total_cmp);
        Some((
            *sorted.first()?,
            *sorted.get(sorted.len() / 2)?,
            *sorted.last()?,
        ))
    }
}

/// The closing report on frame times: least, median and greatest, then the five longest gaps with
/// the app's own work inside them (the rest of a gap is the renderer and the window).
#[must_use]
pub fn frame_report(stats: &RunStats) -> Vec<String> {
    let Some((min, median, max)) = stats.frame_times() else {
        return Vec::new();
    };
    let mut lines = vec![format!(
        "frame times ms: min {min:.1}, median {median:.1}, max {max:.1}"
    )];
    for slow in stats.slowest(5) {
        let w = slow.work;
        lines.push(format!(
            "slow frame {}: {:.1} ms (app: scene {:.1}{}, ticks {:.1}, pose {:.1}, text {:.1}, \
             frame {:.1})",
            slow.frame,
            slow.gap_ms,
            w.scene_ms,
            if w.handed { " handed" } else { "" },
            w.ticks_ms,
            w.pose_ms,
            w.text_ms,
            w.frame_ms
        ));
    }
    lines
}

/// What the renderer's copy of the scene holds.
#[derive(Debug, Clone, Copy)]
struct Handed {
    meshes: usize,
    nodes: usize,
}

impl Handed {
    fn of(scene: &Scene) -> Self {
        Self {
            meshes: scene.meshes.len(),
            nodes: scene.nodes.len(),
        }
    }
}

/// A script line on screen.
#[derive(Debug, Clone)]
struct Shown {
    text: String,
    at: u64,
}

/// What the app has read of the script side.
#[derive(Debug, Default)]
struct Script {
    fired: u64,
    lines: u64,
    /// How many lines of the current world have been read.
    read: usize,
    shown: Vec<Shown>,
    /// The first choice of the offered set, and the show requests answered.
    choices_from: usize,
    shows_answered: u32,
}

/// Dialogue text without its expression and timing cues (`SF2-TEXT-MARKUP`: `<wave>`, `<ehigh>`,
/// ... are handed to the expression and voice driver, not shown). A `<...>` token is a `<`, a run of
/// ASCII letters (and a closing slash) and a `>`; anything else is text.
#[must_use]
pub fn without_cues(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let (before, from) = rest.split_at(open);
        out.push_str(before);
        let token = from.get(1..).and_then(|t| t.find('>').map(|end| (t, end)));
        match token {
            Some((t, end))
                if t.get(..end).is_some_and(|name| {
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == '/')
                }) =>
            {
                rest = t.get(end + 1..).unwrap_or_default();
            }
            _ => {
                out.push('<');
                rest = from.get(1..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How a line is shown: `speaker: text`, the text being the tag's record in the language file and,
/// for a tag it does not know, `[tag] script text` (`SF2-TEXT-TAG`), without its cues. `tag` is the
/// key the record is looked up by: a line's own text tag, or a cutscene line's 9050 take name
/// (`P301_CUT_01INTRO_T001_BOR`, `SF2-AUDIO-SPEECH-CUTSCENE`).
#[must_use]
pub fn line_text_for(line: &SpeechLine, texts: &Texts, tag: &str) -> String {
    let said = without_cues(&texts.show(tag, &line.text));
    let said = match line.kind {
        SpeechKind::OutCry => format!("{said} (outcry)"),
        SpeechKind::Say | SpeechKind::CutSceneSay => said,
    };
    if line.speaker.is_empty() {
        said
    } else {
        format!("{}: {said}", line.speaker)
    }
}

/// [`line_text_for`] with the line's own text tag (`SF2-TEXT-TAG`).
#[must_use]
pub fn line_text(line: &SpeechLine, texts: &Texts) -> String {
    line_text_for(line, texts, &line.text_tag)
}

/// The game behind the window.
pub struct Sf2Game {
    install: Install,
    campaign: CampaignGame,
    stage: MapStage,
    /// The stage does not belong to the world (its rebuild failed): it is not ticked.
    stale: bool,
    size: (u16, u16),
    options: GameOptions,
    camera: CameraRig,
    clock: FixedStep,
    input: InputState,
    overlay: Overlay,
    texts: Texts,
    script: Script,
    audio: Audio,
    errors: Vec<String>,
    handed: Handed,
    /// The whole scene must be handed over next.
    whole_scene: bool,
    last_transforms: Vec<Mat4>,
    last_frame: Option<Instant>,
    avatar_from: Option<[f32; 2]>,
    viewport: (u32, u32),
    paused: bool,
    /// Whether a cutscene ran after the last tick.
    in_cutscene: bool,
    /// The picture camera of the last frame, when a take or a still camera drew instead of the
    /// player's rig (`SF2-CUT-CAMERA`, `SF2-CUT-HANDOVER`). The picture aims and picks with it.
    picture: Option<Picture>,
    /// The cutscene letterbox and subtitles (`SF2-CUT-LETTERBOX`); drawn instead of the status
    /// overlay while a scene runs.
    cutscene_screen: Screen,
    /// The line on the cutscene's subtitle, from the world's event stream (`SF2-CUT-SAY`).
    caption: Option<Caption>,
    /// The world step (`SF2-WORLD-TICK`) the subtitle's hold ends at.
    caption_until: u64,
    exit: bool,
    stats: RunStats,
    capture: Option<(u64, PathBuf)>,
    /// Radians a scripted turn adds to the camera's yaw this frame.
    pending_turn: f32,
    /// The scene hand-over since the last frame.
    handover: (f32, bool),
    captured: Option<Result<(u32, u32), String>>,
}

impl std::fmt::Debug for Sf2Game {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sf2Game")
            .field("map", &self.campaign.map())
            .field("tick", &self.campaign.game().world().tick())
            .finish_non_exhaustive()
    }
}

fn avatar_of(campaign: &CampaignGame) -> Option<(EntityId, [f32; 3])> {
    campaign
        .game()
        .world()
        .living_tagged(AVATAR_TAG)
        .next()
        .map(|e| (e.id, e.position))
}

fn hero_pose(position: [f32; 3]) -> HeroPose {
    HeroPose {
        position: [position[0], position[2]],
        facing: [0.0, 1.0],
    }
}

impl Sf2Game {
    /// Boot (`boot::boot`) and put the camera on the avatar.
    ///
    /// # Errors
    ///
    /// What [`boot`] reports, or an overlay face that cannot be built.
    pub fn new(boot_options: &BootOptions, options: GameOptions) -> Result<Self, BootError> {
        let booted = boot(boot_options)?;
        let overlay = Overlay::new().map_err(|e| BootError(e.to_string()))?;
        let cutscene_screen = Screen::new().map_err(|e| BootError(e.to_string()))?;
        let handed = Handed::of(booted.stage.scene());
        let texts = booted.install.texts();
        // A scripted run (a scenario) keeps the null path, so nothing it plays can change a
        // capture (`SF2-AUDIO-SPEECH-WINDOW`).
        let audio = Audio::open(booted.install.mount(), options.scripted);
        let mut game = Self {
            install: booted.install,
            campaign: booted.campaign,
            stage: booted.stage,
            stale: false,
            size: booted.size,
            options,
            camera: CameraRig::new([0.0, 0.0]),
            clock: FixedStep::new(),
            input: InputState::new(),
            overlay,
            texts,
            script: Script::default(),
            audio,
            errors: Vec::new(),
            handed,
            whole_scene: false,
            last_transforms: Vec::new(),
            last_frame: None,
            avatar_from: None,
            viewport: (1280, 720),
            paused: false,
            in_cutscene: false,
            picture: None,
            cutscene_screen,
            caption: None,
            caption_until: 0,
            exit: false,
            stats: RunStats::default(),
            capture: None,
            pending_turn: 0.0,
            handover: (0.0, false),
            captured: None,
        };
        game.enter_world();
        for failure in game.campaign.build_failures() {
            eprintln!("openforce-sf2: script build failure: {failure}");
        }
        Ok(game)
    }

    /// The first scene for the window: the stage's, and what the renderer is taken to hold.
    pub fn initial_scene(&mut self) -> Scene {
        let scene = self.stage.hand_over();
        self.handed = Handed::of(&scene);
        self.last_transforms = self.stage.transforms();
        self.whole_scene = false;
        scene
    }

    /// Write the presented picture of frame `frame` (1-based) to `path`.
    pub fn capture_at(&mut self, frame: u64, path: PathBuf) {
        self.capture = Some((frame, path));
    }

    /// The outcome of the capture, once the window reported it.
    #[must_use]
    pub fn captured(&self) -> Option<&Result<(u32, u32), String>> {
        self.captured.as_ref()
    }

    /// What the run did.
    #[must_use]
    pub fn stats(&self) -> &RunStats {
        &self.stats
    }

    /// What the speech side has done (its queue, its voices and whether a device is open).
    #[must_use]
    pub fn audio_probe(&self) -> AudioProbe {
        self.audio.probe()
    }

    /// The campaign being played.
    #[must_use]
    pub fn campaign(&self) -> &CampaignGame {
        &self.campaign
    }

    /// The campaign, for a driver that orders figures about.
    pub fn campaign_mut(&mut self) -> &mut CampaignGame {
        &mut self.campaign
    }

    /// The stage of the current map.
    #[must_use]
    pub fn stage(&self) -> &MapStage {
        &self.stage
    }

    /// Errors since the start, oldest first.
    #[must_use]
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    fn error(&mut self, what: String) {
        eprintln!("openforce-sf2: {what}");
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(what);
        }
    }

    /// A new world is on the stage (boot, travel, load): record fired transitions, forget the
    /// lines and choices already in it and centre the camera on the avatar.
    fn enter_world(&mut self) {
        self.campaign.host().main.borrow_mut().record_fires = true;
        let world = self.campaign.game().world();
        self.script.read = world.cutscenes().lines().len();
        self.script.shown.clear();
        self.script.choices_from = world.cutscenes().choices().len();
        self.script.shows_answered = world.cutscenes().shows();
        self.in_cutscene = world.cutscenes().active().is_some();
        self.picture = None;
        self.caption = None;
        self.caption_until = 0;
        // Events of the world being replaced are not replayed on the new one.
        let _ = self
            .campaign
            .game_mut()
            .world_mut()
            .cutscenes_mut()
            .take_events();
        self.audio.reset();
        self.audio.set_map(self.campaign.map());
        let at = avatar_of(&self.campaign).map(|(_, p)| [p[0], p[2]]);
        self.avatar_from = at;
        let centre = at.unwrap_or_else(|| {
            let [w, d] = map_extent(self.size);
            [w / 2.0, d / 2.0]
        });
        self.camera.std = StdCamera::new(centre);
        self.camera.clamp(self.size);
        self.clock.reset();
    }

    /// Build the stage of the current world and hand its whole scene over next frame.
    fn rebuild(&mut self) {
        match self.install.stage(&self.campaign) {
            Ok((stage, size)) => {
                self.stage = stage;
                self.size = size;
                self.stale = false;
                self.whole_scene = true;
                self.stats.rebuilds += 1;
            }
            Err(e) => {
                self.stale = true;
                self.error(format!("the map cannot be drawn: {e}"));
            }
        }
        self.enter_world();
    }

    /// Read what the last step left on the script side, and hand every new speech line to the
    /// voice queue (`SF2-AUDIO-SPEECH-WINDOW`).
    fn drain_script(&mut self) {
        let fired = std::mem::take(&mut self.campaign.host().main.borrow_mut().fire_log);
        self.script.fired += fired.len() as u64;
        let tick = self.campaign.game().world().tick();
        let lines = self
            .campaign
            .game()
            .world()
            .cutscenes()
            .lines()
            .get(self.script.read..)
            .unwrap_or_default()
            .to_vec();
        self.script.read = self.script.read.saturating_add(lines.len());
        for line in &lines {
            let text = self.script_text(line);
            println!("script line (tick {tick}): {text}");
            self.script.shown.push(Shown { text, at: tick });
            self.script.lines += 1;
            self.audio.request(line, tick);
        }
        // The cutscene's own stream (`SF2-CUT-SAY`, `-SKIP`, `-LETTERBOX`): the begin shows the
        // bars, a line fills the subtitle until its `until` step, the app's skip and the scene's end
        // take it away. The window drains it, so a save keeps none of it.
        let events = self
            .campaign
            .game_mut()
            .world_mut()
            .cutscenes_mut()
            .take_events();
        for event in events {
            match event {
                CutsceneEvent::Line {
                    tag,
                    speaker,
                    text,
                    until,
                } => {
                    // The line's display text is the 9050 record of its take
                    // (`SF2-AUDIO-SPEECH-CUTSCENE`), else the script's own text (`SF2-TEXT-TAG`).
                    let key = self.audio.text_key(&tag).unwrap_or(tag);
                    let said = without_cues(&self.texts.show(&key, &text));
                    self.caption = Some(Caption {
                        speaker,
                        text: said,
                    });
                    self.caption_until = until;
                }
                CutsceneEvent::Skip | CutsceneEvent::End => self.caption = None,
                // A repeated `CutsceneBegin` while the scene runs keeps going (`SF2-CUT-BEGIN`);
                // its music file owns the music while the scene runs (`SF2-CUT-MUSIC`).
                CutsceneEvent::Begin { music } => self.audio.scene_music(&music),
            }
        }
        self.audio.advance(tick);
    }

    /// The text of a line: a cutscene line's 9050 record is keyed by its take name, not by the
    /// short tag the script passes (`SF2-AUDIO-SPEECH-CUTSCENE`); every other line uses its tag.
    fn script_text(&self, line: &SpeechLine) -> String {
        let tag = match line.kind {
            SpeechKind::CutSceneSay => self
                .audio
                .text_key(&line.text_tag)
                .unwrap_or_else(|| line.text_tag.clone()),
            SpeechKind::Say | SpeechKind::OutCry => line.text_tag.clone(),
        };
        line_text_for(line, &self.texts, &tag)
    }

    fn follow_stage(&mut self) {
        if self.stale {
            return;
        }
        let read = |path: &str| self.install.read(path);
        self.stage
            .tick(self.campaign.game().world(), self.install.stack(), &read);
    }

    /// One tick of the campaign and its follow-up.
    pub fn sim_tick(&mut self) {
        self.stats.ticks += 1;
        match self.campaign.step() {
            Ok(Some(journey)) if journey.from != journey.to => {
                let Journey {
                    from, to, point, ..
                } = journey;
                println!("travel: {from} -> {to} ({point})");
                self.rebuild();
                return;
            }
            // A travel within the map moves the party to a portal point: look at it.
            Ok(Some(_)) => self.centre_on_avatar(),
            Ok(None) => {}
            Err(e) => self.error(format!("travel failed: {e}")),
        }
        self.follow_cutscene();
        self.drain_script();
        // The ambient zones test the avatar as the listener (`SF2-AUDIO-ATMO-ZONE`); a scripted
        // run still picks its sets, so a probe reports the sequence, but starts no voice. The
        // clock is the world's (`SF2-WORLD-DAYTIME`) and a script's `AtmoZoneChangeType` replaces
        // the map's sets of that zone (`SF2-SCRIPT-CMD-ATMOZONE`).
        let listener = avatar_of(&self.campaign).map(|(_, p)| p);
        let overrides: Vec<(String, String, String)> = self
            .campaign
            .game()
            .world()
            .atmo_zones()
            .iter()
            .map(|(tag, sets)| (tag.to_string(), sets.day.clone(), sets.night.clone()))
            .collect();
        for (tag, day, night) in &overrides {
            self.audio.atmo_override(tag, day, night);
        }
        let day_fraction = self.campaign.game().world().day_time().day_fraction();
        let tick = self.campaign.game().world().tick();
        self.audio
            .ambience_tick(listener, day_fraction, tick, self.in_cutscene);
        self.follow_stage();
    }

    /// Put the camera on the avatar, where there is one.
    fn centre_on_avatar(&mut self) {
        if let Some((_, p)) = avatar_of(&self.campaign) {
            self.camera.std.target = [p[0], p[2]];
            self.camera.clamp(self.size);
        }
    }

    /// The world's clock in seconds (`SF2-WORLD-TICK`), advanced by the frame's interpolation.
    /// The camera track is sampled per tick; the picture draws between two ticks like the poses.
    fn now_seconds(&self, alpha: f32) -> f64 {
        (self.campaign.game().world().tick() as f64 + f64::from(alpha)) * f64::from(TICK_MS)
            / 1000.0
    }

    /// The picture camera the world asks for this frame (`SF2-CUT-CAMERA`), or `None` when the
    /// player's rig draws (`SF2-CUT-HANDOVER`). `still_fov` is the player camera's vertical field
    /// of view, which a still camera keeps (it has none of its own, `SF2-CUT-STILL`).
    fn cutscene_picture(&self, still_fov: f32, alpha: f32) -> Option<Picture> {
        let frame = self.campaign.game().camera_frame(self.now_seconds(alpha));
        crate::cutscene::picture(&frame, still_fov)
    }

    /// A cutscene that ends puts the player's camera back on the avatar: SF2's scripts teleport
    /// the party into the scene, and the scene's last state clears the camera track
    /// (`CameraTrackClear`, `CameraStop`) **before** the player drives again, so the rig's target
    /// must follow the teleport (`SF2-CUT-HANDOVER`). While a scene runs its takes draw the
    /// picture (`crate::cutscene`), so nothing re-centres the rig at the begin.
    fn follow_cutscene(&mut self) {
        let active = self.campaign.game().world().cutscenes().active().is_some();
        if active != self.in_cutscene {
            self.in_cutscene = active;
            if !active {
                self.centre_on_avatar();
            }
        }
    }

    /// The subtitle showing at `tick`: the line whose hold has not ended yet, and only while a
    /// scene runs (`SF2-CUT-SAY`).
    fn caption_at(&self, tick: u64) -> Option<Caption> {
        if !self.in_cutscene {
            return None;
        }
        self.caption.clone().filter(|_| tick < self.caption_until)
    }

    /// The app's cutscene skip (`SF2-CUT-SKIP`, `SF2-CUT-INPUT`): the engine's key stops the line
    /// being shown; a key held long enough to repeat also arms the line player's skip word, so the
    /// rest of the scene plays with no hold. Outside a scene it does nothing.
    pub fn skip_cutscene(&mut self, whole: bool) {
        if !self.in_cutscene {
            return;
        }
        let main = std::rc::Rc::clone(&self.campaign.host().main);
        let mut main = main.borrow_mut();
        self.campaign.game_mut().skip_cutscene(&mut main, whole);
        self.caption = None;
    }

    /// The choices offered and not yet answered, as `(number, text)` in offered order.
    fn offered(&self) -> Vec<(u32, String)> {
        let cutscenes = self.campaign.game().world().cutscenes();
        if cutscenes.shows() <= self.script.shows_answered {
            return Vec::new();
        }
        cutscenes
            .choices()
            .get(self.script.choices_from..)
            .unwrap_or_default()
            .iter()
            .map(|c| {
                // Choices name the same tag vocabulary as lines (`SF2-TEXT-TAG-SOURCES`).
                let text = self.texts.show(&c.text_tag, &c.text);
                (c.number, without_cues(&text))
            })
            .collect()
    }

    /// Answer the `key`-th offered choice (1-based) in the player's running conversation.
    fn choose(&mut self, key: u8) {
        let offered = self.offered();
        let Some((number, _)) = usize::from(key)
            .checked_sub(1)
            .and_then(|at| offered.get(at))
        else {
            return;
        };
        let Ok(number) = i32::try_from(*number) else {
            return;
        };
        let world = self.campaign.game().world();
        let tag = world
            .dialogs()
            .conversations()
            .find(|(player, _, session)| *player == DEFAULT_PLAYER && session.running)
            .map(|(_, tag, _)| tag.to_string());
        let (choices, shows) = (world.cutscenes().choices().len(), world.cutscenes().shows());
        let Some(tag) = tag else {
            self.error("a choice was offered outside a conversation".to_string());
            return;
        };
        self.campaign
            .game_mut()
            .world_mut()
            .dialogs_mut()
            .select(DEFAULT_PLAYER, &tag, number);
        self.script.choices_from = choices;
        self.script.shows_answered = shows;
    }

    /// Order the avatar to walk to SF2 `(x, z)`; `false` without an avatar or during a cutscene
    /// (the original takes no player orders then, `SF2-CUT-INPUT`).
    pub fn walk_to(&mut self, target: [f32; 2]) -> bool {
        if self.in_cutscene {
            return false;
        }
        let Some((entity, position)) = avatar_of(&self.campaign) else {
            return false;
        };
        self.avatar_from = Some([position[0], position[2]]);
        self.campaign
            .game_mut()
            .world_mut()
            .push_command(Command::Goto { entity, target });
        true
    }

    /// The quicksave's path.
    #[must_use]
    pub fn quicksave_path(&self) -> PathBuf {
        self.options.save_dir.join(QUICKSAVE)
    }

    /// Write the campaign to [`Self::quicksave_path`] (OpenForce's own format).
    pub fn quicksave(&mut self) {
        let path = self.quicksave_path();
        let bytes = self.campaign.save();
        match write_file(&path, &bytes) {
            Ok(()) => println!("saved {} ({} bytes)", path.display(), bytes.len()),
            Err(e) => self.error(format!("save failed: {}: {e}", path.display())),
        }
    }

    /// Load the quicksave. A failed load leaves the game as it was.
    pub fn quickload(&mut self) {
        let path = self.quicksave_path();
        let loaded = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                let of = CampaignGame::saved_campaign(&bytes).map_err(|e| e.to_string())?;
                if of != self.campaign.campaign() {
                    return Err(format!("the save is of the campaign {}", of.name()));
                }
                self.install.load_campaign(&bytes).map_err(|e| e.0)
            });
        match loaded {
            Ok(campaign) => {
                self.campaign = campaign;
                println!("loaded {}", path.display());
                self.rebuild();
            }
            Err(e) => self.error(format!("load failed: {}: {e}", path.display())),
        }
    }

    fn act(&mut self, action: Action, viewport: (u32, u32)) {
        match action {
            Action::Walk { x, y } => {
                if let Some(target) = self.ground_at_pixel((x, y), viewport) {
                    self.walk_to(target);
                }
            }
            Action::Zoom(notches) => {
                let hero = avatar_of(&self.campaign).map(|(_, p)| hero_pose(p));
                self.camera.wheel(notches, hero);
            }
            Action::Centre => self.centre_on_avatar(),
            Action::Pause => self.paused = !self.paused,
            Action::QuickSave => self.quicksave(),
            Action::QuickLoad => self.quickload(),
            Action::Choose(key) => self.choose(key),
            Action::Quit => self.exit = true,
        }
    }

    /// Put the camera's target on the SF2 ground point `(x, z)`.
    pub fn look_at(&mut self, point: [f32; 2]) {
        self.camera.std.target = point;
        self.camera.clamp(self.size);
    }

    /// Turn the camera by `radians` in the next frame.
    pub fn turn_camera(&mut self, radians: f32) {
        if radians.is_finite() {
            self.pending_turn += radians;
        }
    }

    /// Apply the held keys, the drag and the screen edge to the camera for `dt` seconds. While a
    /// cutscene runs the picture is the take's and the engine's cutscene handlers eat every input
    /// (`SF2-CUT-INPUT`), so the player's rig does not move at all.
    fn move_camera(&mut self, dt: f32, viewport: (u32, u32)) {
        if self.in_cutscene {
            return;
        }
        self.camera.std.set_viewport(viewport.0, viewport.1);
        let grid = self.stage.ground().grid();
        let third = self.camera.std.third_person;
        let (ix, iy) = self.input.pan_axis();
        if !third && (ix != 0.0 || iy != 0.0) {
            let input = sf_config::f32(sf_config::camera::KEY_PAN_INPUT);
            self.camera.std.pan(ix * input, iy * input, dt, grid);
        }
        let mut turn = self.input.turn_axis();
        if third {
            turn -= ix;
        }
        let drag = self.input.take_drag();
        self.camera.std.rotating = turn != 0.0 || self.input.dragging();
        if turn != 0.0 {
            let input = sf_config::f32(sf_config::camera::KEY_ROTATE_INPUT);
            self.camera.std.rotate(turn * input, 0.0, dt);
        }
        if drag != (0.0, 0.0) {
            self.camera.std.rotate(-drag.0, drag.1, 1.0);
        }
        let scripted_turn = std::mem::take(&mut self.pending_turn);
        if scripted_turn != 0.0 {
            self.camera.std.rotating = true;
            self.camera.std.yaw =
                (self.camera.std.yaw + scripted_turn).rem_euclid(std::f32::consts::TAU);
        }
        if let Some((cx, cy)) = self.input.edge_cursor().filter(|_| !third) {
            let area = sf_config::f32(sf_config::camera::BORDER_SCROLL_AREA);
            let speed = sf_config::f32(sf_config::camera::BORDER_SCROLL_SPEED);
            let size = (viewport.0 as f32, viewport.1 as f32);
            if let Some((bx, by)) = StdCamera::border_input(cx, cy, size.0, size.1, area, speed, dt)
            {
                self.camera.std.pan(bx, by, dt, grid);
            }
        }
        if let Some((_, position)) = avatar_of(&self.campaign) {
            self.camera.follow(self.stage.ground(), position);
        }
        if !self.camera.std.third_person {
            self.camera.clamp(self.size);
        }
        self.camera.std.update(dt);
    }

    /// The SF2 `(x, z)` of the ground under a pixel.
    ///
    /// The player's rig picks, also while a take draws: the original takes no orders in a cutscene
    /// at all, so the input lane drops them (`SF2-CUT-INPUT`) rather than mapping them through the
    /// picture.
    #[must_use]
    pub fn ground_at_pixel(&self, pixel: (f32, f32), viewport: (u32, u32)) -> Option<[f32; 2]> {
        self.camera
            .ground_at_pixel(self.stage.ground(), self.size, pixel, viewport)
    }

    /// The pixel the ground at SF2 `(x, z)` shows at.
    #[must_use]
    pub fn aim_ground(&self, x: f32, z: f32, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let ground = self.stage.ground();
        self.camera
            .project(ground, [x, ground.height_at(x, z), z], viewport)
    }

    /// The pixel the avatar's body (one unit above its feet) shows at.
    #[must_use]
    pub fn aim_avatar(&self, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let (_, p) = avatar_of(&self.campaign)?;
        self.camera
            .project(self.stage.ground(), [p[0], p[1] + 1.0, p[2]], viewport)
    }

    /// The pixel the first living figure tagged `tag` shows at.
    #[must_use]
    pub fn aim_figure(&self, tag: &str, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let p = self
            .campaign
            .game()
            .world()
            .living_tagged(tag)
            .next()?
            .position;
        self.camera
            .project(self.stage.ground(), [p[0], p[1] + 1.0, p[2]], viewport)
    }

    /// The avatar's SF2 `(x, z)`.
    #[must_use]
    pub fn avatar_position(&self) -> Option<[f32; 2]> {
        avatar_of(&self.campaign).map(|(_, p)| [p[0], p[2]])
    }

    /// A snapshot of the game for a scripted run.
    #[must_use]
    pub fn probe(&self) -> Probe {
        let game = self.campaign.game();
        let world = game.world();
        let counts = self.stage.counts();
        let host = self.campaign.host();
        let main = host.main.borrow();
        // The picture camera of the last frame: the take's (or still camera's) placement when one
        // drew, the player's rig otherwise (`SF2-CUT-CAMERA`, `SF2-CUT-HANDOVER`).
        let player = self
            .camera
            .view(self.stage.ground())
            .render_camera(self.viewport.0, self.viewport.1);
        let (eye, look, fov, take, cutscene, still) = match &self.picture {
            Some(picture) => (
                picture.camera.eye.to_array(),
                picture.camera.target.to_array(),
                picture.camera.fov_y_degrees,
                picture.take.clone().unwrap_or_default(),
                true,
                picture.still,
            ),
            None => (
                player.eye.to_array(),
                player.target.to_array(),
                player.fov_y_degrees,
                String::new(),
                false,
                false,
            ),
        };
        let avatar = avatar_of(&self.campaign).map(|(id, p)| {
            let from = self.avatar_from.unwrap_or([p[0], p[2]]);
            AvatarProbe {
                x: p[0],
                z: p[2],
                job: format!("{:?}", world.running_job(id).unwrap_or(JobKind::Idle)),
                moved: (p[0] - from[0]).hypot(p[2] - from[1]),
            }
        });
        let caption = self.caption_at(world.tick());
        Probe {
            phase: IN_GAME.to_string(),
            map: self.campaign.map().to_string(),
            tick: world.tick(),
            paused: self.paused,
            errors: self.errors.len(),
            world_figures: world
                .entities()
                .iter()
                .filter(|e| e.class == EntityClass::Figure && e.alive)
                .count(),
            world_entities: world.entities().len(),
            render_figures_drawn: counts.figures_drawn,
            render_figures_failed: counts.figures_failed.values().sum(),
            render_boxes: counts.boxes_shown,
            render_things_drawn: counts.things_drawn,
            render_trees_drawn: counts.trees_drawn,
            render_water_regions: counts.water_regions,
            render_frames: self.stats.frames,
            script_build_failures: self.campaign.build_failures().len(),
            script_fired: self.script.fired,
            script_fired_distinct: main.fired_transitions.len(),
            script_unknown_classes: host.unknown_classes().len(),
            script_unmodelled: game.unmodelled().len(),
            script_cutscene: world.cutscenes().active().is_some(),
            script_lines: self.script.lines,
            script_choices: self.offered().len(),
            script_last_line: world
                .cutscenes()
                .lines()
                .last()
                .map(|line| line_text(line, &self.texts))
                .unwrap_or_default(),
            cutscene_bars: self.in_cutscene,
            cutscene_hud: !self.in_cutscene,
            cutscene_speaker: caption
                .as_ref()
                .map(|caption| caption.speaker.clone())
                .unwrap_or_default(),
            cutscene_text: caption.map(|caption| caption.text).unwrap_or_default(),
            avatar,
            camera: CameraProbe {
                x: self.camera.std.target[0],
                z: self.camera.std.target[1],
                yaw: self.camera.std.yaw,
                distance: self.camera.std.distance,
                step: self.camera.std.step,
                third: self.camera.std.third_person,
                eye,
                look,
                fov,
                take,
                cutscene,
                still,
            },
        }
    }

    /// The text the overlay shows now.
    #[must_use]
    pub fn overlay_content(&self) -> Content {
        // A scene's letterbox and subtitle draw instead of the status line and notices
        // (`SF2-CUT-LETTERBOX`); whether the engine hides the HUD windows is open (probe P5), so
        // OpenForce hides them, which is what the scene wants the player to see.
        if self.in_cutscene {
            return Content::default();
        }
        let world = self.campaign.game().world();
        let tick = world.tick();
        let counts = self.stage.counts();
        let map = self
            .campaign
            .map()
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        let failed: usize = counts.figures_failed.values().sum();
        let status = format!(
            "{map}  tick {tick}  fired {}  figures {} ({failed} boxed){}",
            self.script.fired,
            counts.figures,
            if self.paused { "  PAUSED" } else { "" },
        );
        let mut speech: Vec<String> = self
            .script
            .shown
            .iter()
            .filter(|l| tick.saturating_sub(l.at) <= LINE_TICKS)
            .map(|l| l.text.clone())
            .collect();
        let extra = speech.len().saturating_sub(MAX_LINES);
        speech.drain(..extra);
        let errors = self
            .errors
            .iter()
            .skip(self.errors.len().saturating_sub(MAX_SHOWN_ERRORS))
            .cloned()
            .collect();
        let choices = self
            .offered()
            .iter()
            .take(7)
            .enumerate()
            .map(|(at, (_, text))| format!("{}  {text}", at + 1))
            .collect();
        Content {
            status,
            errors,
            speech,
            choices,
        }
    }

    /// The frame's seconds: the wall clock's, or the fixed ticks of a scripted run.
    fn frame_seconds(&mut self) -> (std::time::Duration, f32) {
        let now = Instant::now();
        let elapsed = self
            .last_frame
            .replace(now)
            .map(|then| now.saturating_duration_since(then));
        if let Some(elapsed) = elapsed {
            self.stats.frame_ms.push(elapsed.as_secs_f32() * 1000.0);
        }
        let elapsed = elapsed.unwrap_or_default();
        let budget = sf_render::frame_tick_budget();
        let seconds = if budget > 0 {
            budget as f32 * crate::clock::tick_length().as_secs_f32()
        } else {
            elapsed.as_secs_f32().min(MAX_CAMERA_DT)
        };
        (elapsed, seconds)
    }

    /// The pose updates and transforms the renderer can take now.
    fn stage_frame(&mut self, alpha: f32) -> (Vec<Mat4>, Vec<MeshUpdate>) {
        let mut updates = self.stage.frame(alpha);
        if self.whole_scene {
            // The renderer still holds the previous map: draw it as it last was.
            return (self.last_transforms.clone(), Vec::new());
        }
        updates.retain(|u| u.mesh < self.handed.meshes);
        let mut transforms = self.stage.transforms();
        transforms.truncate(self.handed.nodes);
        self.last_transforms.clone_from(&transforms);
        (transforms, updates)
    }
}

fn ms(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1000.0
}

fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written beside and renamed, so a failed write keeps the previous save.
    let partial = path.with_extension("part");
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

/// SF2 has no fog of war yet (`SF2-WORLD-FOG` is open): every frame draws without a veil.
impl sf_render::VeilSource for Sf2Game {
    fn fog_veil(&mut self) -> sf_render::fogveil::VeilState {
        sf_render::fogveil::VeilState::default()
    }
}

impl LiveApp for Sf2Game {
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        self.viewport = viewport;
        if let Some(action) = self.input.event(event) {
            if self.in_cutscene {
                // SF2-CUT-INPUT: the engine swaps the game's key and mouse handlers for the
                // cutscene ones. The only key that does anything is the skip key (Space here);
                // a click, a wheel, a camera key and a drag reach nothing.
                if action == Action::Centre {
                    self.skip_cutscene(false);
                }
            } else {
                self.act(action, viewport);
            }
        }
    }

    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        self.viewport = viewport;
        self.stats.frames += 1;
        let started = Instant::now();
        let (elapsed, seconds) = self.frame_seconds();
        // A pause leaves the clock as it is, so the figures stand where they were drawn.
        let due = if self.paused {
            0
        } else {
            self.clock.advance(elapsed, sf_render::frame_tick_budget())
        };
        let before_ticks = Instant::now();
        for _ in 0..due {
            self.sim_tick();
        }
        // A held cutscene key repeats (`SF2-CUT-INPUT`): the first press cut the line it found,
        // and a repeat arms the skip word so the rest of the scene runs out with no hold.
        if self.in_cutscene && self.input.repeat_skip(seconds) {
            self.skip_cutscene(true);
        }
        let ticks_ms = ms(before_ticks);
        self.audio.update(elapsed);
        self.move_camera(seconds, viewport);
        let alpha = self.clock.alpha();
        // What the picture draws: the take's (or still camera's) placement when the world reports
        // one, the player's rig otherwise (`SF2-CUT-HANDOVER`).
        let view = self.camera.view(self.stage.ground());
        let player_camera = view.render_camera(viewport.0, viewport.1);
        let picture = self.cutscene_picture(player_camera.fov_y_degrees, alpha);
        let eye = picture.as_ref().map_or(player_camera.eye, |p| p.camera.eye);
        // The tree LOD measures from the eye the frame really draws from (`SF2-RENDER-TREE-STAGE`).
        self.stage.set_view(eye.to_array());
        let before_pose = Instant::now();
        let (transforms, mesh_updates) = self.stage_frame(alpha);
        let pose_ms = ms(before_pose);
        let content = self.overlay_content();
        let std = &self.camera.std;
        let third = std.third_person;
        // `image` is the constructor with every effect off; the picture is dropped again.
        let mut frame = LiveFrame::image(sf_render::gpu::Frame {
            width: 0,
            height: 0,
            rgba8: Vec::new(),
        });
        frame.overlay = None;
        // A take (or a still camera) draws its own eye, look-at point and field of view; without
        // one the player's rig does (`SF2-CUT-HANDOVER`).
        frame.camera = picture.as_ref().map_or(player_camera, |p| p.camera);
        frame.transforms = transforms;
        frame.mesh_updates = mesh_updates;
        let before_text = Instant::now();
        frame.hud = if self.in_cutscene {
            let caption = self.caption_at(self.campaign.game().world().tick());
            self.cutscene_screen.layer(caption.as_ref(), viewport)
        } else {
            self.overlay.layer(&content, viewport)
        };
        let text_ms = ms(before_text);
        frame.pointer_lock = if self.input.dragging() {
            PointerLock::Pin
        } else {
            PointerLock::Free
        };
        frame.fog_shift = Some(std.distance);
        frame.shadow_half = Some(if third {
            THIRD_PERSON_SHADOW_HALF
        } else {
            standard_shadow_half(std.distance)
        });
        frame.shadow_focus = (!third).then_some(std.distance);
        frame.tick = self.campaign.game().world().tick();
        frame.weather = self.options.scripted.then_some(WeatherKind::Clear);
        let (scene_ms, handed) = std::mem::take(&mut self.handover);
        self.stats.work.push(FrameWork {
            scene_ms,
            handed,
            ticks_ms,
            pose_ms,
            text_ms,
            frame_ms: ms(started),
        });
        self.picture = picture;
        frame
    }
    fn wants_exit(&self) -> bool {
        self.exit
    }

    fn take_scene(&mut self) -> Option<Scene> {
        let started = Instant::now();
        if self.whole_scene {
            self.whole_scene = false;
            let scene = self.initial_scene();
            self.handover = (ms(started), true);
            return Some(scene);
        }
        let growth = self.stage.take_growth()?;
        self.handed = Handed::of(self.stage.scene());
        self.stats.growths += 1;
        self.handover = (ms(started), true);
        Some(growth)
    }

    fn scene_rejected(&mut self) {
        self.whole_scene = true;
    }

    fn capture_request(&mut self) -> Option<PathBuf> {
        let due = self
            .capture
            .as_ref()
            .is_some_and(|(at, _)| self.stats.frames >= *at);
        if !due {
            return None;
        }
        self.capture.take().map(|(_, path)| path)
    }

    fn capture_done(&mut self, path: &Path, result: Result<(u32, u32), String>) {
        match &result {
            Ok((w, h)) => println!("captured {} ({w}x{h})", path.display()),
            Err(e) => self.error(format!("capture {} failed: {e}", path.display())),
        }
        self.captured = Some(result);
    }

    fn ignores_close_request(&self) -> bool {
        self.options.scripted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: SpeechKind, speaker: &str, text: &str) -> SpeechLine {
        SpeechLine {
            kind,
            text_tag: "Bor0".to_string(),
            speaker: speaker.to_string(),
            text: text.to_string(),
            tail: 0,
        }
    }

    #[test]
    fn a_line_shows_its_text_or_its_tag() {
        let texts = Texts::of(&[("Known", "<yes>Brother.")]);
        assert_eq!(
            line_text(&line(SpeechKind::Say, "Einar", "Hallo"), &texts),
            "Einar: [Bor0] Hallo"
        );
        let mut known = line(SpeechKind::Say, "Einar", "Hallo");
        known.text_tag = "Known".to_string();
        assert_eq!(line_text(&known, &texts), "Einar: Brother.");
        assert_eq!(
            line_text(&line(SpeechKind::CutSceneSay, "pl_HumanAvatar", ""), &texts),
            "pl_HumanAvatar: [Bor0]"
        );
        assert_eq!(
            line_text(&line(SpeechKind::OutCry, "", "Ha"), &texts),
            "[Bor0] Ha (outcry)"
        );
    }

    #[test]
    fn expression_cues_are_not_shown() {
        assert_eq!(
            without_cues("<wave><ehigh>Wusste ich, <erelease>zur\u{fc}ck? <point>"),
            "Wusste ich, zur\u{fc}ck?"
        );
        // Not a cue: text with angle brackets stays.
        assert_eq!(without_cues("a < b > c <1>"), "a < b > c <1>");
        assert_eq!(without_cues("Ende <"), "Ende <");
    }

    #[test]
    fn frame_times_are_least_middle_greatest() {
        let stats = RunStats {
            frame_ms: vec![5.0, 1.0, 9.0],
            work: vec![FrameWork::default(); 3],
            ..RunStats::default()
        };
        assert_eq!(stats.frame_times(), Some((1.0, 5.0, 9.0)));
        let slow = stats.slowest(2);
        assert_eq!(slow.len(), 2);
        assert_eq!(slow.first().map(|s| s.frame), Some(4));
        assert!(frame_report(&stats).len() == 4);
        assert_eq!(RunStats::default().frame_times(), None);
    }
}
