// SPDX-License-Identifier: GPL-3.0-or-later
//! The bottom-left portraits alive and off the frame (round 44, UI-01-89).
//!
//! The original draws the figure's model into the detail view's viewport every frame, so the
//! bust breathes in the figure's idle clip. Ours poses the looping idle clip at [`BUST_FPS`]
//! steps a second ([`GameUi::animate_busts`]: skinning only, the triangles and textures are
//! shared) and renders the pictures on the [`BustWorker`] thread; a finished picture replaces the
//! shown one on a later frame and repaints the detail zone. Selecting a figure therefore costs
//! the frame nothing: the picture appears when the worker is done, never stalls the game.
//!
//! Only the single selected unit's detail portrait animates (the owner's round-47 finding): the
//! multi-selection panel's small portraits hold the pose their bust was built with (idle, first
//! frame) and are rendered once per selection change and size, never per step.
//!
//! **Only the idle** (round 29, UI-01-R29-portrait29-1): the view's own drawer stands on draw job
//! 1 (the "nothing" group) whatever the figure's world job is, so the portrait never walks, swings
//! or casts - the owner's "shaky and active, mimicking every real animation" was ours.

use super::*;
use sf_render::figure_anim::ClipKind;
use sf_ui::bustjob::Done;

/// Animation steps a second (a modest rate: a step re-renders the visible portraits).
pub const BUST_FPS: f32 = 10.0;

/// The rate the dialog's portraits are posed at while a dialog is open (r51; FACE-02-20 had 25
/// for a speaking face head).
pub const FACE_BUST_FPS: f32 = 30.0;

/// Whether the dialog's portraits step on the wall clock (a player's run); a scenario clears it
/// so its captures repeat on the game clock.
pub static DIALOG_WALL_CLOCK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

thread_local! {
    /// The spoken line the talk movie runs for, and the clock time that line began (see
    /// [`line_seconds`]).
    static TALK_LINE: std::cell::Cell<Option<(u64, f32)>> = const { std::cell::Cell::new(None) };
}

