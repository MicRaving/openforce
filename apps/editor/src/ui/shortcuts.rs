// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's shortcut registry: one chord per command, rebindable, saved with the settings.
//!
//! Owner's design (2026-11-25, `target/editorux12/REPORT.md` §5.1, "Shortcut set"): Ctrl+S,
//! Ctrl+Z/Y, Ctrl+K, Ctrl+P, F5, F1, Ctrl+1..9 for the rail, and the F1 overlay as the one place
//! that shows every key and where a key is rebound. The keys are not a second list beside
//! [`crate::ui::commands`]: the registry's `chord` fields are the defaults, and
//! [`Bindings::overrides`] holds only what the user changed, so a new command arrives with its
//! default key and the palette, the overlay and the keyboard all read the same table.
//!
//! # Rules the module keeps
//!
//! - One chord is one command. Rebinding a chord that another command holds takes it away from
//!   that command (the overlay says which one lost it); the old owner is left without a key
//!   rather than with a hidden second binding.
//! - A chord must keep typing possible: it needs Ctrl or Alt, unless it is a function key (F1..F20
//!   on their own are free). A plain letter or digit is refused with that sentence.
//! - A cleared binding is stored as `null`, so "nothing" is a decision that survives a restart
//!   and is not silently replaced by the default.
//! - The overrides are kept in the editor settings file
//!   (`crate::ui::settings::EditorSettings::keys`; `OPENFORCE_EDITOR_SETTINGS` names another
//!   file, which the capture scripts use so a scripted rebind never edits the user's settings).

use std::collections::BTreeMap;

use egui::Key;

use crate::ui::commands::{self, Command, Do, Group, Scope};
use crate::ui::icons::Icon;
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets;

/// The egui temp-data key that remembers the previous frame's keyboard focus.
fn frame_focus_id() -> egui::Id {
    egui::Id::unique("openforce-editor-frame-focus")
}

/// The one rule for keyboard focus (EDAUD-08, EDAUD-27, EDAUD-28): while a text field has the
/// keyboard, the field owns the bare keys and its own undo, so global Undo/Redo, section commands
/// and the canvas keys stay out of its way.
///
/// egui clears the focus at the start of the pass in which Escape (or Tab) arrives, before any
/// widget runs; [`record_focus`] therefore remembers the focus the previous frame ended with, so
/// that frame's Escape still counts as typing for the whole frame.
pub fn typing(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_pass_nr();
    let current = ctx.egui_wants_keyboard_input();
    if let Some((stored_frame, value)) =
        ctx.data(|data| data.get_temp::<(u64, bool)>(frame_focus_id()))
    {
        if stored_frame == frame {
            return value || current;
        }
        if stored_frame + 1 == frame && value {
            return true;
        }
    }
    current
}

/// Remember whether a text field has the keyboard at the end of this editor frame; [`typing`]
/// reads it on the next one. The shell calls this once at the end of every frame.
pub fn record_focus(ctx: &egui::Context) {
    let frame = ctx.cumulative_pass_nr();
    let focused = ctx.egui_wants_keyboard_input();
    ctx.data_mut(|data| data.insert_temp(frame_focus_id(), (frame, focused)));
}

/// Whether a key is a named key that types no text: it can be bound to a section command without
/// eating typing.
fn is_non_typing_key(key: Key) -> bool {
    matches!(
        key,
        Key::Delete
            | Key::Insert
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Escape
    )
}

