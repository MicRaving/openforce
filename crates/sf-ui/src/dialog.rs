// SPDX-License-Identifier: GPL-3.0-or-later
//! The dialog window: the turn state machine and the box drawn in the bottom panel
//! (`DIALOG-01-05`, `-06`, `-09`; art `ui_bgr_bottom_dialog`, `UI-01-31`).
//!
//! # The protocol (`DIALOG-01-03`)
//!
//! The script sends the UI a *talk step* ([`TalkStep`], command 0x1F5C): the NPC's line, one
//! forced continuation (`Answer{}`) or a list of choices (`OfferAnswer{}`). The UI answers with
//! the chosen id (0x1F5D) and, when the window closes, with the end message (0x1F5B). The
//! controller here is the UI side of that exchange. It is **pure**: the caller feeds it talk
//! steps, clicks and one [`VoiceStatus`] per game tick, and it returns [`DialogCmd`]s (play this
//! clip, set this talking flag, send this answer) for the caller to carry out.
//!
//! # Turns (`DIALOG-01-06`, trace T-001)
//!
//! * One *turn* per non-empty line: the NPC's `Say`, and the player's forced `Answer` or chosen
//!   `OfferAnswer`. Empty lines make no turn ("no text, move on").
//! * A turn lasts as long as its speech clip plus [`TURN_TAIL_TICKS`] (4): the seven turns of
//!   T-001 are 4 or 5 ticks longer than their clips (hero turns exactly 4). A click ends it early
//!   (T-000: the player skipped clips).
//! * NPC turn to hero turn: **0 ticks** (the same tick). A forced `Answer{}` is sent
//!   [`ANSWER_LEAD_TICKS`] (2) ticks after the clip ends, two before the turn does: the script
//!   needs three ticks to reply, so the next line starts one tick after the turn (T-001: hero to
//!   NPC and NPC to NPC are both 1 tick; `RemoveDialog` of answer 7 shows one tick after the last
//!   turn). Offered choices wait for a click, then the hero speaks the chosen line.
//! * A step with **no answer at all** (no `Answer{}` and no `OfferAnswer{}`) is the
//!   conversation's last: the window shows its line and closes itself when that line's turn
//!   is over — at once when the step has no line. No key or click is needed
//!   (`DIALOG-01-23`: 0x00A42000's empty answer grid is the terminal state, not a wait).
//!   Only a step with answers waits: offers stay until the player clicks one, and the ending
//!   row added by 0x00A42370 ("ESC Exit") is the explicit leave. The script's own
//!   `EndDialog()` ([`DialogController::script_end`]) closes the window as before.
//!
//! Draft: the colour ids map to white/blue by speaker (the palette at 0xA195D0 is unread), and a
//! line with no playable clip lasts [`fallback_ticks`] ticks.

use sf_render::hud::{FontAtlas, Rect, Surface};

use crate::skin::UiScale;
use crate::text::FontSet;
use crate::viewport::CANVAS_WIDTH;

/// Who is speaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    Npc,
    Hero,
}

/// One line of a step: the speech/text key, the displayed text and the colour id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub tag: String,
    pub text: String,
    pub colour: u32,
}

impl Line {
    /// No tag and no text: no turn.
    pub fn is_empty(&self) -> bool {
        self.tag.is_empty() && self.text.is_empty()
    }
}

/// An answer the script accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerOption {
    pub id: u32,
    pub line: Line,
}

/// A `CGdsTalk` as the window sees it (`DIALOG-01-05`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TalkStep {
    /// The NPC's line (empty: the NPC says nothing this step).
    pub message: Line,
    /// The single `Answer{}` continuation.
    pub forced: Option<AnswerOption>,
    /// The `OfferAnswer{}` choices, in script order.
    pub offers: Vec<AnswerOption>,
}

/// Whether the clip of the current turn is still playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceStatus {
    Playing,
    Done,
    /// No clip is playing (no sound system, or the file is missing): the turn runs on a
    /// text-length timer.
    Absent,
}

/// What the caller must do for the controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogCmd {
    /// Start the speech clip of `tag` (NPC bank for the NPC, the avatar's bank for the hero).
    Speak { speaker: Speaker, tag: String },
    /// Stop the clip of the turn that was skipped.
    StopSpeech,
    /// Set or clear IS_TALKING on the speaker's figure.
    Talking { speaker: Speaker, on: bool },
    /// Message 0x1F5D: the player chose answer `id`.
    Answer(u32),
    /// Message 0x1F5B: the player closed the dialog.
    End,
    /// The window closed.
    Closed,
}

/// Ticks a turn lasts after its clip ends (calibrated on T-001: the seven turns are the clip plus
/// 4 or 5 ticks; draft for the cause).
pub const TURN_TAIL_TICKS: u32 = 4;
/// Ticks after the clip ends at which a forced answer goes out (T-001).
pub const ANSWER_LEAD_TICKS: u32 = 2;

/// Ticks a line lasts when it has no clip: ten, plus one per two characters, at most 80
/// (draft).
pub fn fallback_ticks(text: &str) -> u32 {
    let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    (10 + chars / 2).min(80)
}

/// Ticks a turn may run past its fallback estimate while the shell still reports the clip
/// playing (round 62): the turn ends anyway and the conversation goes on. The engine paces a
/// forced chain with its own one-second pump (DIALOG-01-24), so a window never waits on one
/// line forever; without this bound a stalled sound path (a voice that never reports its end,
/// seen in the round-62 diagnosis) stalls the dialog at its first skip.
pub const PLAY_BOUND_TICKS: u32 = 50;

/// What happens when the current turn is over.
#[derive(Clone, Debug, PartialEq, Eq)]
enum After {
    /// The hero speaks `line`, then `answer` is sent.
    Hero { line: Line, answer: u32 },
    /// One tick later, send `answer`.
    Answer(u32),
    /// Show the choices.
    Choose(Vec<AnswerOption>),
    /// The step has no answer at all: the conversation ends when the turn is over
    /// (DIALOG-01-23; the engine's empty answer grid closes the window).
    End,
    /// The turn's forced answer already went out during its tail: nothing follows the turn
    /// (the script answers with the next step).
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Closed,
    /// The begin message is out; the script's first step is not here yet.
    Opening,
    /// Between the answer message and the script's next step (after an empty chosen offer).
    Waiting,
    Speaking {
        speaker: Speaker,
        line: Line,
        ticks: u32,
        fallback: u32,
        skipped: bool,
        after: After,
    },
    /// The clip is over; the turn (and its IS_TALKING) lasts a few ticks more.
    Tail {
        speaker: Speaker,
        line: Line,
        /// Ticks the clip ran.
        clip: u32,
        /// Ticks since the clip ended.
        elapsed: u32,
        answered: bool,
        after: After,
    },
    Gap {
        left: u32,
        then: Gap,
    },
    Choosing(Vec<AnswerOption>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Gap {
    Answer(u32),
}

/// A line the window showed, for logs and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownLine {
    pub speaker: Speaker,
    pub tag: String,
    pub text: String,
    /// The line's colour id (a [`PALETTE`] index).
    pub colour: u32,
    /// The controller tick the turn started on (ticks counted from `open`).
    pub started: u64,
    /// How many ticks the turn lasted (0 while it runs).
    pub length: u32,
}

/// What the window shows right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DialogView {
    /// Who speaks the current line (`None` while the window waits between steps).
    pub speaker: Option<Speaker>,
    /// The current line (round 62, the owner's decision): only one line shows, always in the
    /// left text block — the hero's line as much as the NPC's. While the window offers answers
    /// it is the NPC's last line, the question the answers belong to.
    pub text: String,
    pub colour: u32,
    /// The choices, while the window waits for one.
    pub options: Vec<AnswerOption>,
    /// Whether the window shows the "ESC Exit" hint. Round 62 (owner): the hint sits at the
    /// bottom right the whole conversation, not only under a step that offers answers.
    pub esc_ends: bool,
}

