// SPDX-License-Identifier: GPL-3.0-or-later
//! The dialog window: the talk steps, the lines shown, the choices and the busts.

use super::*;

impl GameUi {
    /// The hero's bust for the portrait windows.
    pub fn set_bust(&mut self, bust: Option<Bust>) {
        self.bust = bust;
        self.busts = None;
        self.dialog_hero_pic = None;
        self.dialog_hero_step = u32::MAX;
        self.hero_step = u32::MAX;
        // The hero's pictures show in the avatar button, the detail view (or the multi-selection's
        // cells) and the dialog's square: those zones, not the picture (O5-43).
        let dialog = self.hud.dialog_mode();
        self.damage_zones(|z| {
            let mut out = vec![z.avatar, z.bars[0], z.detail];
            if dialog {
                out.push(z.minimap);
            }
            out
        });
    }

    /// The bust of the selected figure (`None`: no bust is known), for the detail view.
    pub fn set_selected_bust(&mut self, slot: Option<u16>, bust: Option<Bust>) {
        self.sel_bust = slot.zip(bust);
        self.sel_pic = None;
        self.sel_step = u32::MAX;
        self.asked.remove(&1);
        // Its first picture repaints the whole detail zone (O5-8/O5-10).
        self.bust_whole = true;
        // The multi-selection panel shows the groups' cells, not this bust: only a single
        // selection's detail view is drawn from it (a model redressed under a 60-figure
        // selection repainted the whole HUD for a picture nobody sees).
        if self.portraits.is_empty() {
            // The detail view repaints (its zones, PERF-01-70), not the whole picture.
            self.invalidate_selection();
        }
    }

    /// Set the bust of the NPC in the running dialog (computed by the caller from the live scene).
    /// Clearing an already empty slot changes nothing: the picture is not repainted (the game
    /// clears it every tick while no dialog runs).
    pub fn set_dialog_npc_bust(&mut self, bust: Option<Bust>) {
        if bust.is_none() && self.npc_bust.is_none() {
            return;
        }
        self.npc_bust = bust;
        self.npc_pic = None;
        self.npc_step = u32::MAX;
        // The npc's square is the dialog's left one, in the detail view's place (UI-01-195).
        self.damage_zones(|z| vec![z.detail]);
    }

    /// The face head weights the dialog's two busts pose with from their next step on
    /// (FACE-02-20): `(weights, moving)` for the npc's and the hero's, `None` for the shipped
    /// head. The pictures are made by the bust worker as the busts animate (`bustanim`).
    pub fn set_face_busts(
        &mut self,
        npc: Option<(Vec<f32>, bool)>,
        hero: Option<(Vec<f32>, bool)>,
    ) {
        let apply = |bust: &mut Bust, face: Option<(Vec<f32>, bool)>| match face {
            Some((w, moving)) => bust.set_face(Some(w), moving),
            None => bust.set_face(None, false),
        };
        if let Some(bust) = self.npc_bust.as_mut() {
            apply(bust, npc);
        }
        if let Some(bust) = self.bust.as_mut() {
            apply(bust, hero);
        }
    }

    /// The NPC speaker's bust for the dialog's bottom-left square, if one is known.
    pub fn dialog_npc_bust(&self) -> Option<&Bust> {
        self.npc_bust.as_ref()
    }

    /// Whether a dialog window is open.
    pub fn dialog_open(&self) -> bool {
        self.controller.is_open()
    }

    /// Every line the dialog window showed so far.
    pub fn shown_lines(&self) -> &[ShownLine] {
        self.controller.history()
    }

    /// Whether the window waits for the player to pick an answer.
    pub fn is_choosing(&self) -> bool {
        self.controller.is_choosing()
    }