/// The key names the registry writes and parses, one table for both directions so they cannot
/// drift apart.
pub const KEYS: &[(Key, &str)] = &[
    (Key::A, "A"),
    (Key::B, "B"),
    (Key::C, "C"),
    (Key::D, "D"),
    (Key::E, "E"),
    (Key::F, "F"),
    (Key::G, "G"),
    (Key::H, "H"),
    (Key::I, "I"),
    (Key::J, "J"),
    (Key::K, "K"),
    (Key::L, "L"),
    (Key::M, "M"),
    (Key::N, "N"),
    (Key::O, "O"),
    (Key::P, "P"),
    (Key::Q, "Q"),
    (Key::R, "R"),
    (Key::S, "S"),
    (Key::T, "T"),
    (Key::U, "U"),
    (Key::V, "V"),
    (Key::W, "W"),
    (Key::X, "X"),
    (Key::Y, "Y"),
    (Key::Z, "Z"),
    (Key::Num0, "0"),
    (Key::Num1, "1"),
    (Key::Num2, "2"),
    (Key::Num3, "3"),
    (Key::Num4, "4"),
    (Key::Num5, "5"),
    (Key::Num6, "6"),
    (Key::Num7, "7"),
    (Key::Num8, "8"),
    (Key::Num9, "9"),
    (Key::F1, "F1"),
    (Key::F2, "F2"),
    (Key::F3, "F3"),
    (Key::F4, "F4"),
    (Key::F5, "F5"),
    (Key::F6, "F6"),
    (Key::F7, "F7"),
    (Key::F8, "F8"),
    (Key::F9, "F9"),
    (Key::F10, "F10"),
    (Key::F11, "F11"),
    (Key::F12, "F12"),
    (Key::F13, "F13"),
    (Key::F14, "F14"),
    (Key::F15, "F15"),
    (Key::F16, "F16"),
    (Key::F17, "F17"),
    (Key::F18, "F18"),
    (Key::F19, "F19"),
    (Key::F20, "F20"),
    (Key::Enter, "Enter"),
    (Key::Escape, "Esc"),
    (Key::Tab, "Tab"),
    (Key::Space, "Space"),
    (Key::Backspace, "Backspace"),
    (Key::Delete, "Delete"),
    (Key::Insert, "Insert"),
    (Key::Home, "Home"),
    (Key::End, "End"),
    (Key::PageUp, "PageUp"),
    (Key::PageDown, "PageDown"),
    (Key::ArrowUp, "ArrowUp"),
    (Key::ArrowDown, "ArrowDown"),
    (Key::ArrowLeft, "ArrowLeft"),
    (Key::ArrowRight, "ArrowRight"),
    (Key::Backslash, "\\"),
    (Key::Slash, "/"),
    (Key::OpenBracket, "["),
    (Key::CloseBracket, "]"),
    (Key::Backtick, "`"),
    (Key::Minus, "-"),
    (Key::Equals, "="),
    (Key::Period, "."),
    (Key::Semicolon, ";"),
    (Key::Quote, "'"),
    (Key::Comma, ","),
];

/// Whether a key is a function key: the only keys that may be bound without Ctrl or Alt.
fn is_function_key(key: Key) -> bool {
    KEYS.iter().any(|(other, name)| {
        *other == key
            && name
                .strip_prefix('F')
                .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty())
    })
}

/// A key with its modifiers: what one command is bound to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

impl Chord {
    /// Parse the registry's chord text (`Ctrl+S`, `Ctrl+Shift+P`, `F1`), case-insensitively.
    pub fn parse(text: &str) -> Result<Chord, String> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut key = None;
        for part in text.split('+') {
            let part = part.trim();
            if part.is_empty() {
                return Err(format!("'{text}' is not a shortcut"));
            }
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => ctrl = true,
                "shift" => shift = true,
                "alt" | "option" => alt = true,
                other => {
                    let found = KEYS
                        .iter()
                        .find(|(_, name)| name.to_ascii_lowercase() == other)
                        .map(|(key, _)| *key)
                        .ok_or_else(|| format!("'{part}' is not a key the editor knows"))?;
                    if key.replace(found).is_some() {
                        return Err(format!("'{text}' names more than one key"));
                    }
                }
            }
        }
        let key = key.ok_or_else(|| format!("'{text}' names no key"))?;
        Ok(Chord {
            ctrl,
            alt,
            shift,
            key,
        })
    }

    /// The chord as the registry writes it.
    pub fn as_text(&self) -> String {
        let mut text = String::new();
        if self.ctrl {
            text.push_str("Ctrl+");
        }
        if self.alt {
            text.push_str("Alt+");
        }
        if self.shift {
            text.push_str("Shift+");
        }
        text.push_str(
            KEYS.iter()
                .find(|(key, _)| *key == self.key)
                .map(|(_, name)| *name)
                .unwrap_or("?"),
        );
        text
    }

    /// Whether this chord can be a global shortcut without eating typing: Ctrl or Alt, or a
    /// function key on its own.
    pub fn is_global(&self) -> bool {
        self.ctrl || self.alt || is_function_key(self.key)
    }

    /// Whether a section-scoped command may use this chord without eating typing: a chord with
    /// Ctrl or Alt, a function key, or a named key that types no character (Delete, arrows...).
    pub fn keeps_typing(&self) -> bool {
        self.is_global() || is_non_typing_key(self.key)
    }

    /// The egui modifiers this chord stands for.
    pub fn modifiers(&self) -> egui::Modifiers {
        egui::Modifiers {
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            mac_cmd: false,
            command: self.ctrl,
        }
    }

    /// Whether a physical key press is exactly this chord (no extra or missing modifier).
    pub fn matches(&self, modifiers: &egui::Modifiers, key: Key) -> bool {
        key == self.key
            && modifiers.ctrl == self.ctrl
            && modifiers.alt == self.alt
            && modifiers.shift == self.shift
    }

    /// Take this chord's press out of the frame's input, if it is there. Consuming it keeps a
    /// focused text field from acting on the same press.
    pub fn take(&self, ctx: &egui::Context) -> bool {
        let mut taken = false;
        ctx.input_mut(|input| {
            let found = input.events.iter().position(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => self.matches(modifiers, *key),
                _ => false,
            });
            if let Some(index) = found {
                input.events.remove(index);
                taken = true;
            }
        });
        taken
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_text())
    }
}