/// The turn state machine of one dialog.
#[derive(Clone, Debug)]
pub struct DialogController {
    phase: Phase,
    clock: u64,
    history: Vec<ShownLine>,
    /// Where the running conversation's turns begin in `history`: the window's text is only
    /// refilled inside one conversation, a new one starts on an empty text block (round 64:
    /// a step without a line showed the previous conversation's last line).
    since: usize,
    /// Ticks the window has waited in [`Phase::Opening`] / [`Phase::Waiting`] for a step the
    /// script owes it (DIALOG-01-27).
    silent: u32,
    /// The script's reply to an answer that is already out, delivered while the answering turn
    /// still runs its tail: it waits for the turn's end (DIALOG-01-28; the engine's line pump
    /// 0x00A42370 builds the next line from the script's queued steps, so a reply never cuts the
    /// turn short - T-001's hero turns are clip plus tail).
    queued: Option<TalkStep>,
}

/// How many ticks the window waits for a step the script never sends before the conversation
/// ends (DIALOG-01-27; ours, 10 s at the sim's 10 Hz: a script answers within a few ticks, the
/// command bus latency is 2 pumps, and the engine's own guard ends once the talk target is no
/// valid one - the bound covers a valid target whose machine says nothing).
pub const SILENT_BOUND_TICKS: u32 = 100;

impl Default for DialogController {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogController {
    pub fn new() -> Self {
        Self {
            phase: Phase::Closed,
            clock: 0,
            history: Vec::new(),
            since: 0,
            silent: 0,
            queued: None,
        }
    }

    /// Whether a dialog is open (the window shows).
    pub fn is_open(&self) -> bool {
        self.phase != Phase::Closed
    }

    /// Whether the window waits for the player to pick an answer.
    pub fn is_choosing(&self) -> bool {
        matches!(self.phase, Phase::Choosing(_))
    }

    /// The close guard `CUiDialog` 0x00A41DD0 (`DIALOG-01-18`): whether Escape is refused right
    /// now. The guard refuses a close (returns 1) while the dialog's current entry is a script
    /// condition that is still running — the NPC's machine owes the window its next step — and
    /// the talk target is still a valid one (`0x0069A020`). OpenForce carries the first half as
    /// the between-steps phases: [`Phase::Opening`] (the begin message is out, the first step has
    /// not arrived), [`Phase::Gap`] (the player picked, the answer has not gone out) and
    /// [`Phase::Waiting`] (an answer went out, the script's next step has not arrived). While a
    /// line plays or the window offers answers the guard stands aside: Escape (and the "ESC Exit"
    /// row) ends the conversation as before.
    ///
    /// The validator half (DIALOG-01-27): `target_valid` says whether the talk target is still a
    /// valid one (it lives and stands idle). A target that died or turned to a fight no longer
    /// holds the window: the guard stands aside and Escape closes it.
    pub fn close_refused(&self, target_valid: bool) -> bool {
        target_valid
            && matches!(
                self.phase,
                Phase::Opening | Phase::Gap { .. } | Phase::Waiting
            )
    }

    /// Every line shown since the controller was made, in order.
    pub fn history(&self) -> &[ShownLine] {
        &self.history
    }

    /// The talk began (message 0x1F5A is out); the window opens on the script's first step.
    pub fn open(&mut self) {
        if self.phase == Phase::Closed {
            self.phase = Phase::Opening;
            self.clock = 0;
            self.silent = 0;
            self.queued = None;
            self.since = self.history.len();
        }
    }

    /// The script sent a talk step (command 0x1F5C).
    pub fn on_talk(&mut self, step: TalkStep) -> Vec<DialogCmd> {
        if self.phase == Phase::Closed {
            // A step with no open window: the talk was closed meanwhile; ignore it.
            return Vec::new();
        }
        // The reply to the running turn's answer: shown when that turn is over (DIALOG-01-28).
        if matches!(self.phase, Phase::Tail { answered: true, .. }) {
            self.queued = Some(step);
            return Vec::new();
        }
        let after = Self::after_of(&step);
        if step.message.is_empty() {
            return self.finish_without_turn(after);
        }
        let message = step.message;
        self.start_turn(Speaker::Npc, message, after)
    }

    /// The script ran `EndDialog()` (command 0x1FA0): the window closes, and the close message
    /// goes back to the script.
    pub fn script_end(&mut self) -> Vec<DialogCmd> {
        if self.phase == Phase::Closed {
            return Vec::new();
        }
        let mut cmds = Vec::new();
        match &self.phase {
            Phase::Speaking { speaker, .. } => {
                cmds.push(DialogCmd::StopSpeech);
                cmds.push(DialogCmd::Talking {
                    speaker: *speaker,
                    on: false,
                });
            }
            Phase::Tail { speaker, .. } => cmds.push(DialogCmd::Talking {
                speaker: *speaker,
                on: false,
            }),
            _ => {}
        }
        cmds.extend(self.close());
        cmds
    }

    /// The player clicked: the running turn ends early. Returns whether a turn was running.
    pub fn skip(&mut self) -> bool {
        match &mut self.phase {
            Phase::Speaking { skipped, .. } => {
                *skipped = true;
                true
            }
            Phase::Tail { elapsed, .. } => {
                *elapsed = TURN_TAIL_TICKS;
                true
            }
            _ => false,
        }
    }

    /// The player picked the choice with answer `id`.
    pub fn choose(&mut self, id: u32) -> Vec<DialogCmd> {
        let Phase::Choosing(options) = &self.phase else {
            return Vec::new();
        };
        let Some(option) = options.iter().find(|o| o.id == id).cloned() else {
            return Vec::new();
        };
        if option.line.is_empty() {
            self.phase = Phase::Gap {
                left: 1,
                then: Gap::Answer(id),
            };
            return Vec::new();
        }
        self.start_turn(Speaker::Hero, option.line, After::Answer(id))
    }

