// SPDX-License-Identifier: GPL-3.0-or-later
//! The timing of a script's info texts (`SetInfoText`, UI-01-361): one text at a time in the box
//! [`sf_ui::infobox`], each with its speech, until its time is over or the player sends it away.
//!
//! **In a session the box is per window, the scripts' state is the world's.** The original asks
//! the local client whether a text is active (poller `CGdsIsInfoTextActive`: request 0x1FBD, the
//! client answers 0x1FBE from its own `CUiGame` +0x30, 0x009ED400). Our lockstep runs the same
//! scripts on every peer and hashes `World::info_text` (MP-01-20b), so there the world's copy
//! advances on the tick schedule alone - 6 s a text, 2.5 s between two, the pace a session runs
//! at (1x) - and holds the script's own text, the same in every language. Speech, Enter, a click
//! on the box, the cutscene and the dialog move this window's copy (`Game::info_box`) only.

use super::*;
use sf_game::{InfoLine, InfoText};
use sf_ui::infobox::InfoBox;

/// How long a text without speech has, milliseconds (0x00A51E70).
const LIFE_MS: f64 = 6000.0;
/// The pause between two texts, milliseconds (0x009DE860); none after Enter (0x009EFEC0).
const GAP_MS: f64 = 2500.0;
/// While its speech plays, a text's end stays this far ahead, milliseconds (ours: the speech's
/// own end ends it, and a save made meanwhile holds an end that comes).
const SPEECH_AHEAD_MS: f64 = 1000.0;

/// `ms` of the player's time in ticks, at `pace` times the normal speed.
fn ticks(ms: f64, pace: f32) -> u64 {
    let per_ms = f64::from(sf_game::TICKS_PER_SECOND) / 1000.0;
    (ms * per_ms * f64::from(pace.max(0.1))).round().max(1.0) as u64
}

/// The shown text's time is over: one that ends by itself goes, the next may follow after `gap`.
fn close(info: &mut InfoText, tick: u64, gap: u64) {
    if info.timed {
        info.shown = InfoLine::default();
    }
    info.shown_until = 0;
    info.next_from = tick + gap;
}

/// One step of the queue at `tick`: end what is over and, unless something is `held` over the
/// HUD, show what waits (0x009DE860, 0x009E52C0). Answers whether a text came up.
fn step(info: &mut InfoText, tick: u64, pace: f32, held: bool) -> bool {
    if info.shown_until != 0 && tick >= info.shown_until {
        close(info, tick, ticks(GAP_MS, pace));
    }
    if held || info.shown_until != 0 || tick < info.next_from || info.queue.is_empty() {
        return false;
    }
    let line = info.queue.remove(0);
    if line.tag.is_empty() {
        // A line that names no text clears the box; what the scripts read stays (0x00A519A0).
        info.shown = InfoLine::default();
        info.next_from = tick + ticks(GAP_MS, pace);
        return false;
    }
    info.timed = line.timed;
    info.shown = line;
    info.shown_until = tick + ticks(LIFE_MS, pace);
    true
}

/// Enter: a text that ends by itself goes at once and the next follows without a pause
/// (0x009EFEC0). `false` when there was none to send away.
fn dismiss(info: &mut InfoText, tick: u64) -> bool {
    let running = info.timed && info.shown_until != 0;
    if running {
        close(info, tick, 0);
    }
    running
}

impl Game {
    /// A script's `SetInfoText`: its text waits for its turn.
    pub(super) fn queue_info_text(&mut self, tag: String, text: String, colour: u32, timed: bool) {
        let line = |text: String| InfoLine {
            tag: tag.clone(),
            text,
            colour: u8::try_from(colour).unwrap_or(0),
            timed,
        };
        // The tip's tag names its text in the chosen language; the script's `String` is the
        // German source (the tutorial`s tips showed German on an English install).
        let shown = |ui: &GameUi, text: &str| ui.script_text(&tag, text);
        if self.session {
            // The world keeps the script's own words: every peer queues the same text, whatever
            // its language. This window's box takes the text in the player's language.
            self.world.info_text.queue.push(line(text.clone()));
            let shown = match self.ui.as_ref() {
                Some(ui) if !text.is_empty() => shown(ui, &text),
                _ => text,
            };
            self.info_box.queue.push(line(shown));
        } else {
            let text = match self.ui.as_ref() {
                Some(ui) if !text.is_empty() => shown(ui, &text),
                _ => text,
            };
            self.world.info_text.queue.push(line(text));
        }
    }

    /// The info texts' tick: the queue, the speech that goes with a text, and the box.
    pub(super) fn step_info_text(&mut self) {
        let tick = self.sim_tick();
        if self.session {
            // The world's copy: ticks alone (see the module note). A window's speech, Enter,
            // click, cutscene or dialog never touches it; the notice and the box follow this
            // window's copy below.
            let _ = step(&mut self.world.info_text, tick, 1.0, false);
            let in_cutscene = self.in_cutscene();
            let (clicked, dialog) = self.ui.as_mut().map_or((false, false), |ui| {
                (ui.take_info_closed(), ui.dialog_open())
            });
            let info = &mut self.info_box;
            if clicked && info.timed {
                close(info, tick, ticks(GAP_MS, self.speed_now));
                self.sync.info_speech = Some(None);
            }
            if step(info, tick, self.speed_now, in_cutscene || dialog) {
                eprintln!("spellforce: {}", info.shown.text);
                crate::scenario::observe::note_notice(&info.shown.text);
                self.sync.info_speech = Some(Some(info.shown.tag.clone()));
            }
            self.show_info_text();
            return;
        }
        let in_cutscene = self.in_cutscene();
        let ui = self.ui.as_mut();
        let (clicked, dialog) = ui.map_or((false, false), |ui| {
            (ui.take_info_closed(), ui.dialog_open())
        });
        let info = &mut self.world.info_text;
        if clicked && info.timed {
            close(info, tick, ticks(GAP_MS, self.speed_now));
            self.sync.info_speech = Some(None);
        }
        if step(info, tick, self.speed_now, in_cutscene || dialog) {
            eprintln!("spellforce: {}", info.shown.text);
            crate::scenario::observe::note_notice(&info.shown.text);
            self.sync.info_speech = Some(Some(info.shown.tag.clone()));
        }
        self.show_info_text();
    }