/// What a rebinding did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rebound {
    /// The command that lost the chord, if it belonged to another one.
    pub displaced: Option<&'static str>,
}

/// The user's bindings: the registry's defaults, plus one override per changed command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bindings {
    /// Command id to chord text; `None` means the user cleared the command's key.
    overrides: BTreeMap<String, Option<String>>,
}

impl Bindings {
    /// The registry's defaults, nothing overridden.
    pub fn new() -> Self {
        Self::default()
    }

    /// The overrides as the settings file stores them.
    pub fn overrides(&self) -> &BTreeMap<String, Option<String>> {
        &self.overrides
    }

    /// Take the overrides from the settings file: unknown command ids and unparsable chords are
    /// dropped (the settings are a convenience, never a reason to start with a broken key).
    pub fn set_overrides(&mut self, overrides: BTreeMap<String, Option<String>>) {
        self.overrides = overrides
            .into_iter()
            .filter(|(id, _)| commands::by_id(id).is_some())
            .filter(|(_, chord)| match chord {
                Some(text) => Chord::parse(text).is_ok(),
                None => true,
            })
            .collect();
    }

    /// Whether the command's chord is the user's rather than the default.
    pub fn is_rebound(&self, id: &str) -> bool {
        self.overrides.contains_key(id)
    }

    /// The chord text of a command, defaults included; `None` when it has no key.
    pub fn chord_text(&self, id: &str) -> Option<String> {
        if let Some(override_) = self.overrides.get(id) {
            return override_.clone();
        }
        commands::by_id(id).and_then(|command| command.chord.map(str::to_string))
    }

    /// The chord of a command, parsed.
    pub fn chord(&self, id: &str) -> Option<Chord> {
        self.chord_text(id)
            .and_then(|text| Chord::parse(&text).ok())
    }

    /// Every chord the command answers to now: its own, plus the registry's synonyms while the
    /// command still has its default key (a rebind replaces the whole set).
    pub fn chords_of(&self, id: &str) -> Vec<Chord> {
        let mut chords: Vec<Chord> = self.chord(id).into_iter().collect();
        if !self.overrides.contains_key(id) {
            if let Some(command) = commands::by_id(id) {
                chords.extend(
                    command
                        .also
                        .iter()
                        .filter_map(|text| Chord::parse(text).ok()),
                );
            }
        }
        chords
    }

    /// Whether the command answers to `chord` now.
    pub fn answers(&self, id: &str, chord: Chord) -> bool {
        self.chords_of(id).contains(&chord)
    }