    /// Space while a dialog runs (`CUiDialog` key dispatch 0x00A42000): a running line is
    /// skipped. There is nothing else to do here — a step without answers closes the window by
    /// itself once its line is through (DIALOG-01-23), and a step with answers waits in the
    /// choosing state, where Space is not a pick (the number keys, the ending row and Escape
    /// are). Returns whether the dialog took the key.
    pub fn skip_or_end_dialog(
        &mut self,
        _world: &mut World,
        _script: &mut Option<ScriptApi>,
        _hero: u16,
    ) -> bool {
        self.controller.skip()
    }

    /// Escape while a dialog runs (`CUiDialog` key slot 0x00A41F50): the conversation ends —
    /// the window sends the close message 0x1F5B and the dialog camera is put away. Returns
    /// whether the dialog took the key.
    pub fn dialog_escape(
        &mut self,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) -> bool {
        // The close guard (0x00A41DD0, DIALOG-01-18): while the dialog's current entry is a
        // script condition still running — the NPC's machine owes the window its next step —
        // and the talk target is still valid, the close is refused and the window stays. A
        // running line, an offer and the ending row are not refused.
        // The validator half (0x0069A020, DIALOG-01-27): a talk target that died or fights no
        // longer holds the window.
        if self.controller.close_refused(self.talk_target_valid(world)) {
            return false;
        }
        // The key slot closes the window at once (the label says "ESC Exit"): the line that
        // plays is cut, the speech stops, the script's talk ends.
        self.dialog_end(world, script, hero)
    }

    /// Whether the running dialog's talk target is still a valid one: the NPC lives and stands
    /// idle ([`World::talk_target_valid`]), or the scripted object is still shown.
    pub fn talk_target_valid(&self, world: &World) -> bool {
        match self.npc {
            Some((slot, _)) => world.talk_target_valid(slot),
            None => self.talk_object_cell.is_some(),
        }
    }

    /// The ending row ("ESC Exit") was clicked: the conversation ends like a closed window
    /// (the close callback 0x00A41E60).
    pub fn dialog_end(
        &mut self,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) -> bool {
        if !self.controller.is_open() {
            return false;
        }
        let cmds = self.controller.script_end();
        self.apply(cmds, world, script, hero);
        // The dialog's keys ([`ZoneKeys::dialog_on`], [`ZoneKeys::dialog`]) repaint what its end
        // gave back (O5-43): the panel, the quick bar, the strip and the minimap's square.
        true
    }

    /// The speech commands the shell must carry out (play or stop a clip).
    pub fn take_audio(&mut self) -> Vec<DialogCmd> {
        std::mem::take(&mut self.audio)
    }

    /// Whether the clip of the current turn still plays (the shell reports it).
    pub fn set_voice(&mut self, voice: VoiceStatus) {
        if std::env::var_os("OPENFORCE_DIALOG_LOG").is_some() && self.voice != voice {
            eprintln!("spellforce: dialog voice {:?} -> {:?}", self.voice, voice);
        }
        self.voice = voice;
    }

    /// A cutscene event from the scripts: the letterbox in and out, a subtitle line and its
    /// speech (CUTSCENE-01-03, -05).
    pub fn cutscene_event(&mut self, event: &sf_scriptapi::cutscene::CutsceneEvent, speaker: &str) {
        // A begin or an end starts/clears the portrait cache: old render jobs are dropped by the
        // epoch, the prepared busts go with the letterbox (CUTSCENE-01-05b).
        if matches!(
            event,
            sf_scriptapi::cutscene::CutsceneEvent::Begin { .. }
                | sf_scriptapi::cutscene::CutsceneEvent::End { .. }
        ) {
            self.reset_cutscene_portrait(true);
        }
        let speech = crate::cutscene::apply_event(&mut self.cutscene, event, &self.texts, speaker);
        // A dialog that runs keeps the voice (its turns follow their clips); the cutscene line
        // is then shown without speech. The original never has both: a cutscene waits for
        // GDS_PlayerIsTalking and blocks the clicks that start a dialog.
        if !self.controller.is_open() {
            self.audio.extend(speech);
        }
        // The picture is not dropped: everything an event changes is the screen's own key - the
        // bars' height (its start, its end's slide), the line with its speaker and the portrait's
        // picture revision - so the frame repaints the boxes those cover
        // (`GameUi::cutscene_layer`) instead of the whole picture once per subtitle line.
    }