    /// One game tick. `voice` says whether the current turn's clip still plays.
    pub fn tick(&mut self, voice: VoiceStatus) -> Vec<DialogCmd> {
        self.clock += 1;
        if !matches!(self.phase, Phase::Opening | Phase::Waiting) {
            self.silent = 0;
        }
        match std::mem::replace(&mut self.phase, Phase::Closed) {
            Phase::Speaking {
                speaker,
                line,
                ticks,
                fallback,
                skipped,
                after,
            } => {
                let ticks = ticks + 1;
                let over = skipped
                    || match voice {
                        VoiceStatus::Done => true,
                        // The clip still plays: hold, but never outlive the fallback estimate
                        // plus the play bound (round 62; a stalled voice must not stall the
                        // conversation).
                        VoiceStatus::Playing => ticks >= fallback + PLAY_BOUND_TICKS,
                        VoiceStatus::Absent => ticks >= fallback,
                    };
                if !over {
                    self.phase = Phase::Speaking {
                        speaker,
                        line,
                        ticks,
                        fallback,
                        skipped,
                        after,
                    };
                    return Vec::new();
                }
                // The turn is over while the shell still says the clip plays (the play bound):
                // the voice must not run on under the next line or a closed window.
                if !skipped && voice == VoiceStatus::Playing {
                    let mut early = vec![DialogCmd::StopSpeech];
                    early.extend(self.end_turn(speaker, ticks, after, false));
                    return early;
                }
                if skipped {
                    // A click ends the turn at once: no tail, and a forced answer goes out at
                    // once (round 62: a skip must not add its own pause before the next line —
                    // the natural path overlaps the script's reply with the tail, a skip has
                    // none to hide it in).
                    let mut cmds = Vec::new();
                    if voice == VoiceStatus::Playing {
                        cmds.push(DialogCmd::StopSpeech);
                    }
                    cmds.extend(self.end_turn(speaker, ticks, after, true));
                    return cmds;
                }
                self.phase = Phase::Tail {
                    speaker,
                    line,
                    clip: ticks,
                    elapsed: 0,
                    answered: false,
                    after,
                };
                Vec::new()
            }
            Phase::Tail {
                speaker,
                line,
                clip,
                elapsed,
                mut answered,
                after,
            } => {
                let elapsed = elapsed + 1;
                let mut cmds = Vec::new();
                if let (After::Answer(id), false, true) =
                    (&after, answered, elapsed >= ANSWER_LEAD_TICKS)
                {
                    cmds.push(DialogCmd::Answer(*id));
                    answered = true;
                }
                if elapsed < TURN_TAIL_TICKS {
                    self.phase = Phase::Tail {
                        speaker,
                        line,
                        clip,
                        elapsed,
                        answered,
                        after,
                    };
                    return cmds;
                }
                let after = match (after, answered) {
                    // The answer is out; only the turn's end is left.
                    (After::Answer(_), true) => After::Nothing,
                    (other, _) => other,
                };
                cmds.extend(self.end_turn(speaker, clip + elapsed, after, false));
                cmds
            }
            Phase::Gap { left, then } => {
                if left > 1 {
                    self.phase = Phase::Gap {
                        left: left - 1,
                        then,
                    };
                    return Vec::new();
                }
                match then {
                    Gap::Answer(id) => {
                        self.phase = Phase::Waiting;
                        vec![DialogCmd::Answer(id)]
                    }
                }
            }
            // The window waits for a step the script owes it. A script that never sends it
            // (the NPC's machine has no such handler now, or its handler says nothing) must not
            // hold the window for ever: after the bound the conversation ends (DIALOG-01-27).
            waiting @ (Phase::Opening | Phase::Waiting) => {
                self.silent += 1;
                if self.silent >= SILENT_BOUND_TICKS {
                    return self.close();
                }
                self.phase = waiting;
                Vec::new()
            }
            other => {
                self.silent = 0;
                self.phase = other;
                Vec::new()
            }
        }
    }

    /// What the window shows.
    pub fn view(&self) -> DialogView {
        // The exit hint shows the whole conversation (round 62, the owner's decision), not only
        // under a step that has answers.
        let esc_ends = !matches!(self.phase, Phase::Closed | Phase::Opening);
        // Only the current line shows (round 62, the owner's decision), always in the left
        // text block — whoever speaks it. While the window offers answers (and while it waits
        // between steps) the line on show is the last one spoken.
        match &self.phase {
            Phase::Speaking { line, .. } | Phase::Tail { line, .. } => DialogView {
                speaker: self.speaker_of_phase(),
                text: line.text.clone(),
                colour: line.colour,
                options: Vec::new(),
                esc_ends,
            },
            Phase::Choosing(options) => {
                let last = self.history.get(self.since..).and_then(<[ShownLine]>::last);
                DialogView {
                    speaker: None,
                    text: last.map(|l| l.text.clone()).unwrap_or_default(),
                    colour: last.map_or(1, |l| l.colour),
                    options: options.clone(),
                    esc_ends,
                }
            }
            // Waiting for the script's next step (the answer message is out, or a forced
            // answer's turn ended): the last line stays on the window (the engine's text
            // lists are only refilled, never emptied — 0x00A42370).
            Phase::Waiting => {
                let last = self.history.get(self.since..).and_then(<[ShownLine]>::last);
                DialogView {
                    speaker: last.map(|l| l.speaker),
                    text: last.map(|l| l.text.clone()).unwrap_or_default(),
                    colour: last.map_or(1, |l| l.colour),
                    options: Vec::new(),
                    esc_ends,
                }
            }
            _ => DialogView::default(),
        }
    }

    fn speaker_of_phase(&self) -> Option<Speaker> {
        match &self.phase {
            Phase::Speaking { speaker, .. } | Phase::Tail { speaker, .. } => Some(*speaker),
            _ => None,
        }
    }

    fn after_of(step: &TalkStep) -> After {
        if let Some(forced) = &step.forced {
            return if forced.line.is_empty() {
                After::Answer(forced.id)
            } else {
                After::Hero {
                    line: forced.line.clone(),
                    answer: forced.id,
                }
            };
        }
        if !step.offers.is_empty() {
            return After::Choose(step.offers.clone());
        }
        // A step with no answer at all is the conversation's last: the window closes by
        // itself when its line (if any) is through (DIALOG-01-23). The ending row is not what
        // ends it — that row is the leave offered beside a step's answers.
        After::End
    }

    fn start_turn(&mut self, speaker: Speaker, line: Line, after: After) -> Vec<DialogCmd> {
        self.history.push(ShownLine {
            speaker,
            tag: line.tag.clone(),
            text: line.text.clone(),
            colour: line.colour,
            started: self.clock,
            length: 0,
        });
        let cmds = vec![
            DialogCmd::Talking { speaker, on: true },
            DialogCmd::Speak {
                speaker,
                tag: line.tag.clone(),
            },
        ];
        // A terminal step closes at the next one-second pump tick (DIALOG-01-24): with no clip to
        // wait for it holds the pump's floor, not the text-length hold.
        let fallback = if after == After::End {
            fallback_ticks("")
        } else {
            fallback_ticks(&line.text)
        };
        self.phase = Phase::Speaking {
            speaker,
            fallback,
            line,
            ticks: 0,
            skipped: false,
            after,
        };
        cmds
    }

    /// A turn is over after `length` ticks: its flag clears and what follows begins. `fast`
    /// (a skipped turn) sends a forced answer at once instead of one tick later.
    fn end_turn(
        &mut self,
        speaker: Speaker,
        length: u32,
        after: After,
        fast: bool,
    ) -> Vec<DialogCmd> {
        if let Some(shown) = self.history.last_mut() {
            shown.length = length;
        }
        let mut cmds = vec![DialogCmd::Talking { speaker, on: false }];
        cmds.extend(self.after_turn(after, fast));
        cmds
    }