    /// The command a chord stands for.
    #[allow(dead_code)] // A lookup over the same table the keyboard takes presses from.
    pub fn command(&self, chord: Chord) -> Option<&'static Command> {
        commands::COMMANDS
            .iter()
            .find(|command| self.answers(command.id, chord))
    }

    /// Take whichever bound command is pressed this frame. A press that no command answers is
    /// left alone, so a text field still receives it. While a text field has the keyboard, Undo,
    /// Redo and every section-scoped chord are left to the field (EDAUD-08, EDAUD-29).
    #[allow(dead_code)] // The shell calls `take_command_if`; this is its unfiltered form for tests.
    pub fn take_command(&self, ctx: &egui::Context) -> Option<&'static Command> {
        self.take_command_if(ctx, |_| true)
    }

    /// [`Bindings::take_command`] with an answer for whether the section on show can act on the
    /// command; a command the section does not answer leaves its key press unconsumed.
    pub fn take_command_if(
        &self,
        ctx: &egui::Context,
        available: impl Fn(&'static Command) -> bool,
    ) -> Option<&'static Command> {
        let pressed = pressed_chord(ctx)?;
        let command = commands::COMMANDS
            .iter()
            .find(|command| self.answers(command.id, pressed))?;
        let typing = typing(ctx);
        if typing
            && (command.scope() == Scope::Section || matches!(command.run, Do::Undo | Do::Redo))
        {
            return None;
        }
        if !available(command) {
            return None;
        }
        let _ = pressed.take(ctx);
        Some(command)
    }

    /// Bind `chord` to `id`. A chord another command holds moves to this one; a chord that a
    /// text field needs is refused.
    pub fn rebind(&mut self, id: &str, chord: Chord) -> Result<Rebound, String> {
        let Some(command) = commands::by_id(id) else {
            return Err(format!("there is no command '{id}'"));
        };
        let allowed = match command.scope() {
            Scope::Global => chord.is_global(),
            Scope::Section => chord.keeps_typing(),
        };
        if !allowed {
            return Err(format!(
                "{} needs Ctrl or Alt, an F-key, or a key that types no text (a section's Delete \
                 or arrows), so typing stays possible",
                chord
            ));
        }
        let text = chord.as_text();
        let mut displaced = None;
        for command in &commands::COMMANDS {
            if command.id != id && self.answers(command.id, chord) {
                displaced = Some(command.id);
                self.overrides.insert(command.id.to_string(), None);
            }
        }
        self.overrides.insert(id.to_string(), Some(text));
        Ok(Rebound { displaced })
    }

    /// Give the command its default chord back.
    pub fn reset(&mut self, id: &str) {
        self.overrides.remove(id);
    }

    /// Give every command its default chord back.
    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// Chords that more than one command answers to (a hand-edited settings file can still make
    /// one): the pairs the overlay marks in red.
    pub fn conflicts(&self) -> Vec<(String, Vec<&'static str>)> {
        let mut by_chord: Vec<(String, Vec<&'static str>)> = Vec::new();
        for command in &commands::COMMANDS {
            for chord in self.chords_of(command.id) {
                let text = chord.as_text();
                match by_chord.iter_mut().find(|(other, _)| *other == text) {
                    Some((_, ids)) => ids.push(command.id),
                    None => by_chord.push((text, vec![command.id])),
                }
            }
        }
        by_chord.retain(|(_, ids)| ids.len() > 1);
        by_chord
    }
}

/// The F1 overlay: the whole key map, one row per command, and the rebinding in place.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    /// Whether the overlay is up.
    pub open: bool,
    /// The command waiting for its new key, while the user presses it.
    pub listening: Option<&'static str>,
    /// The last rebind's result, or why a chord was refused.
    pub message: Option<String>,
}

impl Overlay {
    /// Close the overlay, cancelling a rebind in progress.
    pub fn close(&mut self) {
        self.open = false;
        self.listening = None;
    }
}

/// What the overlay asks the shell to do after a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    #[default]
    Nothing,
    /// A binding changed: write the settings.
    Changed,
    /// The user closed it (Esc, the close button or F1).
    Close,
}

impl Action {
    fn merge(self, other: Action) -> Action {
        match (self, other) {
            (Action::Close, _) | (_, Action::Close) => Action::Close,
            (Action::Changed, _) | (_, Action::Changed) => Action::Changed,
            _ => Action::Nothing,
        }
    }
}