    /// Clear the cutscene portrait's pictures and render jobs (a new cutscene or its end); with
    /// `clear_busts` the prepared speaker busts go too.
    pub(crate) fn reset_cutscene_portrait(&mut self, clear_busts: bool) {
        self.cutscene_pic = None;
        self.cutscene_step = u32::MAX;
        self.cutscene_asked = None;
        self.cutscene_pose_key = None;
        self.cutscene_epoch = self.cutscene_epoch.wrapping_add(1);
        self.cutscene_pic_rev = self.cutscene_pic_rev.wrapping_add(1);
        if clear_busts {
            self.cutscene_busts.clear();
            self.cutscene_speakers.clear();
        }
    }

    /// The figure slots of the cutscene's script speakers (and its current line's speaker) that
    /// may need a bust prepared (CUTSCENE-01-05b).
    pub fn set_cutscene_speakers(&mut self, slots: Vec<u16>) {
        if self.cutscene_speakers == slots {
            return;
        }
        self.cutscene_busts.retain(|slot, _| slots.contains(slot));
        self.cutscene_speakers = slots;
    }

    /// The speaker slots still without a prepared bust.
    pub fn cutscene_missing_busts(&self) -> Vec<u16> {
        self.cutscene_speakers
            .iter()
            .filter(|slot| !self.cutscene_busts.contains_key(slot))
            .copied()
            .collect()
    }

    /// Add a speaker's bust prepared from the live scene (its class and camera set by the caller).
    pub fn add_cutscene_bust(&mut self, slot: u16, bust: Bust) {
        self.cutscene_busts.insert(slot, bust);
    }

    /// The line's speaker slot of the cutscene screen (the portrait's slot; none before the
    /// first line, on a line without a figure and from the end's slide-out on).
    pub fn cutscene_line_slot(&self) -> Option<u16> {
        self.cutscene.as_ref().and_then(|s| s.portrait_slot())
    }

    /// The scenario probe: whether a cutscene line shows now, its speaker and npc id.
    pub fn cutscene_has_line(&self) -> bool {
        self.cutscene.as_ref().is_some_and(|s| s.has_line())
    }

    pub fn cutscene_speaker(&self) -> &str {
        self.cutscene.as_ref().map_or("", |s| s.speaker())
    }

    pub fn cutscene_line_npc(&self) -> Option<u32> {
        self.cutscene.as_ref().and_then(|s| s.line()).map(|l| l.npc)
    }

    /// The scenario probe: whether a rendered portrait is shown for the current line's speaker.
    pub fn cutscene_portrait_shown(&self) -> bool {
        self.cutscene_portrait_surface().is_some()
    }

    /// The portrait picture of the line's current speaker, when one is rendered for it.
    pub(super) fn cutscene_portrait_surface(&self) -> Option<&Surface> {
        let screen = self.cutscene.as_ref()?;
        let slot = screen.portrait_slot()?;
        self.cutscene_pic
            .as_ref()
            .filter(|(s, _, _)| *s == slot)
            .map(|(_, _, pic)| pic)
    }