/// The spoken lines begun so far: each `DialogCmd::Speak` takes the next value, so two lines with
/// the same text still have different talk-clock keys.
static SPOKEN_LINES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Note that the dialog began a spoken line, and return its clock key (see [`line_seconds`]).
pub fn spoken_line_started() -> u64 {
    SPOKEN_LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// Seconds since the spoken line `key` began, on the clock `now` (ours, r56). A new key starts
/// its talk movie at 0, as each line does in the engine; the same key keeps its start, so a
/// line's movie runs on from where it was.
pub fn line_seconds(started: &mut Option<(u64, f32)>, key: u64, now: f32) -> f32 {
    match *started {
        Some((k, at)) if k == key => (now - at).max(0.0),
        _ => {
            *started = Some((key, now));
            0.0
        }
    }
}

const TAG_SEL: u64 = 1;
const TAG_HERO: u64 = 2;
/// The NPC speaker's dialog portrait (round 47, talk-r47 item 1): it plays per step like the
/// hero's, in the speaker's talk movie or the talking idle.
const TAG_NPC: u64 = 3;
/// The hero's dialog portrait (UI-01-195: 0x00A422E0 puts the player's avatar in the right
/// square); it plays per step while a dialog is open. A high tag of its own: the selection cells
/// count up from [`TAG_CELL`].
const TAG_DIALOG_HERO: u64 = 1 << 16;
/// The cutscene speaker's portrait (CUTSCENE-01-05b), above the cell tags and the dialog hero.
const TAG_CUTSCENE: u64 = 1 << 17;
/// The equipment page's dressed hero (its detail view) and the character buttons' faces.
pub(super) const TAG_INV_HERO: u64 = 4;
/// The character buttons' faces: one tag per button (`TAG_INV_FACE + i`, 5..=10), because the
/// bust worker keeps only the latest job of a tag - with one shared tag only the last button's
/// face was ever rendered (hud-r50).
pub(super) const TAG_INV_FACE: u64 = 5;
const TAG_INV_FACE_END: u64 = TAG_INV_FACE + sf_ui::charwin::CHARACTER_BUTTONS as u64;
/// The quick-select avatar button's head (between the character faces and the cells).
const TAG_AVATAR: u64 = 15;
const TAG_CELL: u64 = 16;

/// What a request was made for, to ask for each state once: (owner key, step, size).
pub(super) type Asked = (u32, u32, (u32, u32));

/// The single detail view's picture as the probe reads it (round 25, portrait25b;
/// UI-01-241): the model-unit rows the engine's fixed window shows, and the rows
/// the figure's ink occupies in the picture that window made (row 0 is the picture's top edge).
#[derive(Clone, Copy, Debug)]
pub struct DetailFrame {
    /// The model-unit rows the picture shows (0x00A33120); `None` when the figure is framed by its
    /// own `camera.des` row instead of the fixed window.
    pub shown: Option<(f32, f32)>,
    /// The figure's top and bottom row in the picture.
    pub ink: (u32, u32),
    /// The picture's height in pixels.
    pub height: u32,
}

impl DetailFrame {
    /// Where the figure's top row falls in the picture: 0 at its top edge, 1 at its foot.
    pub fn top_share(&self) -> f32 {
        self.ink.0 as f32 / self.height.max(1) as f32
    }
}

/// The first and last row of `pic` that draws something visible: a row counts as ink when a pixel
/// stands above the capture's own threshold - the picture's channels are premultiplied, so the
/// largest channel *is* the colour it lays over the black backdrop (a nearly transparent sliver
/// is not drawn and does not count).
fn ink_rows(pic: &Surface) -> Option<(u32, u32)> {
    let has_ink = |y: u32| {
        (0..pic.width()).any(|x| {
            pic.pixel(x, y)
                .is_some_and(|p| p[0].max(p[1]).max(p[2]) > 12)
        })
    };
    let top = (0..pic.height()).find(|y| has_ink(*y))?;
    let bottom = (0..pic.height()).rev().find(|y| has_ink(*y))?;
    Some((top, bottom))
}

/// The skinned model of a figure in the live scene.
pub(crate) fn model_of(
    live: &sf_render::live::LiveScene,
    slot: u16,
) -> Option<&sf_render::figure_model::FigureModel> {
    let figure = live.figures.iter().find(|f| f.index == slot)?;
    live.models.get(figure.model?)
}

/// The clip the detail portrait shows for a figure (UI-01-R29-portrait29-1).
///
/// **The portrait is on draw job 1, the "nothing" group, and nothing hands it the figure's world
/// job.** The view builds its own figure drawer (`0x00A33A10` -> `0x007D8790`) and writes the
/// drawer's job word `+0x2C` as **1** right after it (`0x00A33A10`, `mov word ptr [eax+0x2c], 1`).
/// That word is the drawer's draw job (`0x007DB510` compares it against `0x47`/`0x4A`, the shot
/// jobs, and `0x008ACBA0` reads it on the view's per-frame draw). The per-frame update that would
/// set it from the figure's sim job and run the job's movie pick (`0x007D8B00` -> `0x007DC050` ->
/// `0x007DBE10` -> `0x007DB5F0`) has **no caller in the UI layer**: its only callers are
/// `0x007D95B0`, `0x007DA0C0`, `0x007DA730`, `CDrwFigureObject_vt8` (`0x008AC410`) and
/// `CDrwFigureObject_vt14` (`0x008AAF50`) - the world's figure objects and the placement helpers.
/// So the portrait never takes a walk, fight, cast or die movie, and never the pick's talk, war
/// idle or hashed `Special1..6` either: it stands in job 1, the nothing group, whose library
/// registration (`object_figure_init.lua`) is the plain `idle`.
///
/// Ours before round 29 fed it the world's drawn movie, so the portrait mimicked every real
/// animation and jumped by the attack's crouch (measured: ink 13/156 idle against 49/156 attack,
/// UI-01-241). That made the picture "shaky and active" while the original's stands still.
/// `idle_seconds` is the bust step clock: the idle breathes at [`BUST_FPS`]. Which engine function
/// turns draw job 1 into the drawer's movie and clip time is this item's open part (UI-01-235).
pub(crate) fn portrait_clip(
    speaker: Option<sf_ui::Speaker>,
    talk: (u8, f32),
    idle_seconds: f32,
) -> (ClipKind, u8, f32) {
    match speaker {
        // A speaking figure plays its talk movie (`0x007DB5F0`'s IS_TALKING branch).
        Some(sf_ui::Speaker::Hero) => (ClipKind::Talk, talk.0, talk.1),
        // Job 1's modifier-0 movie: the library's `idle` (see the doc comment above).
        _ => {
            let (clip, variant) = portrait_idle();
            (clip, variant, idle_seconds)
        }
    }
}

/// The movie job 1's portrait stands in (UI-01-R29-portrait29-1): the plain `idle`. Job 1 is the
/// library's `kGdJobGroupNothing`, and every figure family registers its `kDrwAnimDefault` as
/// `idle` (`object_figure_init.lua`, lines 283-290 / 419-427 / 544-550); a library that ships no
/// idle ends on `kGdJobDefault` = `idle` (line 283). No step and no hash reach it: the pick that
/// would hash `slot + step` into `Special1..6` runs only from the world update `0x007D8B00`, which
/// no UI code calls. Passing the figure's job flags or a step here would invent a variant the
/// engine's portrait never shows.
pub(crate) fn portrait_idle() -> (ClipKind, u8) {
    (ClipKind::Idle, 0)
}

impl GameUi {
    /// Pose the visible busts into the current step of their idle loop. Called every frame; it
    /// works once per step. The detail portrait draws job 1's own idle movie whatever the figure's
    /// world job is (UI-01-R29-portrait29-1), so it needs nothing from the sim beyond the figure.
    pub fn animate_busts(
        &mut self,
        live: &sf_render::live::LiveScene,
        art: Option<&sf_render::Art>,
        hero: u16,
        tick: u64,
    ) {
        // A bust keeps the triangles of the model it was built from. When the live scene builds
        // a new model for the figure (the hero equipped a helmet), posing the new vertices into
        // the old triangles shredded the head (r60, owner screenshot avatar_portrait.png): build
        // the bust again from the new model.
        let mut rebuilt = false;
        if self
            .bust
            .as_ref()
            .zip(model_of(live, hero))
            .is_some_and(|(b, m)| !b.matches(m))
        {
            let class = self.bust.as_ref().map(|b| b.class());
            self.bust = super::figure_bust(live, art, hero).map(|b| match class {
                Some(c) => b.with_class(c),
                None => b,
            });
            rebuilt = true;
            // The still avatar button shows the new look once (`pump_pics`).
            self.avatar_look = self.avatar_look.wrapping_add(1);
        }
        if self
            .npc_bust
            .as_ref()
            .zip(self.npc)
            .and_then(|(b, (slot, _))| model_of(live, slot).map(|m| !b.matches(m)))
            .unwrap_or(false)
        {
            if let Some((slot, _)) = self.npc {
                let class = self.npc_bust.as_ref().map(|b| b.class());
                self.npc_bust = super::figure_bust(live, art, slot).map(|b| match class {
                    Some(c) => b.with_class(c),
                    None => b,
                });
                rebuilt = true;
            }
        }
        if let Some((slot, bust)) = self.sel_bust.as_mut() {
            if model_of(live, *slot).is_some_and(|m| !bust.matches(m)) {
                if let Some(fresh) = super::figure_bust(live, art, *slot) {
                    *bust = fresh.with_class(bust.class());
                    rebuilt = true;
                }
            }
        }
        for (slot, bust) in self.cutscene_busts.iter_mut() {
            if model_of(live, *slot).is_some_and(|m| !bust.matches(m)) {
                if let Some(fresh) = super::figure_bust(live, art, *slot) {
                    *bust = fresh.with_class(bust.class());
                    rebuilt = true;
                }
            }
        }
        if rebuilt {
            self.bust_step = u32::MAX;
        }
        // The cutscene line's portrait state (CUTSCENE-01-05b): the speaker's slot, the tick
        // its speech ends, the line's talk clock key and the text hash that picks its variant.
        let cutscene_line = self
            .cutscene
            .as_ref()
            .and_then(|s| s.line())
            .map(|l| (l.slot, l.until, l.talk_key, l.text_hash));
        let cutscene_pose_key = cutscene_line
            .and_then(|(slot, until, talk_key, _)| slot.map(|slot| (slot, talk_key, tick < until)));
        // Game time, so a scenario's captures repeat and a paused game holds the pose.
        let mut step = (tick as u32) / (sf_game::TICKS_PER_SECOND / BUST_FPS as u32).max(1);
        let mut seconds = step as f32 / BUST_FPS;
        // The dialog's portraits move at [`FACE_BUST_FPS`] of wall time (the engine redraws its
        // views every frame; the game's 10 ticks a second showed a talk movie at 10 pictures a
        // second, r51) - and a speaking face head (FACE-02-20) needs it for its mouth. A picture
        // costs 3-13 ms on the bust worker without supersampling (r51), off the frame.
        // Their steps count apart from the game's.
        let face_moving = (self.controller.is_open()
            || cutscene_line.is_some_and(|(slot, _, _, _)| slot.is_some()))
            && DIALOG_WALL_CLOCK.load(std::sync::atomic::Ordering::Relaxed);
        if face_moving {
            static WALL: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let wall = WALL
                .get_or_init(std::time::Instant::now)
                .elapsed()
                .as_secs_f32();
            step = (1 << 31) | ((wall * FACE_BUST_FPS) as u32 & 0x7FFF_FFFF);
            seconds = wall;
        }
        if step == self.bust_step && cutscene_pose_key == self.cutscene_pose_key {
            return;
        }
        self.bust_step = step;
        self.cutscene_pose_key = cutscene_pose_key;
        let yaw = BUST_YAW;
        self.anim_hero = hero;
        // The dialog's two portraits play the speakers' clips (round 47, talk-r47 item 1):
        // the speaker in its talk movie, the listener in the talking idle.
        let view = self.controller.is_open().then(|| self.controller.view());
        let speaker = view.as_ref().and_then(|v| v.speaker);
        // Each line restarts the speaker's talk movie, and the engine's view draws one of the
        // library's talk variants each time (0x008AEDD0): ours hashes the line, render-side,
        // never the sim's RNG.
        let line_key = view.as_ref().map_or(0u64, |v| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            v.text.hash(&mut h);
            h.finish()
        });
        let talk_variant = |model: &sf_render::figure_model::FigureModel| -> u8 {
            let n = model.variant_count(ClipKind::Talk).max(1) as u64;
            (line_key % n) as u8
        };
        // The talk movie runs from the start of its line (ours; see [`line_seconds`]). The clock
        // is keyed on the line's serial, so a repeated text restarts its movie too.
        let clock_key = cutscene_line.map_or_else(
            || SPOKEN_LINES.load(std::sync::atomic::Ordering::Relaxed),
            |(_, _, key, _)| key,
        );
        let talk_seconds = TALK_LINE.with(|c| {
            let mut started = c.get();
            let t = line_seconds(&mut started, clock_key, seconds);
            c.set(started);
            t
        });
        // The hero's bust is posed every step, also while a multi-selection hides the detail
        // view: the quick-select avatar button shows the same head live (r59, ui-r59 item 1).
        // A multi-selection shows the portraits still (the original animates the single
        // selection only, item 46): the hero's head holds its pose and is not rendered again.
        let multi = self.selection_portraits() > 0;
        if let (false, Some(bust), Some(model)) = (multi, self.bust.as_ref(), model_of(live, hero))
        {
            let (clip, variant, t) =
                portrait_clip(speaker, (talk_variant(model), talk_seconds), seconds);
            self.detail_clip = Some((hero, clip));
            self.bust = Some(bust.reposed_variant(model, clip, variant, t, yaw));
        }
        if self.controller.is_open() {
            if let (Some(bust), Some((slot, _))) = (self.npc_bust.as_ref(), self.npc) {
                if let Some(model) = model_of(live, slot) {
                    let (clip, variant, t) = if speaker == Some(sf_ui::Speaker::Npc) {
                        (ClipKind::Talk, talk_variant(model), talk_seconds)
                    } else {
                        (ClipKind::TalkIdle, 0, seconds)
                    };
                    self.npc_bust = Some(bust.reposed_variant(model, clip, variant, t, yaw));
                }
            }
        }
        if let Some((slot, bust)) = self.sel_bust.as_mut().filter(|(s, _)| *s != hero) {
            if let Some(model) = model_of(live, *slot) {
                let (clip, variant, t) = portrait_clip(None, (0, 0.0), seconds);
                self.detail_clip = Some((*slot, clip));
                *bust = bust.reposed_variant(model, clip, variant, t, yaw);
            }
        }
        // The cutscene speaker's portrait (CUTSCENE-01-05b): the same renderer and clip pick as
        // the dialog speaker, speaking for its line (the sim sets IS_TALKING while the speech
        // plays) and standing in the idle once the speech ends (the line stays until the next
        // line or the end; the original's line timer is never started).
        if let Some((Some(slot), until, _, text_hash)) = cutscene_line {
            if let Some(bust) = self.cutscene_busts.get_mut(&slot) {
                if let Some(model) = model_of(live, slot) {
                    let (clip, variant, t) = if tick < until {
                        let n = model.variant_count(ClipKind::Talk).max(1) as u64;
                        (ClipKind::Talk, (text_hash % n) as u8, talk_seconds)
                    } else {
                        portrait_clip(None, (0, 0.0), seconds)
                    };
                    *bust = bust.reposed_variant(model, clip, variant, t, yaw);
                }
            }
        }
        // The multi-selection panel's portraits stay still: their busts keep the first idle
        // pose they were built with and are rendered once per selection change (see the module
        // head), so no pose or picture is renewed per step here.
    }

    /// The clip the detail portrait was last posed in, and the figure it showed (the scenario
    /// probe `ui.portrait` reads it): job 1's idle movie (UI-01-R29-portrait29-1; the engine's
    /// detail view draws its own drawer on draw job 1, so a fighting unit's portrait stands), or
    /// the talk movie while a dialog's speaker is that figure.
    pub fn detail_clip(&self) -> Option<(u16, ClipKind)> {
        self.detail_clip
    }

    /// The bust the single detail view's picture is made from: the selected figure's (when it is
    /// not the avatar), else the hero's own - the same choice `pump_pics` makes.
    fn detail_bust(&self) -> Option<&Bust> {
        match self.sel_bust.as_ref().filter(|(s, _)| *s != self.anim_hero) {
            Some((_, b)) => Some(b),
            None => self.bust.as_ref(),
        }
    }

    /// The picture the single detail view draws: the selected figure's when it is not the avatar
    /// (the worker's finished `sel_pic`), else the hero's detail picture from `busts`.
    fn detail_picture(&self) -> Option<&Surface> {
        match self.sel_bust.as_ref().filter(|(s, _)| *s != self.anim_hero) {
            Some((slot, _)) => self
                .sel_pic
                .as_ref()
                .filter(|(s, _, _)| s == slot)
                .map(|(_, _, pic)| pic),
            None => self.busts.as_ref().map(|(_, _, _, detail)| detail),
        }
    }

    /// The detail view's frame (round 25, portrait25b; UI-01-241), for the scenario
    /// probe: the model-unit rows the engine's fixed window shows, and where the figure's ink
    /// lies in the picture the window made. The camera reads no pose (0x00A33120), so a swinging
    /// figure's ink moves down inside this unchanged frame; a camera that followed a node would
    /// keep the ink's top at the same row.
    pub fn detail_frame(&self) -> Option<DetailFrame> {
        let pic = self.detail_picture()?;
        let (top, bottom) = ink_rows(pic)?;
        Some(DetailFrame {
            shown: self.detail_bust().and_then(|b| b.window_shown(DETAIL_VIEW)),
            ink: (top, bottom),
            height: pic.height(),
        })
    }

    /// Whether the single detail view shows nothing of the selected figure (no `camera.des`
    /// row and no fixed window, 0x00A32A10; UI-01-119), for the scenario probe.
    pub fn detail_empty(&self) -> Option<bool> {
        self.sel_bust
            .as_ref()
            .map(|(_, b)| b.shows_nothing(DETAIL_VIEW))
    }

    /// The eye pull of the single detail view's per-model camera for the selected figure
    /// (`None`: no selected figure's bust; 0 for a hero-class figure or one without a camera
    /// row), for the scenario probe.
    pub fn detail_eye_pull(&self) -> Option<f32> {
        self.sel_bust.as_ref().map(|(_, b)| {
            if b.uses_model_camera() {
                sf_ui::modelcam::eye_pull_for(sf_ui::hud::DETAIL_WINDOW.2)
            } else {
                0.0
            }
        })
    }

    /// A hash of the head the quick-select avatar button shows, for the scenario probe.
    pub fn hero_button_ink(&self) -> Option<u32> {
        let (_, pic, _, _) = self.busts.as_ref()?;
        Some(pic.rgba8().iter().fold(0x811C_9DC5, |h: u32, b| {
            (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
        }))
    }

    /// Render the hero's bust pictures from the bust as it stands now (the load's, before the
    /// first tick poses it): what the first paint of a load does before the tick's bust step
    /// (PERF-01-R27-perf240-1: the avatar button's still picture keeps the load's pose).
    pub fn prime_bust_pictures(&mut self, viewport: (u32, u32)) {
        let scale = UiScale::filling(viewport.0.max(1), viewport.1.max(1));
        self.pump_pics(scale);
        self.ensure_busts(scale);
    }

    /// Take the finished pictures and ask for the ones the current step still lacks. Cheap when
    /// nothing changed; never renders on the calling thread.
    pub(super) fn pump_pics(&mut self, scale: UiScale) {
        for done in self.bust_worker.poll() {
            self.accept_pic(done, scale);
        }
        // A cutscene line's portrait is ready before its frame is painted: a new speaker or size
        // renders its first picture synchronously here; the animation steps follow on the worker.
        self.ensure_cutscene_pic(scale);
        self.pics_pending = false;
        // The equipment page's pictures may still be rendering on the worker.
        self.pics_pending |= self.inv_pics_outstanding > 0;
        let n = self.selection_portraits();
        self.portrait_pics.resize_with(n, || ((0, 0), None));
        let step = self.bust_step;
        let hero = self.anim_hero;
        // The quick-select avatar button (top bar) is a STILL picture (round 62, the owner's
        // decision: it moved with the animation, the original's is still). `ensure_busts`
        // renders it once per window size, next to the detail view's picture; it is renewed
        // when the hero's model changed (an item put on or off), never per step.
        if let (Some(bust), Some((avatar, _, _, _))) = (self.bust.as_ref(), self.busts.as_ref()) {
            let want = (0, self.avatar_look, *avatar);
            let stale = self.avatar_step != self.avatar_look;
            self.pics_pending |= stale;
            if stale && self.asked.get(&TAG_AVATAR) != Some(&want) {
                let view = bust.framing(
                    avatar.0 as f32 / avatar.1.max(1) as f32,
                    sf_ui::bust::ENGINE_PORTRAIT,
                );
                self.bust_worker.submit(
                    TAG_AVATAR,
                    (0, self.avatar_look, 0),
                    bust.clone(),
                    *avatar,
                    view,
                );
                self.asked.insert(TAG_AVATAR, want);
            }
        }
        if n == 0 {
            // The single detail view (the multi-selection panel hides it).
            if let Some((slot, bust)) = self.sel_bust.as_ref().filter(|(s, _)| *s != hero) {
                let size = self.hud.detail_pixels(scale);
                let stale = !self
                    .sel_pic
                    .as_ref()
                    .is_some_and(|(s, d, _)| s == slot && *d == size)
                    || self.sel_step != step;
                let want = (u32::from(*slot), step, size);
                self.pics_pending |= stale;
                if stale && self.asked.get(&TAG_SEL) != Some(&want) {
                    let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
                    // The detail view is 166 canvas pixels wide: a per-model camera pulls its
                    // eye back (0x00A32A10, UI-01-111); its height is its share of the
                    // screen-wide projection (0x00B078F0, UI-01-117).
                    self.bust_worker.submit(
                        TAG_SEL,
                        (u32::from(*slot), step, 0),
                        bust.clone()
                            .with_view(sf_ui::hud::DETAIL_WINDOW.2, sf_ui::hud::DETAIL_WINDOW.3),
                        size,
                        view,
                    );
                    self.asked.insert(TAG_SEL, want);
                }
            } else if let (Some(bust), Some((_, _, detail, _))) =
                (self.bust.as_ref(), self.busts.as_ref())
            {
                // The hero's detail view (the avatar's picture is rendered when the size
                // changes). While a dialog runs the detail view is hidden: the hero's square is
                // drawn below, at the engine's 167 x 167 view instead.
                if !self.controller.is_open() {
                    let want = (0, step, *detail);
                    self.pics_pending |= self.hero_step != step;
                    if self.hero_step != step && self.asked.get(&TAG_HERO) != Some(&want) {
                        let view =
                            bust.framing(detail.0 as f32 / detail.1.max(1) as f32, DETAIL_VIEW);
                        self.bust_worker.submit(
                            TAG_HERO,
                            (0, step, 0),
                            bust.clone(),
                            *detail,
                            view,
                        );
                        self.asked.insert(TAG_HERO, want);
                    }
                }
            }
        }
        // The dialog's two portraits, per step: the first pictures come synchronously from
        // `ensure_busts` / `ensure_npc_pic`, the steps replace them off the frame.
        if self.controller.is_open() {
            let hero_size = sf_ui::hud::portrait_pixels(sf_ui::hud::DIALOG_PORTRAIT_RIGHT, scale);
            if let Some(bust) = self.bust.as_ref() {
                let shown = self
                    .dialog_hero_pic
                    .as_ref()
                    .is_some_and(|(s, _)| *s == hero_size)
                    && self.dialog_hero_step == step;
                self.pics_pending |= !shown;
                let want = (0, step, hero_size);
                if !shown && self.asked.get(&TAG_DIALOG_HERO) != Some(&want) {
                    let view =
                        bust.framing(hero_size.0 as f32 / hero_size.1.max(1) as f32, DETAIL_VIEW);
                    let square = bust.clone().with_view(
                        sf_ui::hud::DIALOG_PORTRAIT_RIGHT.2,
                        sf_ui::hud::DIALOG_PORTRAIT_RIGHT.3,
                    );
                    self.bust_worker
                        .submit(TAG_DIALOG_HERO, (0, step, 0), square, hero_size, view);
                    self.asked.insert(TAG_DIALOG_HERO, want);
                }
            }
            if let Some(bust) = self.npc_bust.as_ref() {
                let size = sf_ui::hud::portrait_pixels(sf_ui::hud::DIALOG_PORTRAIT_LEFT, scale);
                let shown =
                    self.npc_pic.as_ref().is_some_and(|(s, _)| *s == size) && self.npc_step == step;
                self.pics_pending |= !shown;
                let want = (0, step, size);
                if !shown && self.asked.get(&TAG_NPC) != Some(&want) {
                    let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
                    let square = bust.clone().with_view(
                        sf_ui::hud::DIALOG_PORTRAIT_LEFT.2,
                        sf_ui::hud::DIALOG_PORTRAIT_LEFT.3,
                    );
                    self.bust_worker
                        .submit(TAG_NPC, (0, step, 0), square, size, view);
                    self.asked.insert(TAG_NPC, want);
                }
            }
        }
        // The cutscene speaker's portrait, per step (CUTSCENE-01-05b): its first picture for a
        // speaker or size came from `ensure_cutscene_pic`; each animation step is rendered off
        // the frame like the dialog squares.
        if let Some(slot) = self.cutscene.as_ref().and_then(|s| s.portrait_slot()) {
            let size = sf_ui::hud::portrait_pixels(crate::cutscene::PORTRAIT, scale);
            let shown = self
                .cutscene_pic
                .as_ref()
                .is_some_and(|(s, z, _)| *s == slot && *z == size)
                && self.cutscene_step == step;
            self.pics_pending |= !shown;
            let want = (self.cutscene_epoch, slot, step, size);
            if !shown && self.cutscene_asked != Some(want) {
                if let Some(bust) = self.cutscene_busts.get(&slot) {
                    let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
                    let square = bust
                        .clone()
                        .with_view(crate::cutscene::PORTRAIT.2, crate::cutscene::PORTRAIT.3);
                    self.bust_worker.submit(
                        TAG_CUTSCENE,
                        (self.cutscene_epoch, step, u32::from(slot)),
                        square,
                        size,
                        view,
                    );
                }
                self.cutscene_asked = Some(want);
            }
        }
        for i in 0..n {
            let size = sf_ui::hud::portrait_pixels(sf_ui::hud::multi_window(n, i), scale);
            let Some(bust) = self.portraits.get(i).and_then(|p| p.bust.as_ref()) else {
                continue;
            };
            let tag = TAG_CELL + i as u64;
            // A still portrait: one picture per selection change and size, not per step.
            let want = (self.portrait_epoch, 0, size);
            let shown = self
                .portrait_pics
                .get(i)
                .is_some_and(|p| p.0 == size && p.1.is_some() && self.cell_step.get(i) == Some(&0));
            self.pics_pending |= !shown;
            if !shown && self.asked.get(&tag) != Some(&want) {
                // Only a hero's cell has a bust: the cell shows the hero's quick-select face
                // (0x00A48170 asks the owner for it), so it frames as the hero buttons do: the
                // portrait atlas's camera (0x007DF350, UI-01-117).
                let view = bust.framing(
                    size.0 as f32 / size.1.max(1) as f32,
                    bust.portrait_view(super::ctrlgroups::QUICK_SELECT_VIEW),
                );
                self.bust_worker.submit(
                    tag,
                    (self.portrait_epoch, 0, i as u32),
                    bust.clone(),
                    size,
                    view,
                );
                self.asked.insert(tag, want);
            }
        }
    }

    /// Wait (up to 3 s) until every picture of the current step is in: a capture shows exactly
    /// the step's pose, so a scenario's captures repeat. The frame loop never calls this.
    pub(super) fn settle_pics(&mut self, scale: UiScale) {
        let started = std::time::Instant::now();
        loop {
            self.pump_pics(scale);
            if !self.pics_pending || started.elapsed().as_secs_f32() > 3.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    /// Store a finished picture when it is still the one wanted.
    ///
    /// (See [`sel_pic_owes`] for what a selection picture repaints.)
    fn accept_pic(&mut self, done: Done, scale: UiScale) {
        let Done {
            tag,
            meta,
            size,
            pic,
        } = done;
        match tag {
            TAG_SEL => {
                if self
                    .sel_bust
                    .as_ref()
                    .is_some_and(|(s, _)| u32::from(*s) == meta.0)
                {
                    // Only the box that differs from the shown picture repaints (the bust
                    // breathes a little between steps). A first picture, another figure's or
                    // another size's has no such box: the whole zone repaints (a box kept from
                    // earlier steps cut a new figure's picture to it, O5-8/O5-10).
                    let shown = self.sel_pic.as_ref().map(|(s, z, p)| (*s, *z, p));
                    match sel_pic_owes(shown, meta.0 as u16, size, &pic) {
                        Some(Some(b)) => {
                            self.bust_diff =
                                Some(self.bust_diff.take().map_or(b, |kept| kept.union(b)));
                        }
                        Some(None) => {}
                        None => self.bust_whole = true,
                    }
                    self.sel_pic = Some((meta.0 as u16, size, pic));
                    self.sel_step = meta.1;
                    self.pics_rev += 1;
                }
            }
            TAG_HERO => {
                let detail = self.hud.detail_pixels(scale);
                if let Some((_, _, d_size, d)) = self.busts.as_mut() {
                    if *d_size == size && size == detail {
                        // An identical picture (a paused game holds the pose) changes nothing:
                        // the zone's key stays and the zone is not repainted.
                        let box_ = d.diff_bounds(&pic);
                        if box_.is_some() {
                            *d = pic;
                            self.hero_step = meta.1;
                            self.pics_rev += 1;
                            // Several steps can land between two repaints: the boxes union.
                            self.bust_diff = match (self.bust_diff.take(), box_) {
                                (Some(kept), Some(new)) => Some(kept.union(new)),
                                (kept, other) => kept.or(other),
                            };
                        }
                    }
                }
            }
            TAG_AVATAR => {
                if let Some((a_size, a, _, _)) = self.busts.as_mut() {
                    if *a_size == size && a.diff_bounds(&pic).is_some() {
                        *a = pic;
                        self.avatar_step = meta.1;
                        // The frame repaints the avatar zone with the pictures' damage.
                        self.pics_rev += 1;
                        self.avatar_rev += 1;
                    } else if *a_size == size {
                        self.avatar_step = meta.1;
                    }
                }
            }
            TAG_NPC => {
                // A late picture after the dialog closed is dropped: the square is gone.
                if self.controller.is_open() {
                    self.npc_pic = Some((size, pic));
                    self.npc_step = meta.1;
                    self.pics_rev += 1;
                }
            }
            TAG_DIALOG_HERO => {
                // The hero's square of the running dialog; dropped with the window like the NPC's.
                if self.controller.is_open() {
                    self.dialog_hero_pic = Some((size, pic));
                    self.dialog_hero_step = meta.1;
                    self.pics_rev += 1;
                }
            }
            TAG_CUTSCENE => {
                // The cutscene speaker's portrait: a picture of an older cutscene, speaker or size
                // is dropped; a new line of the same speaker keeps its picture until the step.
                let current = self.cutscene.as_ref().and_then(|s| s.portrait_slot());
                let want = sf_ui::hud::portrait_pixels(crate::cutscene::PORTRAIT, scale);
                let slot = u16::try_from(meta.2).unwrap_or(u16::MAX);
                if meta.0 == self.cutscene_epoch && current == Some(slot) && size == want {
                    let changed = match self.cutscene_pic.as_ref() {
                        Some((s, z, old)) => {
                            *s != slot || *z != size || old.diff_bounds(&pic).is_some()
                        }
                        None => true,
                    };
                    if changed {
                        self.cutscene_pic = Some((slot, size, pic));
                        self.cutscene_pic_rev = self.cutscene_pic_rev.wrapping_add(1);
                        self.pics_rev += 1;
                    }
                    self.cutscene_step = meta.1;
                }
            }
            TAG_INV_HERO => {
                // A picture of the epoch it was asked for; a changed outfit or a new window
                // size asks again (its epoch differs and this picture is dropped). A dropped
                // job is still finished: the outstanding count follows it either way, or a
                // dropped picture left the count up and `pics_pending` never cleared.
                if meta.0 == self.inv_epoch {
                    if let Some(w) = self.window.as_mut() {
                        w.set_hero_picture(Some(pic));
                    }
                    self.inv_pic = Some((size, meta.0));
                }
                self.inv_pics_outstanding = self.inv_pics_outstanding.saturating_sub(1);
                // The picture is drawn inside the window: its rectangle repaints (O5-43).
                self.touch_windows();
            }
            t if (TAG_INV_FACE..TAG_INV_FACE_END).contains(&t) => {
                let i = meta.0 as usize;
                if meta.1 == self.inv_epoch && i < sf_ui::charwin::CHARACTER_BUTTONS {
                    if self.inv_face_pics.len() < sf_ui::charwin::CHARACTER_BUTTONS {
                        self.inv_face_pics
                            .resize(sf_ui::charwin::CHARACTER_BUTTONS, None);
                    }
                    if let Some(slot) = self.inv_face_pics.get_mut(i) {
                        *slot = Some(pic);
                    }
                    if let Some(w) = self.window.as_mut() {
                        w.set_character_faces(self.inv_face_pics.clone());
                    }
                    self.touch_windows();
                }
                // A finished job counts down even when its epoch moved on and its picture
                // was dropped (see TAG_INV_HERO above).
                self.inv_pics_outstanding = self.inv_pics_outstanding.saturating_sub(1);
            }
            t if t >= TAG_CELL => {
                let i = meta.2 as usize;
                if meta.0 == self.portrait_epoch && i < self.portrait_pics.len() {
                    if let Some(slot) = self.portrait_pics.get_mut(i) {
                        *slot = (size, Some(pic));
                    }
                    if self.cell_step.len() <= i {
                        self.cell_step.resize(i + 1, u32::MAX);
                    }
                    if let Some(s) = self.cell_step.get_mut(i) {
                        *s = meta.1;
                    }
                    // A multi-selection cell's picture is not the detail bust: the narrow
                    // box no longer covers the zone's change.
                    self.bust_whole = true;
                    self.pics_rev += 1;
                }
            }
            _ => {}
        }
    }
}

/// What a newly finished picture of the selected figure owes the detail zone, measured against
/// the picture shown now (`shown`: its figure slot, size and pixels): `Some(Some(box))` the box the
/// two differ in (the bust breathing between steps), `Some(None)` nothing (the same pixels),
/// `None` the whole zone - there is no picture of the same figure at the same size to compare
/// with (a first picture, a new selection, a resized window). A box kept from earlier steps never
/// stands for a new figure's picture: it cut the picture to it (the head or a side left black,
/// O5-8/O5-10).
pub(super) fn sel_pic_owes(
    shown: Option<(u16, (u32, u32), &Surface)>,
    slot: u16,
    size: (u32, u32),
    pic: &Surface,
) -> Option<Option<Rect>> {
    match shown {
        Some((was, was_size, old)) if was == slot && was_size == size => Some(old.diff_bounds(pic)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{line_seconds, spoken_line_started};

    #[test]
    fn the_same_text_spoken_twice_restarts_the_talk_movie_at_zero() {
        // Two Speak commands with identical text: each begins its own line, so each key differs.
        let mut started = None;
        let first = spoken_line_started();
        assert_eq!(line_seconds(&mut started, first, 5.0), 0.0);
        assert!((line_seconds(&mut started, first, 6.0) - 1.0).abs() < 1e-6);
        let second = spoken_line_started();
        assert_ne!(first, second);
        assert_eq!(line_seconds(&mut started, second, 7.0), 0.0);
    }

    #[test]
    fn a_new_line_restarts_the_talk_movie_at_zero() {
        let mut started = None;
        // The first line begins at clock 5.0 s: its movie is at 0, then runs on.
        assert_eq!(line_seconds(&mut started, 11, 5.0), 0.0);
        assert!((line_seconds(&mut started, 11, 6.5) - 1.5).abs() < 1e-6);
        // A second line begins at 9.0 s: its movie restarts at 0, not at the clock's phase.
        assert_eq!(line_seconds(&mut started, 22, 9.0), 0.0);
        assert!((line_seconds(&mut started, 22, 9.25) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn the_same_line_keeps_its_start_and_never_runs_backwards() {
        let mut started = Some((7, 3.0));
        assert!((line_seconds(&mut started, 7, 4.0) - 1.0).abs() < 1e-6);
        // A clock that steps back (a paused or reset game) holds at 0 rather than going negative.
        assert_eq!(line_seconds(&mut started, 7, 2.0), 0.0);
    }

    /// Round 29 (UI-01-R29-portrait29-1): the detail portrait draws job 1, the nothing group, and
    /// never the world movie. The view builds its own drawer (0x00A33A10 -> 0x007D8790) and
    /// writes its job word +0x2C as 1 (0x00A33A10, `mov word ptr [eax+0x2c], 1`); the only
    /// per-frame writer of that word is 0x007D8B00 -> 0x007DC050 -> 0x007DBE10 -> the pick
    /// 0x007DB5F0, and 0x007D8B00 has no UI caller - its callers are the world figure objects
    /// 0x008AC410 / 0x008AAF50 and the placement helpers. So a walking, fighting or casting
    /// figure still stands in the portrait (job 1 is `kGdJobGroupNothing`, whose registration in
    /// every family's `object_figure_init.lua` is the plain `idle`), and only a dialogue's speaker
    /// takes the talk movie.
    #[test]
    fn the_portrait_stands_in_the_idle_whatever_the_figure_does() {
        use super::{portrait_clip, portrait_idle, ClipKind};
        // Job 1's modifier-0 movie is the plain idle for every figure.
        assert_eq!(portrait_idle(), (ClipKind::Idle, 0));
        // The world cannot reach it: an attack in progress is not the portrait's clip, and the
        // idle breathes at the bust clock, never at a world clip's phase.
        assert_eq!(
            portrait_clip(None, (0, 0.0), 2.5),
            (ClipKind::Idle, 0, 2.5),
            "a walking or fighting figure's portrait still stands, at the bust step clock"
        );
        assert_eq!(portrait_clip(None, (0, 0.0), 0.0), (ClipKind::Idle, 0, 0.0));
        // A figure that talks keeps its talk movie (the pick's IS_TALKING branch).
        assert_eq!(
            portrait_clip(Some(sf_ui::Speaker::Hero), (4, 0.75), 2.5),
            (ClipKind::Talk, 4, 0.75)
        );
        // ...and an NPC speaker's own portrait is drawn through the NPC path, not this one.
        assert_eq!(
            portrait_clip(Some(sf_ui::Speaker::Npc), (4, 0.75), 2.5),
            (ClipKind::Idle, 0, 2.5)
        );
        // The pick takes no step: every call answers the same clip, so a scenario's captures
        // cannot drift to another special the way a hashed step would.
        assert_eq!(portrait_idle(), portrait_idle(), "the pick takes no clock");
    }
}