    /// A step with no line for the NPC: go straight to what follows it.
    fn finish_without_turn(&mut self, after: After) -> Vec<DialogCmd> {
        self.after_turn(after, false)
    }

    fn after_turn(&mut self, after: After, fast: bool) -> Vec<DialogCmd> {
        match after {
            After::Hero { line, answer } => {
                self.start_turn(Speaker::Hero, line, After::Answer(answer))
            }
            After::Answer(id) => {
                if fast {
                    self.phase = Phase::Waiting;
                    vec![DialogCmd::Answer(id)]
                } else {
                    self.phase = Phase::Gap {
                        left: 1,
                        then: Gap::Answer(id),
                    };
                    Vec::new()
                }
            }
            After::Choose(options) => {
                self.phase = Phase::Choosing(options);
                Vec::new()
            }
            After::End => self.close(),
            After::Nothing => match self.queued.take() {
                // The script already answered during the tail: its step starts now.
                Some(step) => {
                    self.phase = Phase::Waiting;
                    self.on_talk(step)
                }
                None => {
                    self.phase = Phase::Waiting;
                    Vec::new()
                }
            },
        }
    }

    /// The conversation is over: the window closes and the close message (0x1F5B) goes back to
    /// the script. Used by the script's own `EndDialog()` and by a terminal step, whose empty
    /// answer grid the engine closes by itself (DIALOG-01-23).
    fn close(&mut self) -> Vec<DialogCmd> {
        self.phase = Phase::Closed;
        self.queued = None;
        vec![DialogCmd::End, DialogCmd::Closed]
    }
}

// ----- the box ---------------------------------------------------------------------------------

/// The font of the dialog text: `CUiDialog` Init (`0x00A40E90`) sets font 8 on the NPC text's list
/// box and on the answer grid as on the labels (UI-01-74).
pub const DIALOG_FONT: u8 = 8;
/// The NPC text's list box (`<>lb...`, `0x00A40E90`): x = the left portrait's right edge 166 + 15, y = 94
/// of the panel (panel origin y = 527), 505 - x wide, 132 high (UI-01-74).
pub const TEXT_AREA: (i32, i32, u32, u32) = (181, 527 + 94, 324, 132);
/// The first answer row (canvas pixels): the answer grid `<>sgPCDialog` starts at x = 527, y = 94 of
/// the panel, 850 - 527 - 7 = 316 wide, 136 high in 9 rows (UI-01-74); one row is 15 high.
pub const OPTION_AREA: (i32, i32, u32, u32) = (527, 527 + 94, 316, 15);
/// Visible answer rows (the grid's nine).
pub const MAX_OPTIONS: usize = 9;

/// The engine's colour palette (`UI-01-13`): a line's colour id indexes it. Read from the
/// palette table at 0xC0A468 (36 entries, `0x00RRGGBB`); the ids are the `kMnu_cs*` names in
/// registration order (`Full` 0, `White` 1, ..., `SliderDefault` 34, `DarkOrange` 35 [strings
/// 0xBDDE48..0xBDE09C, decomp index]). A line without `Color` is `ColorWhite` (1); the add-on
/// platforms' answers use `ColorDarkOrange` (35, e.g. `P200`).
pub const PALETTE: [u32; 36] = [
    0xFFFFFF, 0xCBCBCB, 0x000000, 0xFF0000, 0x00FF00, 0x0000FF, 0xCC9933, 0x993300, 0xFF3300,
    0x990000, 0xFFCCCC, 0xFFCCFF, 0xFF00FF, 0xCC3399, 0x660066, 0xCCCCFF, 0x6699CC, 0x3300FF,
    0x333399, 0xCCFFFF, 0x00FFFF, 0x669999, 0xCCFFCC, 0x00CCCC, 0xCCFFCC, 0x33CC00, 0x66FF66,
    0xCCFF00, 0x999933, 0x336600, 0xFFFF00, 0xFFFFCC, 0xCCCC00, 0x666666, 0xD5C98F, 0xCC9913,
];

/// The RGB of a line's colour id; an id outside the palette is white (draft: the engine's
/// read past the table is not traced).
pub fn colour_rgb(id: u32) -> [u8; 3] {
    let value = PALETTE
        .get(usize::try_from(id).unwrap_or(usize::MAX))
        .copied();
    let value = value.unwrap_or(PALETTE[0]);
    [
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    ]
}

/// An area scaled from canvas to window pixels; the extent is rounded like the position.
fn scaled_area(area: (i32, i32, u32, u32), scale: UiScale) -> (i32, i32, u32, u32) {
    let (x, y, w, h) = area;
    let extent = |v: u32, s: f32| (v as f32 * s).round().max(0.0) as u32;
    (
        scale.x(x),
        scale.y(y),
        extent(w, scale.sx),
        extent(h, scale.sy),
    )
}

/// The rectangle of answer row `i`.
pub fn option_rect(i: usize) -> Rect {
    let (x, y, w, h) = OPTION_AREA;
    let step = i32::try_from(i).unwrap_or(0) * i32::try_from(h).unwrap_or(0);
    Rect::new(x, y + step, w, h)
}

/// The rectangle of answer row `i` as an area.
pub fn option_rect_area(i: usize) -> (i32, i32, u32, u32) {
    let r = option_rect(i);
    (r.x, r.y, r.w, r.h)
}

/// The answer row under a canvas position, among `count` rows.
pub fn option_at(count: usize, x: i32, y: i32) -> Option<usize> {
    let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
        return None;
    };
    (0..count.min(MAX_OPTIONS)).find(|i| option_rect(*i).contains(ux, uy))
}

/// The exit hint's right edge (canvas): the answer grid's right edge (UI-01-74); the hint is
/// right-aligned to it on the panel's bottom row (round 62, the owner's decision: the "ESC"
/// hint always at the bottom right).
pub const ESC_HINT_RIGHT: i32 = OPTION_AREA.0 + OPTION_AREA.2 as i32;
/// The height of the exit hint's click rectangle (a label row plus room).
const ESC_HINT_H: i32 = 20;

/// The rectangle of the "ESC Exit" hint (round 62: always shown while the dialog is open, at
/// the bottom right; a click on it ends the conversation like the engine's ending row,
/// `DIALOG-01-18`). `None` while no dialog shows.
pub fn esc_row_rect(view: &DialogView) -> Option<Rect> {
    if !view.esc_ends {
        return None;
    }
    Some(Rect::new(
        ESC_HINT_RIGHT - 160,
        PANEL_BOTTOM - 3 - ESC_HINT_H,
        160,
        ESC_HINT_H as u32,
    ))
}

/// Whether the ending row is under a canvas position.
pub fn esc_row_at(view: &DialogView, x: i32, y: i32) -> bool {
    let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
        return false;
    };
    esc_row_rect(view).is_some_and(|r| r.contains(ux, uy))
}

/// Break `text` into lines no wider than `max_width` by `measure`; a word wider than the line is
/// put on a line of its own. Explicit `\n` start a new line.
pub fn wrap_text(text: &str, max_width: u32, measure: &dyn Fn(&str) -> u32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if line.is_empty() || measure(&candidate) <= max_width {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    lines
}

/// What drawing the box painted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DialogDraw {
    /// Text lines drawn in the left text block.
    pub text_lines: usize,
    /// Answer rows drawn.
    pub options: usize,
}

