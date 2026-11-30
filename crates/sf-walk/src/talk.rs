// SPDX-License-Identifier: GPL-3.0-or-later
//! The walker's side of a dialog: the UI's turn machine (`sf_ui::dialog::DialogController`,
//! DIALOG-01-05/-06) with no voice, and an answer picker that prefers the answers taken least
//! often at the same choice, so repeated talks walk every branch.

use std::collections::BTreeMap;

use sf_game::figure::figure_flags;
use sf_game::World;
use sf_scriptapi::dialog::{DialogEvent, DialogOut, Talk};
use sf_scriptapi::ScriptApi;
use sf_ui::dialog::{
    AnswerOption, DialogCmd, DialogController, Line, Speaker, TalkStep, VoiceStatus,
};

/// One open dialog.
pub struct Open {
    pub npc_id: u32,
    pub slot: u16,
    pub since: u64,
    pub ctrl: DialogController,
    pub lines: usize,
    /// Whether the script ever offered an answer in this dialog: a dialog that only says its
    /// line has nothing for the player to do (Greyfell's cave n4879 before quest 332 opens it).
    pub offered: bool,
}

/// The dialog side of the walk.
#[derive(Default)]
pub struct Talker {
    pub open: Option<Open>,
    /// How often each answer id was taken at a choice (keyed by npc and the offered ids).
    taken: BTreeMap<(u32, Vec<u32>, u32), u32>,
    /// Dialogs the walk entered (counted when the window opens, as the app's player counts them,
    /// `apps/openfire`'s `aiwalk::observe_dialog`) and lines shown.
    pub dialogs: usize,
    pub lines: usize,
    pub answers: usize,
    /// What the dialogs showed, for the walk's log (drained by the caller).
    pub trace: Vec<String>,
    /// Each dialog that closed: its npc and whether it offered an answer (drained by the
    /// caller, `plan::Chooser::note_dialog`).
    pub outcomes: Vec<(u32, bool)>,
}

/// Ticks a dialog may stay open before the walker closes it.
const DIALOG_LIMIT: u64 = 900;

fn step_of(talk: &Talk) -> TalkStep {
    let line = |l: &sf_scriptapi::dialog::TalkLine| Line {
        tag: l.tag.clone(),
        text: l.text.clone(),
        colour: l.colour,
    };
    let answer = |a: &sf_scriptapi::dialog::TalkAnswer| AnswerOption {
        id: a.id,
        line: line(&a.line),
    };
    TalkStep {
        message: line(&talk.message),
        forced: talk.answers.iter().find(|a| a.forced).map(answer),
        offers: talk
            .answers
            .iter()
            .filter(|a| !a.forced)
            .map(answer)
            .collect(),
    }
}

impl Talker {
    /// A dialog the world began (the avatar reached the NPC, job 110).
    pub fn begin(&mut self, world: &World, api: &mut ScriptApi, slot: u16) {
        let npc_id = world.figure(slot).map_or(0, |f| f.npc_id);
        self.begin_npc(world, api, npc_id, slot);
    }

    /// A dialog with the script `npc_id`; `slot` is its figure (`u16::MAX` for a scripted map
    /// object, which has none).
    pub fn begin_npc(&mut self, world: &World, api: &mut ScriptApi, npc_id: u32, slot: u16) {
        if self.open.is_some() || npc_id == 0 {
            return;
        }
        api.dialog_event(npc_id, DialogEvent::Begin);
        let mut ctrl = DialogController::new();
        ctrl.open();
        self.dialogs += 1;
        self.open = Some(Open {
            npc_id,
            slot,
            since: world.tick,
            ctrl,
            lines: 0,
            offered: false,
        });
    }

    /// One tick after the pump: take the script's steps, run the turn machine, answer.
    pub fn tick(&mut self, world: &mut World, api: &mut ScriptApi, avatar: u16) {
        let outs = api.take_dialog();
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let mut cmds = Vec::new();
        let mut talked = false;
        for out in outs {
            match out {
                DialogOut::Talk { npc, talk, .. } if npc == open.npc_id => {
                    talked = true;
                    open.lines += 1;
                    if !talk.answers.is_empty() {
                        open.offered = true;
                    }
                    self.trace.push(format!(
                        "npc {npc}: {} ({} answers{})",
                        talk.message.tag,
                        talk.answers.len(),
                        if talk.answers.iter().any(|a| a.forced) {
                            ", forced"
                        } else {
                            ""
                        }
                    ));
                    cmds.extend(open.ctrl.on_talk(step_of(&talk)));
                }
                DialogOut::End { npc, .. } if npc == open.npc_id => {
                    cmds.extend(open.ctrl.script_end());
                }
                _ => {}
            }
        }
        if open.ctrl.is_choosing() {
            let options: Vec<u32> = open.ctrl.view().options.iter().map(|o| o.id).collect();
            let npc = open.npc_id;
            let pick = options
                .iter()
                .copied()
                .min_by_key(|id| {
                    self.taken
                        .get(&(npc, options.clone(), *id))
                        .copied()
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            *self.taken.entry((npc, options.clone(), pick)).or_default() += 1;
            self.answers += 1;
            self.trace
                .push(format!("npc {npc}: answer {pick} of {options:?}"));
            cmds.extend(open.ctrl.choose(pick));
        } else if open.ctrl.is_open() && !talked {
            cmds.extend(open.ctrl.tick(VoiceStatus::Absent));
        }
        if world.tick > open.since + DIALOG_LIMIT && open.ctrl.is_open() {
            cmds.push(DialogCmd::End);
            cmds.push(DialogCmd::Closed);
        }
        let (npc_id, slot) = (open.npc_id, open.slot);
        let mut closed = false;
        for cmd in cmds {
            match cmd {
                DialogCmd::Answer(id) => api.dialog_event(npc_id, DialogEvent::Answer(id)),
                DialogCmd::End => api.dialog_event(npc_id, DialogEvent::End),
                DialogCmd::Talking { speaker, on } => {
                    let who = match speaker {
                        Speaker::Npc => slot,
                        Speaker::Hero => avatar,
                    };
                    if let Some(f) = world.figure_mut(who) {
                        if on {
                            f.flags |= figure_flags::IS_TALKING;
                        } else {
                            f.flags &= !figure_flags::IS_TALKING;
                        }
                    }
                }
                DialogCmd::Closed => closed = true,
                DialogCmd::Speak { .. } | DialogCmd::StopSpeech => {}
            }
        }
        if closed {
            if let Some(open) = self.open.take() {
                self.lines += open.lines;
                self.outcomes.push((open.npc_id, open.offered));
            }
        }
    }
}