/// Draw the F1 overlay and carry out a rebinding the user started.
///
/// While [`Overlay::listening`] names a command, the next key press becomes that command's chord
/// (Esc cancels). The press is consumed, so it cannot also type into a field behind the overlay.
pub fn overlay(ctx: &egui::Context, state: &mut Overlay, bindings: &mut Bindings) -> Action {
    if !state.open {
        return Action::Nothing;
    }
    let mut action = Action::Nothing;
    let mut close = false;

    // The key press a rebind is waiting for, taken before any widget sees it.
    if let Some(id) = state.listening {
        if let Some((key, modifiers)) = pressed_key(ctx) {
            consume_key(ctx, key);
            if key == Key::Escape {
                state.listening = None;
                state.message = Some("Rebinding cancelled".to_string());
            } else {
                let chord = Chord {
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    shift: modifiers.shift,
                    key,
                };
                match bindings.rebind(id, chord) {
                    Ok(rebound) => {
                        state.listening = None;
                        action = action.merge(Action::Changed);
                        state.message = Some(match (rebound.displaced, commands::by_id(id)) {
                            (Some(other), Some(command)) => format!(
                                "{} is now {}; {} has no key until you give it one",
                                command.label,
                                chord,
                                commands::by_id(other).map_or(other, |c| c.label)
                            ),
                            (None, Some(command)) => {
                                format!("{} is now {chord}", command.label)
                            }
                            _ => format!("bound to {chord}"),
                        });
                    }
                    Err(why) => state.message = Some(why),
                }
            }
        }
    } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
        close = true;
    }

    let mut open = state.open;
    egui::Window::new("Keyboard shortcuts")
        .id(egui::Id::unique("shortcut-overlay"))
        .collapsible(false)
        .resizable(false)
        .default_width(620.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(
                        "Every command and its key. Rebind a key here; Esc closes the overlay.",
                    )
                    .small()
                    .color(EMBER_FORGE.dim),
                );
                widgets_hint(ui, "F1");
            });
            if let Some(id) = state.listening {
                let label = commands::by_id(id).map_or(id, |command| command.label);
                ui.label(
                    egui::RichText::new(format!("Press the key for {label} now — Esc cancels"))
                        .color(EMBER_FORGE.warn),
                );
            }
            if let Some(message) = &state.message {
                ui.label(egui::RichText::new(message).small().color(EMBER_FORGE.dim));
            }
            let conflicts = bindings.conflicts();
            ui.add_space(style::SPACE_1);
            egui::ScrollArea::vertical()
                .id_salt("shortcut-overlay-scroll")
                .max_height(600.0)
                .show(ui, |ui| {
                    // One line per command: a dense table, so the whole map fits in one view.
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for group in Group::ALL {
                        ui.add_space(style::SPACE_2);
                        ui.label(
                            egui::RichText::new(group.title().to_uppercase())
                                .size(10.0)
                                .color(EMBER_FORGE.mute),
                        );
                        for command in commands::of_group(group) {
                            if shortcut_row(ui, command, state, bindings, &conflicts) {
                                action = action.merge(Action::Changed);
                            }
                        }
                    }
                });
            ui.add_space(style::SPACE_2);
            ui.horizontal(|ui| {
                if widgets::button(
                    ui,
                    widgets::ButtonKind::Ghost,
                    Some(Icon::Undo),
                    "Reset all keys",
                    !bindings.overrides().is_empty(),
                    "Give every command its default key back",
                )
                .clicked()
                {
                    bindings.reset_all();
                    state.message = Some("Every command has its default key again".to_string());
                    action = action.merge(Action::Changed);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(
                        ui,
                        widgets::ButtonKind::Default,
                        None,
                        "Close",
                        true,
                        "Close the overlay (Esc)",
                    )
                    .clicked()
                    {
                        close = true;
                    }
                });
            });
        });

    if !open {
        close = true;
    }
    if close {
        state.close();
        action = action.merge(Action::Close);
    }
    action
}