    /// Ensure the current cutscene speaker's portrait picture is in at the window's size (the
    /// same renderer and framing as the dialog squares, CUTSCENE-01-05b). A speaker change or a
    /// resize renders the first picture synchronously, before the line is painted, so no frame
    /// shows the new line without its face; the busts themselves are prepared ahead
    /// ([`GameUi::add_cutscene_bust`]).
    pub(super) fn ensure_cutscene_pic(&mut self, scale: UiScale) {
        let current = self.cutscene.as_ref().and_then(|s| s.portrait_slot());
        let size = sf_ui::hud::portrait_pixels(crate::cutscene::PORTRAIT, scale);
        match current {
            Some(slot) => {
                let have = self
                    .cutscene_pic
                    .as_ref()
                    .is_some_and(|(s, z, _)| *s == slot && *z == size);
                if !have {
                    let pic = self.cutscene_busts.get(&slot).and_then(|bust| {
                        let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
                        let square = bust
                            .clone()
                            .with_view(crate::cutscene::PORTRAIT.2, crate::cutscene::PORTRAIT.3);
                        square.render(size.0, size.1, view, false).ok()
                    });
                    if pic.is_some() || self.cutscene_pic.is_some() {
                        self.cutscene_pic = pic.map(|pic| (slot, size, pic));
                        self.cutscene_step = u32::MAX;
                        self.cutscene_pic_rev = self.cutscene_pic_rev.wrapping_add(1);
                    }
                }
            }
            None => {
                if self.cutscene_pic.is_some() {
                    self.cutscene_pic = None;
                    self.cutscene_step = u32::MAX;
                    self.cutscene_pic_rev = self.cutscene_pic_rev.wrapping_add(1);
                }
            }
        }
    }

    /// The dialog window's own words (UI strings).
    pub fn set_dialog_words(&mut self, words: sf_ui::DialogWords) {
        self.dialog_words = words;
        // The window's own strings (its answers' frame, its hints): the dialog's part of the
        // panel (O5-43).
        self.damage_zones(|z| vec![z.dialog_text]);
    }

    /// The name of the speaking npc `npc` (0 = the avatar): the hero's name, or the unit row's
    /// text of the figure that carries the script id; empty when it has none.
    pub fn speaker_name_of(&self, world: &World, npc: u32) -> String {
        if npc == 0 {
            return self.hero_name.clone();
        }
        sf_scriptapi::pump::npc_slots(world)
            .get(&npc)
            .and_then(|slot| world.figure(*slot))
            .and_then(|f| self.unit_names.get(&f.unit_id).cloned())
            .unwrap_or_default()
    }

    /// The name shown over the NPC's turns of the running dialog.
    pub fn set_speaker_name(&mut self, name: String) {
        // The name is part of the dialog's key ([`ZoneInput::dialog`], O5-43).
        self.speaker_name = name;
    }

    /// The script id of the NPC of the running dialog.
    pub fn dialog_npc_id(&self) -> Option<u32> {
        self.npc
            .filter(|_| self.controller.is_open())
            .map(|(_, id)| id)
    }

    /// What the client does as a cutscene begins (CUTSCENE-01-16, handler 0x009ECA40): a
    /// merchant window is closed (message 0x1F71, 0x009CBE60), the dialog and the confirm dialog
    /// are put away, the screen's tool state is reset. The dialog's close goes back to the script
    /// like an `EndDialog`, so no dialog machine waits for an answer behind the letterbox.
    pub fn cutscene_begin_reset(
        &mut self,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) {
        self.close_trade();
        self.close_travel();
        if self.controller.is_open() {
            let cmds = self.controller.script_end();
            self.apply(cmds, world, script, hero);
        }
        self.clear_cache();
    }

    /// A hit or a miss on the player's own avatar closes an open conversation and the merchant's
    /// page (`0x009E3B20`, UI-01-347), whatever the script still owes the window. The script hears
    /// of the end as of any other. A cutscene's lines are not touched: their window is another.
    pub fn close_for_attack(
        &mut self,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
        events: &[GameEvent],
    ) {
        if was_attacked(events, hero) {
            self.dialog_end(world, script, hero);
            self.close_trade();
        }
    }

    /// Whether the cutscene screen is up (the world ignores clicks then).
    pub fn in_cutscene(&self) -> bool {
        self.cutscene.is_some()
    }