    /// The info text this window's box follows: in a session the window's own copy, else the
    /// world's.
    fn box_info(&self) -> &InfoText {
        if self.session {
            &self.info_box
        } else {
            &self.world.info_text
        }
    }

    /// Put the window's info text into the box.
    fn show_info_text(&mut self) {
        let info = self.box_info();
        let shown = (!info.shown.text.is_empty()).then(|| InfoBox {
            text: info.shown.text.clone(),
            colour: sf_ui::dialog::colour_rgb(u32::from(info.shown.colour)),
            closes: info.shown.timed,
        });
        let viewport = self.viewport;
        if let Some(ui) = self.ui.as_mut() {
            ui.set_info(shown, viewport);
        }
    }

    /// Enter on an info text (0x009EFEC0). `false`: there was none, the key goes on.
    pub(super) fn dismiss_info_text(&mut self) -> bool {
        let tick = self.sim_tick();
        let in_cutscene = self.in_cutscene();
        let info = if self.session {
            &mut self.info_box
        } else {
            &mut self.world.info_text
        };
        let gone = !in_cutscene && dismiss(info, tick);
        if gone {
            self.sync.info_speech = Some(None);
            self.show_info_text();
        }
        gone
    }

    /// The speech the box asks for since the last call: a tag to speak, or `None` inside for
    /// silence.
    pub(crate) fn take_info_speech(&mut self) -> Option<Option<String>> {
        self.sync.info_speech.take()
    }

    /// How the shown text's speech does: the text lasts as long as it (0x009E52C0), and
    /// [`LIFE_MS`] without one.
    pub(crate) fn info_voice(&mut self, status: sf_ui::VoiceStatus) {
        let tick = self.sim_tick();
        let ahead = tick + ticks(SPEECH_AHEAD_MS, self.speed_now);
        let info = if self.session {
            &mut self.info_box
        } else {
            &mut self.world.info_text
        };
        if info.shown_until == 0 {
            return;
        }
        match status {
            sf_ui::VoiceStatus::Playing => info.shown_until = info.shown_until.max(ahead),
            sf_ui::VoiceStatus::Done => info.shown_until = tick,
            sf_ui::VoiceStatus::Absent => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(tag: &str, timed: bool) -> InfoLine {
        InfoLine {
            tag: tag.into(),
            text: tag.into(),
            colour: 1,
            timed,
        }
    }

    /// The tutorial's flow: a clearing line, a text that ends by itself, one that stays
    /// (`GdsStateSystem.lua`, `TutorialTextFlow`).
    fn flow() -> InfoText {
        InfoText {
            queue: vec![line("", true), line("a", true), line("b", false)],
            ..InfoText::default()
        }
    }

    #[test]
    fn a_text_has_six_seconds_and_the_last_one_stays() {
        let mut info = flow();
        assert!(!info.timed, "IsInfoTextActive before the first text");
        assert!(!step(&mut info, 100, 1.0, false), "the first line clears");
        assert!(!step(&mut info, 124, 1.0, false), "2.5 seconds between two");
        assert!(step(&mut info, 125, 1.0, false));
        assert_eq!((info.shown.tag.as_str(), info.timed), ("a", true));
        assert!(!step(&mut info, 184, 1.0, false));
        assert_eq!(info.shown.tag, "a");
        assert!(!step(&mut info, 185, 1.0, false), "six seconds are over");
        assert_eq!(info.shown.tag, "");
        assert!(step(&mut info, 210, 1.0, false));
        assert_eq!((info.shown.tag.as_str(), info.timed), ("b", false));
        for tick in 211..5000 {
            assert!(!step(&mut info, tick, 1.0, false));
        }
        assert_eq!(info.shown.tag, "b");
        // Nothing but another line takes it away.
        assert!(!dismiss(&mut info, 5000));
        info.queue.push(line("", true));
        step(&mut info, 5001, 1.0, false);
        assert_eq!(info.shown.tag, "");
    }

    #[test]
    fn enter_brings_the_next_text_at_once() {
        let mut info = flow();
        info.queue.remove(0);
        assert!(!dismiss(&mut info, 9), "nothing is up");
        assert!(step(&mut info, 10, 1.0, false));
        assert!(dismiss(&mut info, 11));
        assert_eq!(info.shown.tag, "");
        assert!(step(&mut info, 11, 1.0, false));
        assert_eq!(info.shown.tag, "b");
    }

    #[test]
    fn a_cutscene_holds_the_queue_and_the_speed_keeps_the_players_seconds() {
        let mut info = flow();
        info.queue.remove(0);
        assert!(!step(&mut info, 10, 3.0, true));
        assert!(step(&mut info, 11, 3.0, false));
        assert_eq!(info.shown_until, 11 + 180, "six seconds at 3x");
        step(&mut info, 191, 3.0, true);
        assert_eq!(info.shown.tag, "", "its time runs during the cutscene");
        assert!(!step(&mut info, 400, 3.0, true));
        assert!(step(&mut info, 401, 3.0, false));
    }
}