/// One command's row: its word, its chord, and the rebind and reset buttons.
///
/// Returns whether a binding changed.
fn shortcut_row(
    ui: &mut egui::Ui,
    command: &'static Command,
    state: &mut Overlay,
    bindings: &mut Bindings,
    conflicts: &[(String, Vec<&'static str>)],
) -> bool {
    let mut changed = false;
    let chord = bindings.chord_text(command.id);
    let listening = state.listening == Some(command.id);
    let in_conflict = chord.as_ref().is_some_and(|text| {
        conflicts
            .iter()
            .any(|(other, ids)| other == text && ids.len() > 1)
    });
    ui.horizontal(|ui| {
        let (label_rect, _) = ui.allocate_exact_size(egui::vec2(250.0, 18.0), egui::Sense::hover());
        ui.painter().text(
            label_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            format!("{}  {}", command.icon.glyph(), command.label),
            egui::FontId::proportional(style::SMALL),
            EMBER_FORGE.text,
        );
        let key_text = if listening {
            "press a key…".to_string()
        } else {
            chord.clone().unwrap_or_else(|| "no key".to_string())
        };
        let key_color = match (listening, in_conflict, chord.is_some()) {
            (true, _, _) => EMBER_FORGE.warn,
            (_, true, _) => EMBER_FORGE.error,
            (_, _, false) => EMBER_FORGE.mute,
            _ => EMBER_FORGE.accent,
        };
        let (key_rect, _) = ui.allocate_exact_size(egui::vec2(110.0, 18.0), egui::Sense::hover());
        ui.painter().text(
            key_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            key_text,
            egui::FontId::monospace(style::SMALL),
            key_color,
        );
        if widgets::button(
            ui,
            widgets::ButtonKind::Ghost,
            None,
            "Rebind",
            !listening,
            "Press it, then the new key",
        )
        .clicked()
        {
            state.listening = Some(command.id);
            state.message = None;
        }
        if bindings.is_rebound(command.id)
            && widgets::button(
                ui,
                widgets::ButtonKind::Ghost,
                None,
                "Reset",
                true,
                "Give this command its default key back",
            )
            .clicked()
        {
            bindings.reset(command.id);
            if state.listening == Some(command.id) {
                state.listening = None;
            }
            state.message = Some(format!("{} has its default key again", command.label));
            changed = true;
        }
        if in_conflict {
            ui.label(
                egui::RichText::new("shared key")
                    .small()
                    .color(EMBER_FORGE.error),
            );
        }
    });
    changed
}

/// The first key press of this frame as a chord.
fn pressed_chord(ctx: &egui::Context) -> Option<Chord> {
    let (key, modifiers) = pressed_key(ctx)?;
    Some(Chord {
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
        key,
    })
}

/// The first key press of this frame, with its modifiers.
fn pressed_key(ctx: &egui::Context) -> Option<(Key, egui::Modifiers)> {
    ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => Some((*key, *modifiers)),
            _ => None,
        })
    })
}

/// Remove one key press from this frame's input.
fn consume_key(ctx: &egui::Context, key: Key) {
    ctx.input_mut(|input| {
        let index = input.events.iter().position(|event| {
            matches!(event, egui::Event::Key { key: pressed, pressed: true, .. } if *pressed == key)
        });
        if let Some(index) = index {
            input.events.remove(index);
        }
    });
}