    /// The figure slot of the NPC of the running dialog (the dialog camera looks at it).
    pub fn dialog_npc(&self) -> Option<u16> {
        self.npc
            .filter(|_| self.controller.is_open())
            .map(|(slot, _)| slot)
    }

    /// The cell of the scripted map object of the running dialog (no figure speaks; the dialog
    /// camera looks at the object).
    pub fn dialog_object_cell(&self) -> Option<(u16, u16)> {
        self.talk_object_cell.filter(|_| self.controller.is_open())
    }

    /// A minimap click asked for the camera to centre on this cell.
    pub fn take_centre_request(&mut self) -> Option<(u16, u16)> {
        self.centre.take()
    }

    /// A script talk step as the window shows it: the tags resolved to the game's text.
    pub(super) fn step_of(&self, talk: &Talk) -> TalkStep {
        let line = |l: &TalkLine| Line {
            tag: l.tag.clone(),
            text: self.texts.resolve(&l.tag, &l.text),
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

    /// Carry out the state machine's commands.
    pub(super) fn apply(
        &mut self,
        cmds: Vec<DialogCmd>,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) {
        for cmd in cmds {
            match cmd {
                DialogCmd::Talking { speaker, on } => {
                    // The talking flag is hashed figure state (MP-01-03), so a peer that was
                    // not the talker applies it too: the write is a command (MP-01-17).
                    let slot = match speaker {
                        Speaker::Npc => self.npc.map(|(slot, _)| slot),
                        Speaker::Hero => Some(hero),
                    };
                    if let Some(slot) = slot {
                        self.pending
                            .push(sf_game::Command::SetTalking { figure: slot, on });
                    }
                    let _ = world;
                }
                DialogCmd::Answer(id) => {
                    if std::env::var_os("OPENFORCE_DIALOG_LOG").is_some() {
                        eprintln!(
                            "spellforce: dialog answer {id} to npc {:?}",
                            self.talk_script_id
                        );
                    }
                    if let (Some(script), Some(npc_id)) = (script.as_mut(), self.talk_script_id) {
                        // Message 0x1F5D: the player chose answer `id`.
                        script.dialog_event(npc_id, DialogEvent::Answer(id));
                    }
                }
                DialogCmd::End => {
                    if let (Some(script), Some(npc_id)) = (script.as_mut(), self.talk_script_id) {
                        // Message 0x1F5B: the player closed the dialog.
                        script.dialog_event(npc_id, DialogEvent::End);
                    }
                }
                DialogCmd::Closed => {
                    self.hud.set_dialog(false);
                    self.talk_object_cell = None;
                    // The keys see the close ([`ZoneKeys::dialog_on`]), not the picture (O5-43).
                    self.npc_bust = None;
                    self.npc_pic = None;
                    self.npc_step = u32::MAX;
                    self.dialog_hero_pic = None;
                    self.dialog_hero_step = u32::MAX;
                    // A closed window is silent: the clip and the lip track end with it, so the
                    // modelled heads of its figures can be released (FACE-02-36; the lip track
                    // runs on the wall clock and would hold the mouth, and the head, on).
                    self.audio.push(DialogCmd::StopSpeech);
                    eprintln!("spellforce: dialog closed");
                }
                speech @ DialogCmd::Speak { .. } => {
                    // Assume the clip plays until the shell says otherwise (it reports after it
                    // started the clip, or found none). The line's serial restarts its talk movie.
                    super::bustanim::spoken_line_started();
                    self.voice = VoiceStatus::Playing;
                    self.audio.push(speech);
                }
                DialogCmd::StopSpeech => self.audio.push(DialogCmd::StopSpeech),
            }
        }
    }

    /// Pick the first offered answer (the smoke run's stand-in for a click).
    pub fn choose_first(
        &mut self,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) -> bool {
        self.dialog_answer(0, world, script, hero)
    }

    /// Pick offered answer `index` (0-based), as the dialog's number key does: only while the
    /// window waits for a choice. Returns whether an answer was taken.
    pub fn dialog_answer(
        &mut self,
        index: usize,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) -> bool {
        if !self.controller.is_open() || !self.controller.is_choosing() {
            return false;
        }
        let Some(option) = self.controller.view().options.get(index).cloned() else {
            return false;
        };
        let cmds = self.controller.choose(option.id);
        self.apply(cmds, world, script, hero);
        // The next turn is the dialog's key ([`ZoneInput::dialog`]): its own part of the panel.
        true
    }

    /// The dialog as the window shows it (for the scenario probe and captures).
    pub fn dialog_view(&self) -> Option<DialogView> {
        if self.dialog_open() {
            Some(self.controller.view())
        } else {
            None
        }
    }

    pub(super) fn view_hover(&self, view: &DialogView) -> Option<usize> {
        let (x, y) = self.pointer?;
        sf_ui::dialog::option_at(view.options.len(), x, y)
    }

    /// The two bust pictures for the current window size, rendered when the size changed.
    pub(super) fn ensure_busts(&mut self, scale: UiScale) {
        let Some(bust) = self.bust.as_ref() else {
            return;
        };
        let avatar = sf_ui::hud::portrait_pixels(sf_ui::hud::AVATAR_PORTRAIT, scale);
        let detail = self.hud.detail_pixels(scale);
        // The hero's dialog square is the engine's own 167 x 167 view (0x00A422E0 puts the
        // player's avatar in <>dvDetailViewRight, UI-01-195), not the detail window: its own
        // picture at the square's size. The steps replace it on the worker (`pump_pics`).
        if self.dialog_open() {
            let size = sf_ui::hud::portrait_pixels(sf_ui::hud::DIALOG_PORTRAIT_RIGHT, scale);
            if self
                .dialog_hero_pic
                .as_ref()
                .is_none_or(|(s, _)| *s != size)
            {
                let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
                let square = bust.clone().with_view(
                    sf_ui::hud::DIALOG_PORTRAIT_RIGHT.2,
                    sf_ui::hud::DIALOG_PORTRAIT_RIGHT.3,
                );
                self.dialog_hero_pic = square
                    .render(size.0, size.1, view, false)
                    .ok()
                    .map(|pic| (size, pic));
                self.dialog_hero_step = u32::MAX;
            }
        } else {
            self.dialog_hero_pic = None;
            self.dialog_hero_step = u32::MAX;
        }
        if self
            .busts
            .as_ref()
            .is_some_and(|(a, _, d, _)| *a == avatar && *d == detail)
        {
            return;
        }
        // The avatar button shows the quick-select face (the portrait atlas's camera, 0x007DF350,
        // UI-01-117: 0.6 model units round the head); the detail view shows head and shoulders.
        let a_view = bust.framing(
            avatar.0 as f32 / avatar.1.max(1) as f32,
            sf_ui::bust::ENGINE_PORTRAIT,
        );
        // The button's head is still: a detail view of another size (a dialog opens or closes)
        // keeps it. Rendered again it took the pose of the moment, and nothing repainted its zone.
        let kept = match self.busts.take() {
            Some((size, pic, _, _)) if size == avatar => Some(pic),
            _ => None,
        };
        let fresh = kept.is_none();
        let a = kept.map_or_else(|| bust.render(avatar.0, avatar.1, a_view, false), Ok);
        let d = bust.render(detail.0, detail.1, DETAIL_VIEW, false);
        if let (Ok(a), Ok(d)) = (a, d) {
            self.busts = Some((avatar, a, detail, d));
            if fresh {
                self.avatar_step = self.avatar_look;
            }
        }
    }

    /// The NPC speaker's picture for the dialog's left square, rendered when the size changed.
    pub(super) fn ensure_npc_pic(&mut self, scale: UiScale) {
        let Some(bust) = self.npc_bust.as_ref() else {
            self.npc_pic = None;
            return;
        };
        let size = sf_ui::hud::portrait_pixels(sf_ui::hud::DIALOG_PORTRAIT_LEFT, scale);
        if self.npc_pic.as_ref().is_some_and(|(s, _)| *s == size) {
            return;
        }
        let view = bust.framing(size.0 as f32 / size.1.max(1) as f32, DETAIL_VIEW);
        // The engine's 167 x 167 view: the speaker's camera row through the square's cut-out of
        // the screen, without the eye pull (UI-01-319).
        let square = bust.clone().with_view(
            sf_ui::hud::DIALOG_PORTRAIT_LEFT.2,
            sf_ui::hud::DIALOG_PORTRAIT_LEFT.3,
        );
        if let Ok(pic) = square.render(size.0, size.1, view, false) {
            self.npc_pic = Some((size, pic));
        } else {
            self.npc_pic = None;
        }
    }
}

/// The hero's bust, from the model the live scene drew it with, posed in its idle clip (the
/// arms hang as in the game; `None` when the hero has no model). The bust is rendered once per
/// scene, so it shows the clip at its first frame (time 0), not a running loop.
pub fn hero_bust(
    live: &sf_render::live::LiveScene,
    art: Option<&sf_render::Art>,
    hero: u16,
) -> Option<Bust> {
    let figure = live.figures.iter().find(|f| f.index == hero)?;
    let model = live.models.get(figure.model?)?;
    let idle = Some(sf_render::figure_anim::ClipKind::Idle);
    Some(match art {
        // The live scene took the model's textures: they are read again by name.
        Some(art) => Bust::from_pose_art(model, art, idle, 0.0, BUST_YAW),
        None => Bust::from_pose(model, idle, 0.0, BUST_YAW),
    })
}

/// The camera class of the figure in `slot` ([`sf_ui::bust::FigureClass`]), `hero` the player's
/// avatar.
pub fn figure_class(world: &World, slot: u16, hero: u16) -> sf_ui::bust::FigureClass {
    let figure = world.figure(slot);
    let female = figure.is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FEMALE));
    // The player's own avatar is hero-class whatever its job record holds at the moment.
    let kind = if slot == hero {
        sf_game::figure::KIND_AVATAR
    } else {
        figure.map_or(0, |f| f.job.task)
    };
    sf_ui::bust::FigureClass::of_kind(kind, figure.map_or(0, |f| f.race), female)
}