/// The veil behind the dialog's text (round 62, the owner's decision): a slightly darkened
/// background over the whole text area — the text block and the answer grid, from the name
/// row down to above the panel's end — so the lines stay readable over the lit world. The
/// portrait squares at the panel's ends stay clear.
pub const TEXT_VEIL: (i32, i32, u32, u32) = (173, 598, 668, 162);
/// The veil's alpha (of 255): the owner's decision of 2026-11-21 (UI-01-160), raised from 90
/// because the text was light over a bright ground.
pub const VEIL_ALPHA: u8 = 140;

/// Draw the dialog text and answers at the canvas size (the captures of [`crate::hud::Hud::draw`]).
/// `hover` is the answer row under the pointer. The panel art is drawn by the HUD.
pub fn draw_dialog(
    surface: &mut Surface,
    fonts: &FontSet,
    view: &DialogView,
    hover: Option<usize>,
) -> DialogDraw {
    draw_dialog_scaled(
        surface,
        fonts,
        UiScale::IDENTITY,
        view,
        hover,
        &DialogWords::default(),
    )
}

/// Draw the dialog at a window size (`UI-01-36`): the glyphs come 1:1 from the face sheet of the
/// window's height and only the positions are stretched by `scale`. `fonts` must be loaded for
/// the surface's height (face [`DIALOG_FONT`]).
pub fn draw_dialog_scaled(
    surface: &mut Surface,
    fonts: &FontSet,
    scale: UiScale,
    view: &DialogView,
    hover: Option<usize>,
    words: &DialogWords,
) -> DialogDraw {
    let _ = words;
    let mut drawn = DialogDraw::default();
    let Some(face) = fonts.get(DIALOG_FONT) else {
        return drawn;
    };
    // The veil over the text area, under every line (round 62).
    let (vx, vy, vw, vh) = scaled_area(TEXT_VEIL, scale);
    surface.fill_rect(Rect::new(vx, vy, vw, vh), [0, 0, 0, VEIL_ALPHA]);
    let (x, y, w, h) = scaled_area(TEXT_AREA, scale);
    // A list box row is the face's line height plus one pixel (font 8's "line step" is twice as
    // tall: the lines of a block would stand apart).
    let step = i32::from(face.table().line_height()).max(1) + 1;
    let colour = colour_rgb(view.colour);
    // Only the current line shows, always in the left block (round 62, the owner's decision) —
    // the hero's line as much as the NPC's.
    let lines = wrap_text(&view.text, w, &|s| face.text_width(s));
    let rows = usize::try_from(i32::try_from(h).unwrap_or(0) / step).unwrap_or(0);
    for (i, line) in lines.iter().take(rows).enumerate() {
        let top = y + i32::try_from(i).unwrap_or(0) * step;
        // A one-pixel shadow keeps the text readable over the lit world behind the veil.
        face.draw_text_tinted(surface, x + 1, top + 1, line, [0, 0, 0]);
        face.draw_text_tinted(surface, x, top, line, colour);
        drawn.text_lines += 1;
    }
    draw_options(surface, face, scale, &view.options, hover, &mut drawn);
    drawn
}

fn draw_options(
    surface: &mut Surface,
    face: &FontAtlas,
    scale: UiScale,
    options: &[AnswerOption],
    hover: Option<usize>,
    drawn: &mut DialogDraw,
) {
    for (i, option) in options.iter().take(MAX_OPTIONS).enumerate() {
        let (x, y, w, h) = scaled_area(option_rect_area(i), scale);
        if hover == Some(i) {
            surface.fill_rect(Rect::new(x, y, w, h), [255, 255, 255, 40]);
        }
        let colour = colour_rgb(option.line.colour);
        let mut text = format!("{}. {}", i + 1, option.line.text);
        // A grid cell clips its text: cut the answer where it leaves the cell.
        let room = i32::try_from(w).unwrap_or(0) - 8;
        while !text.is_empty() && i32::try_from(face.text_width(&text)).unwrap_or(0) > room {
            text.pop();
        }
        let top = y + (i32::try_from(h).unwrap_or(0) - i32::from(face.table().line_height())) / 2;
        face.draw_text_tinted(surface, x + 5, top + 1, &text, [0, 0, 0]);
        face.draw_text_tinted(surface, x + 4, top, &text, colour);
        drawn.options += 1;
    }
}

/// The window's own words (UI strings of chunk 2058): the player's label, the continue hint and
/// the ending row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DialogWords {
    /// 4515 "YOU": the label over the hero's turn (`CUiDialog` Init `0x00A40E90`, the label at
    /// x = 640, 280 wide).
    pub you: String,
    /// `[4516] 4517` = "[Space] Continue", the hint built with the engine's `"[%s] %s"`.
    pub hint: String,
    /// 4513 "ESC" and 4514 "Exit": the answer grid's ending row (the line builder 0x00A42370
    /// sets them in the grid's two cells when the step has no forced answer).
    pub esc: String,
    pub exit: String,
}

impl DialogWords {
    pub fn from_strings(strings: &crate::text::UiStrings) -> Self {
        Self {
            you: strings.resolve(4515).unwrap_or("YOU").to_string(),
            hint: format!(
                "[{}] {}",
                strings.resolve(4516).unwrap_or("Space"),
                strings.resolve(4517).unwrap_or("Continue")
            ),
            esc: strings.resolve(4513).unwrap_or("ESC").to_string(),
            exit: strings.resolve(4514).unwrap_or("Exit").to_string(),
        }
    }

    /// The ending row's text: the engine's two cells (the key, then the action) as one line.
    /// Empty when the window has neither word (no string table).
    pub fn end_row(&self) -> String {
        match (self.esc.is_empty(), self.exit.is_empty()) {
            (true, true) => String::new(),
            (true, false) => self.exit.clone(),
            (false, true) => self.esc.clone(),
            (false, false) => format!("{}  {}", self.esc, self.exit),
        }
    }
}

/// Font of the name and hint labels (`CUiDialog` Init sets font 8 on all four).
const LABEL_FONT: u8 = 8;
/// The speaker label (`<>lbNPCHead`, x of the text block, 300 wide) sits on the panel's top
/// row; the hints on its bottom row, 3 px above the panel's end (`<>lbNPCContinue` at the text
/// block's x; the Esc hint right-aligned to the answer grid's right edge, round 62).
/// The row's `y` inside the 241-px panel is 0 in the engine, but the art of the bottom panel starts
/// 67 px lower (canvas y = 594, the detail window's top is 600): at y = 531 the name floated over
/// the world above the box (owner finding r44). The name row is the first row inside the art,
/// level with the portrait windows' top edge (DIALOG-01-21).
const NAME_ROW_Y: i32 = 600;
const NAME_AT: (i32, i32) = (181, NAME_ROW_Y);
const HINT_NPC_AT: i32 = 181;
const PANEL_BOTTOM: i32 = 527 + 241;
const NAME_INK: [u8; 3] = [0xD5, 0xC9, 0x8F];
const HINT_INK: [u8; 3] = [0xCB, 0xCB, 0xCB];