/// A key hint in the title-bar's style, for the overlay's own line.
fn widgets_hint(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .monospace()
            .size(style::SMALL)
            .color(EMBER_FORGE.mute),
    );
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ctx_with(input: egui::RawInput) -> (egui::Context, egui::FullOutput) {
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(input, |_| {});
        output.textures_delta.clear();
        (ctx, output)
    }

    fn key_input(key: Key, modifiers: egui::Modifiers) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..egui::RawInput::default()
        }
    }

    #[test]
    fn chords_round_trip_and_refuse_what_a_text_field_needs() {
        for text in [
            "Ctrl+S",
            "Ctrl+Shift+P",
            "Alt+Enter",
            "F1",
            "F12",
            "Ctrl+Alt+K",
        ] {
            let chord = Chord::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(chord.as_text(), text, "{text}");
            assert!(chord.is_global(), "{text}");
        }
        for text in ["S", "Shift+S", "1"] {
            let chord = Chord::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert!(!chord.is_global(), "{text} would eat typing");
        }
        for text in ["", "Ctrl+", "Ctrl+Nope", "Ctrl+S+T"] {
            assert!(Chord::parse(text).is_err(), "{text}");
        }
        assert_eq!(
            Chord::parse("ctrl+s").map(|c| c.as_text()),
            Ok("Ctrl+S".to_string())
        );
        assert_eq!(
            Chord::parse("ESC").map(|c| c.as_text()),
            Ok("Esc".to_string())
        );
    }

    #[test]
    fn the_defaults_are_the_registry_and_a_rebind_replaces_them() {
        let mut bindings = Bindings::new();
        assert_eq!(
            bindings.chord_text("project.save").as_deref(),
            Some("Ctrl+S")
        );
        assert!(!bindings.is_rebound("project.save"));
        let rebound = bindings
            .rebind("project.save", Chord::parse("F6").expect("F6"))
            .expect("F6 is free");
        assert_eq!(rebound.displaced, None);
        assert_eq!(bindings.chord_text("project.save").as_deref(), Some("F6"));
        assert!(bindings.is_rebound("project.save"));
        bindings.reset("project.save");
        assert_eq!(
            bindings.chord_text("project.save").as_deref(),
            Some("Ctrl+S")
        );
    }

    #[test]
    fn a_taken_chord_moves_to_the_new_owner_and_a_plain_key_is_refused() {
        let mut bindings = Bindings::new();
        // F6 held by nobody; F5 is Play's.
        let rebound = bindings
            .rebind("project.save", Chord::parse("F5").expect("F5"))
            .expect("F5 is a function key");
        assert_eq!(rebound.displaced, Some("project.play"));
        assert_eq!(bindings.chord_text("project.save").as_deref(), Some("F5"));
        assert_eq!(
            bindings.chord_text("project.play"),
            None,
            "the old owner is cleared"
        );
        // A letter without Ctrl would eat typing, and an unknown command is refused.
        assert!(bindings
            .rebind("project.save", Chord::parse("Q").expect("Q"))
            .is_err());
        assert!(bindings
            .rebind("no.such", Chord::parse("Ctrl+Q").expect("Q"))
            .is_err());
        // The cleared binding is a decision, not a fallback to the default.
        bindings.set_overrides(bindings.overrides().clone());
        assert_eq!(bindings.chord_text("project.play"), None);
        bindings.reset_all();
        assert_eq!(bindings.chord_text("project.play").as_deref(), Some("F5"));
    }

    #[test]
    fn the_synonyms_answer_until_the_command_is_rebound() {
        let mut bindings = Bindings::new();
        let shift_z = Chord::parse("Ctrl+Shift+Z").expect("Ctrl+Shift+Z");
        assert!(bindings.answers("edit.redo", shift_z));
        assert_eq!(
            bindings.command(shift_z).map(|command| command.id),
            Some("edit.redo")
        );
        // A rebound Redo keeps only the new chord: the synonym belongs to the default.
        bindings
            .rebind("edit.redo", Chord::parse("F8").expect("F8"))
            .expect("F8 is free");
        assert!(!bindings.answers("edit.redo", shift_z));
        assert_eq!(bindings.command(shift_z), None);
        // And a chord only a synonym held is still free to take.
        let rebound = bindings
            .rebind("project.save", shift_z)
            .expect("nothing answers Ctrl+Shift+Z now");
        assert_eq!(rebound.displaced, None);
    }

    #[test]
    fn a_real_key_press_runs_the_command_the_bindings_name() {
        let mut bindings = Bindings::new();
        let (ctx, _) = ctx_with(key_input(
            Key::P,
            egui::Modifiers {
                ctrl: true,
                command: true,
                ..egui::Modifiers::NONE
            },
        ));
        let found = bindings.take_command(&ctx);
        assert_eq!(found.map(|c| c.id), Some("find.anything"));
        // It was consumed: a second look in the same frame finds nothing.
        assert_eq!(bindings.take_command(&ctx).map(|c| c.id), None);

        // After the rebind the same press runs the new command and the old one does nothing.
        bindings
            .rebind("help.shortcuts", Chord::parse("Ctrl+P").expect("Ctrl+P"))
            .expect("F1 owner loses it");
        let (ctx, _) = ctx_with(key_input(
            Key::P,
            egui::Modifiers {
                ctrl: true,
                command: true,
                ..egui::Modifiers::NONE
            },
        ));
        assert_eq!(
            bindings.take_command(&ctx).map(|c| c.id),
            Some("help.shortcuts")
        );
        let (ctx, _) = ctx_with(key_input(Key::F1, egui::Modifiers::NONE));
        assert_eq!(bindings.take_command(&ctx).map(|c| c.id), None);
    }

    #[test]
    fn the_settings_round_trip_keeps_only_known_commands_and_good_chords() {
        let mut bindings = Bindings::new();
        bindings
            .rebind("edit.undo", Chord::parse("F7").expect("F7"))
            .expect("F7 is free");
        let saved = bindings.overrides().clone();
        let mut loaded = Bindings::new();
        let mut with_junk = saved.clone();
        with_junk.insert("no.such.command".to_string(), Some("Ctrl+Q".to_string()));
        with_junk.insert("edit.redo".to_string(), Some("Nonsense".to_string()));
        loaded.set_overrides(with_junk);
        assert_eq!(loaded.chord_text("edit.undo").as_deref(), Some("F7"));
        assert_eq!(loaded.chord_text("edit.redo").as_deref(), Some("Ctrl+Y"));
        assert!(!loaded.is_rebound("no.such.command"));
        assert_eq!(loaded, bindings, "junk is dropped, the real rebind stays");
    }

    #[test]
    fn conflicts_are_reported_for_a_hand_edited_pair() {
        let mut bindings = Bindings::new();
        let mut overrides = BTreeMap::new();
        overrides.insert("edit.undo".to_string(), Some("Ctrl+S".to_string()));
        bindings.set_overrides(overrides);
        let conflicts = bindings.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts
            .iter()
            .any(|(chord, ids)| chord == "Ctrl+S" && ids.len() == 2));
    }

    /// EDAUD-08 and EDAUD-29: while a text field has the keyboard, global Undo/Redo and
    /// section-scoped keys (Delete, F2, Ctrl+F...) stay with the field; the press is not consumed.
    #[test]
    fn undo_redo_and_section_keys_wait_for_a_focused_field() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("focus-probe-field");
        let mut text = String::new();
        let empty = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut first = ctx.run_pass(empty, |ctx| {
            ctx.root_ui(|ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
                ui.memory_mut(|memory| memory.request_focus(id));
            });
        });
        first.textures_delta.clear();
        assert!(typing(&ctx), "the field has the keyboard");

        let bindings = Bindings::new();
        for (key, modifiers) in [
            (
                Key::Z,
                egui::Modifiers {
                    ctrl: true,
                    command: true,
                    ..egui::Modifiers::NONE
                },
            ),
            (Key::Delete, egui::Modifiers::NONE),
        ] {
            let mut found = None;
            let mut left = 0usize;
            let mut output = ctx.run_pass(key_input(key, modifiers), |ctx| {
                ctx.root_ui(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                });
                found = bindings.take_command(ctx).map(|command| command.id);
                left = ctx.input(|input| input.events.len());
            });
            output.textures_delta.clear();
            assert_eq!(found, None, "{key:?} must not fire while typing");
            assert_eq!(left, 1, "{key:?} is left for the field");
        }

        // Without a focused field the same presses run the commands.
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(key_input(Key::Delete, egui::Modifiers::NONE), |_| {});
        output.textures_delta.clear();
        assert!(!typing(&ctx));
        assert_eq!(
            bindings.take_command(&ctx).map(|command| command.id),
            Some("edit.delete")
        );
        let mut output = ctx.run_pass(
            key_input(
                Key::Z,
                egui::Modifiers {
                    ctrl: true,
                    command: true,
                    ..egui::Modifiers::NONE
                },
            ),
            |_| {},
        );
        output.textures_delta.clear();
        assert_eq!(
            bindings.take_command(&ctx).map(|command| command.id),
            Some("edit.undo")
        );
    }

    #[test]
    fn a_section_command_takes_a_non_typing_key_and_refuses_a_letter() {
        let mut bindings = Bindings::new();
        // Delete is a named key, not a letter: a section command can take it.
        assert!(bindings
            .rebind("edit.delete", Chord::parse("Delete").expect("Delete"))
            .is_ok());
        assert!(bindings
            .rebind("edit.delete", Chord::parse("F4").expect("F4"))
            .is_ok());
        // A plain letter would still eat typing.
        assert!(bindings
            .rebind("edit.delete", Chord::parse("Q").expect("Q"))
            .is_err());
        // A global command still needs Ctrl, Alt or an F-key: plain Delete is refused for it.
        assert!(bindings
            .rebind("project.save", Chord::parse("Delete").expect("Delete"))
            .is_err());
    }

    #[test]
    fn the_overlay_draws_the_whole_map_and_takes_a_new_key() {
        let ctx = egui::Context::default();
        let mut state = Overlay {
            open: true,
            ..Overlay::default()
        };
        let mut bindings = Bindings::new();
        // A frame with no input: it draws and changes nothing.
        let empty = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(empty, |ctx| {
            assert_eq!(overlay(ctx, &mut state, &mut bindings), Action::Nothing);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty(), "the overlay draws");
        assert!(state.open);
        // Start a rebind on Save and press F6: the press becomes its chord.
        state.listening = Some("project.save");
        let mut changed = Action::Nothing;
        let mut output = ctx.run_pass(key_input(Key::F6, egui::Modifiers::NONE), |ctx| {
            changed = overlay(ctx, &mut state, &mut bindings);
        });
        output.textures_delta.clear();
        assert_eq!(changed, Action::Changed);
        assert_eq!(bindings.chord_text("project.save").as_deref(), Some("F6"));
        assert!(state.listening.is_none());
        assert!(state.message.is_some(), "the overlay says what happened");
    }
}