/// The bust of any figure with a skinned model (the selected figure's portrait).
pub fn figure_bust(
    live: &sf_render::live::LiveScene,
    art: Option<&sf_render::Art>,
    slot: u16,
) -> Option<Bust> {
    hero_bust(live, art, slot)
}

/// The yaw that turns the model's front to the bust camera (draft; the face texture shows
/// whether it is right).
pub const BUST_YAW: f32 = std::f32::consts::FRAC_PI_2;

/// Whether this tick's events hold a hit or a miss on `figure` (events 5, 0x19 and 0x1F). A tick of
/// a lasting spell is none (the record's word `+0x13`).
fn was_attacked(events: &[GameEvent], figure: u16) -> bool {
    events.iter().any(|event| {
        matches!(event, GameEvent::FigureHurt { figure: hurt, lasting: false, .. } if *hurt == figure)
    })
}

#[cfg(test)]
mod attack_tests {
    use super::*;

    #[test]
    fn a_hit_or_a_miss_on_the_avatar_is_an_attack_and_a_lasting_tick_is_not() {
        let hurt = |figure, damage, lasting| GameEvent::FigureHurt {
            attacker: 9,
            figure,
            damage,
            lasting,
        };
        assert!(was_attacked(&[hurt(1, 3, false)], 1));
        assert!(was_attacked(&[hurt(2, 3, false), hurt(1, 0, false)], 1));
        assert!(!was_attacked(&[hurt(1, 3, true), hurt(2, 3, false)], 1));
    }
}