/// The dialog's name and hint labels: the speaker's name over the line, the "[Space]
/// Continue" hint and the "ESC Exit" hint (round 62, the owner's decision: both hints show
/// the whole conversation — Space at the bottom left under the text, Esc at the bottom right).
pub fn draw_dialog_labels(
    surface: &mut Surface,
    fonts: &FontSet,
    scale: UiScale,
    view: &DialogView,
    words: &DialogWords,
    npc_name: &str,
) {
    let Some(face) = fonts.get(LABEL_FONT).or_else(|| fonts.get(DIALOG_FONT)) else {
        return;
    };
    let shown = view.speaker.is_some() || !view.options.is_empty();
    // The speaker's name over the one line (round 62: the name follows whoever speaks; while
    // the window offers answers the question's speaker stays).
    let name = match view.speaker {
        Some(Speaker::Hero) => words.you.clone(),
        _ => npc_name.to_string(),
    };
    if shown && !name.is_empty() {
        face.draw_text_tinted(
            surface,
            scale.x(NAME_AT.0) + 1,
            scale.y(NAME_AT.1) + 1,
            &name,
            [0, 0, 0],
        );
        face.draw_text_tinted(
            surface,
            scale.x(NAME_AT.0),
            scale.y(NAME_AT.1),
            &name,
            NAME_INK,
        );
    }
    // The hints: Space at the bottom left, Esc at the bottom right, both the whole
    // conversation (round 62).
    let line = i32::from(face.table().line_height());
    if !words.hint.is_empty() {
        let top = scale.y(PANEL_BOTTOM - 3) - line;
        face.draw_text_tinted(
            surface,
            scale.x(HINT_NPC_AT) + 1,
            top + 1,
            &words.hint,
            [0, 0, 0],
        );
        face.draw_text_tinted(surface, scale.x(HINT_NPC_AT), top, &words.hint, HINT_INK);
    }
    let esc_text = words.end_row();
    if view.esc_ends && !esc_text.is_empty() {
        let width = face.text_width(&esc_text) as i32;
        let right = scale.x(ESC_HINT_RIGHT);
        let top = scale.y(PANEL_BOTTOM - 3) - line;
        face.draw_text_tinted(surface, right - width + 1, top + 1, &esc_text, [0, 0, 0]);
        face.draw_text_tinted(surface, right - width, top, &esc_text, HINT_INK);
    }
}

/// The canvas is `CANVAS_WIDTH` wide; the text block must fit it.
const _: () = assert!(TEXT_AREA.0 as u32 + TEXT_AREA.2 <= CANVAS_WIDTH);

#[cfg(test)]
mod tests {
    use super::*;

    fn line(tag: &str, text: &str) -> Line {
        Line {
            tag: tag.to_string(),
            text: text.to_string(),
            colour: 0,
        }
    }

    fn option(id: u32, tag: &str, text: &str) -> AnswerOption {
        AnswerOption {
            id,
            line: line(tag, text),
        }
    }

    /// Run `ticks` ticks with the voice playing; collect the commands.
    fn run(c: &mut DialogController, ticks: u32, voice: VoiceStatus) -> Vec<DialogCmd> {
        (0..ticks).flat_map(|_| c.tick(voice)).collect()
    }

    fn captain_begin() -> TalkStep {
        TalkStep {
            message: line("captain001", "Welcome."),
            forced: Some(option(1, "captain001PC", "What place is this?")),
            offers: Vec::new(),
        }
    }

    #[test]
    fn a_forced_answer_makes_an_npc_turn_then_a_hero_turn_then_the_answer() {
        let mut c = DialogController::new();
        c.open();
        let cmds = c.on_talk(captain_begin());
        assert!(cmds.contains(&DialogCmd::Speak {
            speaker: Speaker::Npc,
            tag: "captain001".into()
        }));
        assert!(cmds.contains(&DialogCmd::Talking {
            speaker: Speaker::Npc,
            on: true
        }));
        assert!(run(&mut c, 30, VoiceStatus::Playing).is_empty());
        // The clip ends on the 31st tick; the turn lasts four ticks more, then the NPC stops and
        // the hero starts on the same tick (a 0-tick gap).
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert!(run(&mut c, 3, VoiceStatus::Done).is_empty());
        let cmds = c.tick(VoiceStatus::Done);
        assert_eq!(
            cmds,
            vec![
                DialogCmd::Talking {
                    speaker: Speaker::Npc,
                    on: false
                },
                DialogCmd::Talking {
                    speaker: Speaker::Hero,
                    on: true
                },
                DialogCmd::Speak {
                    speaker: Speaker::Hero,
                    tag: "captain001PC".into()
                },
            ]
        );
        assert_eq!(c.view().speaker, Some(Speaker::Hero));
        run(&mut c, 19, VoiceStatus::Playing);
        // The hero's clip ends; the forced answer goes out two ticks later, two ticks before the
        // turn itself ends.
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert_eq!(c.tick(VoiceStatus::Done), vec![DialogCmd::Answer(1)]);
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert_eq!(
            c.tick(VoiceStatus::Done),
            vec![DialogCmd::Talking {
                speaker: Speaker::Hero,
                on: false
            }]
        );
        let history = c.history();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].speaker, Speaker::Npc);
        assert_eq!(history[0].length, 35, "31 clip ticks and the 4-tick tail");
        assert_eq!(history[1].speaker, Speaker::Hero);
        assert_eq!(history[1].started, 35);
        assert_eq!(history[1].length, 24);
    }

    #[test]
    fn a_reply_that_arrives_in_the_answering_turns_tail_waits_for_the_turns_end() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(captain_begin());
        run(&mut c, 30, VoiceStatus::Playing);
        run(&mut c, 5, VoiceStatus::Done);
        // The hero speaks: a 20-tick clip, then the tail; the answer goes out on the tail's 2nd tick.
        run(&mut c, 19, VoiceStatus::Playing);
        assert!(run(&mut c, 2, VoiceStatus::Done).is_empty());
        assert_eq!(c.tick(VoiceStatus::Done), vec![DialogCmd::Answer(1)]);
        // The script replies on the next tick, inside the tail: nothing changes yet.
        let reply = TalkStep {
            message: line("captain002", "Through the Shadow Pass."),
            forced: None,
            offers: Vec::new(),
        };
        assert!(c.on_talk(reply).is_empty());
        assert_eq!(c.view().speaker, Some(Speaker::Hero));
        assert!(c.tick(VoiceStatus::Done).is_empty());
        // The tail ends: the hero's turn closes and the reply's turn starts on the same tick.
        let cmds = c.tick(VoiceStatus::Done);
        assert_eq!(
            cmds.first(),
            Some(&DialogCmd::Talking {
                speaker: Speaker::Hero,
                on: false
            })
        );
        assert!(cmds.contains(&DialogCmd::Speak {
            speaker: Speaker::Npc,
            tag: "captain002".into()
        }));
        let history = c.history();
        assert_eq!(history.len(), 3);
        assert_eq!(
            history[1].length, 24,
            "the hero's turn is clip plus tail, not cut"
        );
        assert_eq!(history[2].started, 59);
    }

    #[test]
    fn offered_answers_wait_for_a_click_and_then_the_hero_speaks_the_choice() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(TalkStep {
            message: line("captain003", "You are back?"),
            forced: None,
            offers: vec![option(4, "captain003PC", "How do I get to Greyfell?")],
        });
        // The clip ends, the tail runs out, then the choices show.
        run(&mut c, 4, VoiceStatus::Done);
        assert!(!c.is_choosing());
        c.tick(VoiceStatus::Done);
        assert!(c.is_choosing());
        assert_eq!(c.view().options.len(), 1);
        assert_eq!(c.view().text, "You are back?");
        // Nothing happens while the window waits.
        assert!(run(&mut c, 50, VoiceStatus::Absent).is_empty());
        assert!(c.is_choosing());
        // An unknown id picks nothing.
        assert!(c.choose(9).is_empty());
        let cmds = c.choose(4);
        assert!(cmds.contains(&DialogCmd::Speak {
            speaker: Speaker::Hero,
            tag: "captain003PC".into()
        }));
        // The hero's clip ends; the answer goes out two ticks later.
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert!(c.tick(VoiceStatus::Done).is_empty());
        assert_eq!(c.tick(VoiceStatus::Done), vec![DialogCmd::Answer(4)]);
    }

    #[test]
    fn a_new_conversation_does_not_show_the_previous_ones_last_line() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(TalkStep {
            message: line("a001", "First talk."),
            ..TalkStep::default()
        });
        run(&mut c, 200, VoiceStatus::Absent);
        assert!(!c.is_open());
        // The second conversation's first step has no line and offers an answer: nothing was
        // said in this conversation, so the text block is empty (the base showed "First talk.").
        c.open();
        c.on_talk(TalkStep {
            message: Line::default(),
            forced: None,
            offers: vec![option(1, "b1", "Hello?")],
        });
        let view = c.view();
        assert!(view.text.is_empty(), "stale text: {:?}", view.text);
        assert_eq!(view.options.len(), 1);
    }

    #[test]
    fn empty_lines_make_no_turn() {
        let mut c = DialogController::new();
        c.open();
        // `Say{} Answer{AnswerId = 3}`: the answer goes out one tick later, no turns.
        let cmds = c.on_talk(TalkStep {
            message: Line::default(),
            forced: Some(AnswerOption {
                id: 3,
                line: Line::default(),
            }),
            offers: Vec::new(),
        });
        assert!(cmds.is_empty());
        assert_eq!(c.tick(VoiceStatus::Absent), vec![DialogCmd::Answer(3)]);
        assert!(c.history().is_empty());
        // `Say{}` with nothing else is the conversation's last step: the window closes at once
        // and reports the close (DIALOG-01-23).
        assert_eq!(
            c.on_talk(TalkStep::default()),
            vec![DialogCmd::End, DialogCmd::Closed]
        );
        assert!(!c.is_open());
    }

    #[test]
    fn escape_is_refused_while_the_script_owes_the_window_a_step() {
        // The close guard 0x00A41DD0 (DIALOG-01-18): the window refuses a close while its
        // current entry is a script condition still running, i.e. while the NPC's machine owes
        // the window its next step. That is the opening (the begin message is out, the first
        // step has not arrived) and the gap between steps.
        let mut c = DialogController::new();
        assert!(!c.close_refused(true), "closed: nothing to refuse");
        c.open();
        assert!(c.close_refused(true), "the first step has not arrived");
        // The NPC's line arrives: a turn runs, the window is not refusing.
        c.on_talk(captain_begin());
        assert!(!c.close_refused(true), "a line is playing");
        // Run the whole turn chain (both speakers and the forced answer) out, with no next step
        // from the script: the window ends up waiting, and the close is refused again.
        run(&mut c, 40, VoiceStatus::Done);
        assert!(c.is_open() && !c.is_choosing());
        assert!(
            c.close_refused(true),
            "the script's next step has not arrived"
        );
        // The script sends an offer: the window waits for the player, and the guard stands aside
        // so Escape (and the ending row) can end the conversation (flow_r41).
        c.on_talk(TalkStep {
            message: line("captain003", "You are back?"),
            forced: None,
            offers: vec![option(4, "captain003PC", "How do I get to Greyfell?")],
        });
        assert!(!c.close_refused(true), "a line is playing");
        run(&mut c, 200, VoiceStatus::Done);
        assert!(c.is_choosing());
        assert!(!c.close_refused(true), "the window waits for the player");
    }

    /// L4 (pt-lia, DIALOG-01-27): the validator half of the guard. A window that waits for a
    /// step, whose talk target is no valid one (it died or fights), is not held by the guard.
    #[test]
    fn escape_is_not_refused_when_the_talk_target_is_gone() {
        let mut c = DialogController::new();
        c.open();
        assert!(
            c.close_refused(true),
            "a valid target holds the opening window"
        );
        assert!(
            !c.close_refused(false),
            "a target that fights or died does not"
        );
    }

    /// L4: a script that never sends the first step (the NPC's machine has no handler for the
    /// begin message) must not hold the window for ever: after the bound the conversation ends
    /// and the close message goes back to the script.
    #[test]
    fn a_window_no_step_ever_fills_closes_after_the_bound() {
        let mut c = DialogController::new();
        c.open();
        for _ in 0..SILENT_BOUND_TICKS - 1 {
            assert!(c.tick(VoiceStatus::Absent).is_empty());
            assert!(c.is_open());
        }
        assert_eq!(
            c.tick(VoiceStatus::Absent),
            vec![DialogCmd::End, DialogCmd::Closed]
        );
        assert!(!c.is_open());
        // A step that does arrive restarts nothing: the wait is per silence, not per window.
        c.open();
        for _ in 0..SILENT_BOUND_TICKS - 5 {
            c.tick(VoiceStatus::Absent);
        }
        c.on_talk(captain_begin());
        run(&mut c, 40, VoiceStatus::Done);
        assert!(c.is_open(), "a window whose script answered stays");
    }

    #[test]
    fn a_line_with_no_answer_is_the_end_and_closes_the_window_by_itself() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(TalkStep {
            message: line("captain003", "You are back?"),
            ..TalkStep::default()
        });
        // While the line's turn runs the line and the ending row show (0x00A42370 adds the
        // row to a step that is not a forced continuation).
        assert!(c.view().esc_ends);
        assert_eq!(c.view().text, "You are back?");
        // Clip end, four tail ticks: the turn is over and the window closes itself — no key
        // or click (0x00A42000's empty answer grid).
        assert!(run(&mut c, 4, VoiceStatus::Done).is_empty());
        assert_eq!(
            c.tick(VoiceStatus::Done),
            vec![
                DialogCmd::Talking {
                    speaker: Speaker::Npc,
                    on: false
                },
                DialogCmd::End,
                DialogCmd::Closed
            ]
        );
        assert!(!c.is_open());
        // A late step of the script is dropped.
        assert!(c.on_talk(captain_begin()).is_empty());
    }

    #[test]
    fn a_click_skips_the_running_turn() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(captain_begin());
        run(&mut c, 3, VoiceStatus::Playing);
        assert!(c.skip());
        let cmds = c.tick(VoiceStatus::Playing);
        assert_eq!(cmds.first(), Some(&DialogCmd::StopSpeech));
        assert_eq!(c.history()[0].length, 4);
        // The hero turn started; a click skips it as well and its forced answer goes out at
        // once — a skip adds no pause of its own (round 62).
        assert!(c.skip());
        let cmds = c.tick(VoiceStatus::Playing);
        assert!(cmds.contains(&DialogCmd::Answer(1)));
        // Nothing to skip while waiting.
        assert!(!c.skip());
    }

    #[test]
    fn a_line_without_a_clip_lasts_by_its_text_length() {
        assert_eq!(fallback_ticks(""), 10);
        assert_eq!(fallback_ticks("abcdefghij"), 15);
        assert_eq!(fallback_ticks(&"x".repeat(500)), 80);
        let mut c = DialogController::new();
        c.open();
        c.on_talk(TalkStep {
            message: line("x", "abcdefghij"),
            ..TalkStep::default()
        });
        // A terminal step closes at the one-second pump (DIALOG-01-24): 10 ticks, whatever the
        // text length, then the 4-tick tail; the turn ends on the 14th tick and, the step having
        // no answer, the window closes itself with the line still the last one shown
        // (DIALOG-01-23).
        assert!(run(&mut c, 13, VoiceStatus::Absent).is_empty());
        assert_eq!(c.view().text, "abcdefghij");
        assert_eq!(
            c.tick(VoiceStatus::Absent),
            vec![
                DialogCmd::Talking {
                    speaker: Speaker::Npc,
                    on: false
                },
                DialogCmd::End,
                DialogCmd::Closed
            ]
        );
        assert!(!c.is_open());
    }

    #[test]
    fn a_turn_never_waits_on_one_clip_forever() {
        // Round 62: a stalled sound path kept reporting Playing, and the turn (and with it the
        // whole conversation) never advanced. The play bound ends the turn.
        let mut c = DialogController::new();
        c.open();
        c.on_talk(TalkStep {
            message: line("x", "abcdefghij"),
            forced: Some(option(1, "xPC", "Go on")),
            ..TalkStep::default()
        });
        let bound = fallback_ticks("abcdefghij") + PLAY_BOUND_TICKS;
        assert!(run(&mut c, bound - 1, VoiceStatus::Playing).is_empty());
        // The bound ends the turn: the voice stops and the hero speaks on (After::Hero has no
        // tail).
        let cmds = c.tick(VoiceStatus::Playing);
        assert!(cmds.contains(&DialogCmd::StopSpeech), "the voice stops");
        assert!(cmds.contains(&DialogCmd::Speak {
            speaker: Speaker::Hero,
            tag: "xPC".into()
        }));
        // The hero's turn also runs out under its own bound and its answer goes out after the
        // one-tick gap; the conversation never stalls on a voice that never ends.
        let cmds: Vec<DialogCmd> = (0..bound * 2)
            .flat_map(|_| c.tick(VoiceStatus::Playing))
            .collect();
        assert!(cmds.contains(&DialogCmd::Answer(1)), "the answer went out");
    }

    #[test]
    fn the_script_ending_the_dialog_closes_the_window_and_reports_it() {
        let mut c = DialogController::new();
        c.open();
        c.on_talk(captain_begin());
        let cmds = c.script_end();
        assert_eq!(
            cmds,
            vec![
                DialogCmd::StopSpeech,
                DialogCmd::Talking {
                    speaker: Speaker::Npc,
                    on: false
                },
                DialogCmd::End,
                DialogCmd::Closed
            ]
        );
        assert!(!c.is_open());
        // A late step is dropped.
        assert!(c.on_talk(captain_begin()).is_empty());
    }

    #[test]
    fn text_wraps_on_word_boundaries() {
        let measure = |s: &str| u32::try_from(s.chars().count()).unwrap() * 5;
        let lines = wrap_text("one two three four", 40, &measure);
        assert_eq!(lines, vec!["one two", "three", "four"]);
        let lines = wrap_text("superlongword x", 10, &measure);
        assert_eq!(lines, vec!["superlongword", "x"]);
        assert_eq!(wrap_text("a\nb", 100, &measure), vec!["a", "b"]);
    }

    #[test]
    fn the_heros_line_shows_left_and_the_esc_hint_sits_at_the_bottom_right() {
        let mut c = DialogController::new();
        c.open();
        // The NPC asks (captain003), the player chooses the offered answer.
        c.on_talk(TalkStep {
            message: line("captain003", "You are back?"),
            forced: None,
            offers: vec![option(4, "captain003PC", "How do I get to Greyfell?")],
        });
        run(&mut c, 4, VoiceStatus::Done);
        c.tick(VoiceStatus::Done);
        c.choose(4);
        // The hero speaks: its line is the window's one line (round 62, always left), the
        // question is gone; the exit hint shows at the bottom right the whole conversation.
        let view = c.view();
        assert_eq!(view.speaker, Some(Speaker::Hero));
        assert_eq!(view.text, "How do I get to Greyfell?");
        assert!(view.esc_ends);
        let row = esc_row_rect(&view).unwrap();
        assert_eq!(row.x + row.w as i32, ESC_HINT_RIGHT, "right-aligned");
        assert!(row.y > OPTION_AREA.1 + OPTION_AREA.3 as i32, "bottom row");
        // The hint's click rectangle is under the drawn text: the labels draw it right-aligned
        // to the same edge, one line high.
        assert!(esc_row_at(&view, ESC_HINT_RIGHT - 4, row.y + 4));
        assert!(!esc_row_at(&view, 200, row.y + 4), "not on the left");
    }

    #[test]
    fn colour_ids_are_palette_entries_and_the_npc_line_is_dark_orange() {
        // `ColorDarkOrange` is palette entry 35 (`kMnu_csDarkOrange`), `ColorWhite` entry 1.
        assert_eq!(colour_rgb(35), [0xCC, 0x99, 0x13]);
        assert_eq!(colour_rgb(1), [0xCB, 0xCB, 0xCB]);
        assert_eq!(colour_rgb(228), [0xFF, 0xFF, 0xFF], "outside the palette");
    }

    #[test]
    fn the_window_scale_stretches_positions_and_keeps_the_glyph_face() {
        let scale = UiScale::filling(1920, 1080);
        let (x, y, w, h) = scaled_area(TEXT_AREA, scale);
        assert_eq!(x, 339, "181 canvas columns at 1.875x");
        assert!(y > 527 && h > 56, "y and the height are stretched");
        assert!(w as i32 + x <= 1920, "the text block stays on the window");
    }

    #[test]
    fn answer_rows_are_hit_by_their_rectangles() {
        let y0 = OPTION_AREA.1;
        assert_eq!(option_at(2, 600, y0), Some(0));
        assert_eq!(option_at(2, 600, y0 + 15), Some(1));
        assert_eq!(option_at(2, 600, y0 + 30), None, "only two rows");
        assert_eq!(option_at(2, 100, y0), None, "left of the rows");
        assert_eq!(option_at(12, 600, y0 + 9 * 15), None, "at most nine");
        assert_eq!(option_at(1, -1, 5), None);
    }
}
