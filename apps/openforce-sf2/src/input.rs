// SPDX-License-Identifier: GPL-3.0-or-later
//! Keys and mouse into camera movement and actions. Everything here is OpenForce's: WASD, arrows and
//! the screen edge pan, the wheel zooms, Q/E and a middle drag rotate, Space centres on the avatar,
//! a left click on the ground walks the avatar, `1`-`7` answer a shown choice, F5/F9 quicksave and
//! load, P pauses, Esc quits.

use std::collections::BTreeSet;

use sf_render::{LiveButton, LiveEvent, LiveKey};

use crate::camera::CLICK_SLOP;

/// How long the cutscene key has to be held before it repeats, seconds. A tap is one skip; a held
/// key repeats, which runs a scene out (`SF2-CUT-INPUT`).
pub const SKIP_REPEAT_SECONDS: f32 = 0.12;

/// What an event asks the game to do beyond moving the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// A left click at a pixel: walk the avatar to the ground under it.
    Walk { x: f32, y: f32 },
    /// Wheel travel in notches.
    Zoom(f32),
    /// Centre the camera on the avatar.
    Centre,
    /// Pause or resume.
    Pause,
    /// Write the quicksave.
    QuickSave,
    /// Load the quicksave.
    QuickLoad,
    /// Answer the shown choice with this number key (1-7).
    Choose(u8),
    /// Leave the game.
    Quit,
}

/// The pointer and keys held.
#[derive(Debug, Clone, Default)]
pub struct InputState {
    held: BTreeSet<LiveKey>,
    cursor: Option<(f32, f32)>,
    left_down: Option<(f32, f32)>,
    middle: bool,
    drag: (f32, f32),
    unfocused: bool,
    /// How long the skip key has been held since it was pressed, seconds (`SF2-CUT-INPUT`).
    skip_held: f32,
}

impl InputState {
    /// Nothing held.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Take one event.
    pub fn event(&mut self, event: LiveEvent) -> Option<Action> {
        match event {
            LiveEvent::Key { key, pressed } => {
                if !pressed {
                    self.held.remove(&key);
                    if key == LiveKey::Space {
                        self.skip_held = 0.0;
                    }
                    return None;
                }
                // A key that was already held is an auto-repeat.
                if !self.held.insert(key) {
                    return None;
                }
                if key == LiveKey::Space {
                    self.skip_held = 0.0;
                }
                match key {
                    LiveKey::Space => Some(Action::Centre),
                    LiveKey::P | LiveKey::Pause => Some(Action::Pause),
                    LiveKey::F5 => Some(Action::QuickSave),
                    LiveKey::F9 => Some(Action::QuickLoad),
                    LiveKey::Escape => Some(Action::Quit),
                    LiveKey::Digit(n @ 1..=7) => Some(Action::Choose(n)),
                    _ => None,
                }
            }
            LiveEvent::Wheel(notches) => Some(Action::Zoom(notches)),
            LiveEvent::Cursor { x, y } => {
                if self.middle {
                    if let Some((px, py)) = self.cursor {
                        self.drag.0 += x - px;
                        self.drag.1 += y - py;
                    }
                }
                self.cursor = Some((x, y));
                None
            }
            // Sent only while the host holds the pointer (the middle drag).
            LiveEvent::Motion { dx, dy } => {
                if self.middle {
                    self.drag.0 += dx;
                    self.drag.1 += dy;
                }
                None
            }
            LiveEvent::CursorLeft => {
                self.cursor = None;
                None
            }
            LiveEvent::Button { button, pressed } => match button {
                LiveButton::Left => {
                    if pressed {
                        self.left_down = self.cursor;
                        None
                    } else {
                        let (down, at) = (self.left_down.take()?, self.cursor?);
                        ((down.0 - at.0).hypot(down.1 - at.1) <= CLICK_SLOP)
                            .then_some(Action::Walk { x: at.0, y: at.1 })
                    }
                }
                LiveButton::Middle => {
                    self.middle = pressed;
                    None
                }
                LiveButton::Right => None,
            },
            LiveEvent::Focus(focused) => {
                self.unfocused = !focused;
                if !focused {
                    self.held.clear();
                    self.middle = false;
                    self.left_down = None;
                }
                None
            }
            LiveEvent::Text(_) => None,
        }
    }

    fn axis(&self, plus: [LiveKey; 2], minus: [LiveKey; 2]) -> f32 {
        let on = |keys: [LiveKey; 2]| keys.iter().any(|k| self.held.contains(k));
        f32::from(i8::from(on(plus)) - i8::from(on(minus)))
    }

    /// The pan input of the held keys, `-1..=1` per axis: right and forward are positive.
    #[must_use]
    pub fn pan_axis(&self) -> (f32, f32) {
        (
            self.axis([LiveKey::D, LiveKey::Right], [LiveKey::A, LiveKey::Left]),
            self.axis([LiveKey::W, LiveKey::Up], [LiveKey::S, LiveKey::Down]),
        )
    }

    /// The rotation of the held keys: Q is positive, E negative.
    #[must_use]
    pub fn turn_axis(&self) -> f32 {
        f32::from(
            i8::from(self.held.contains(&LiveKey::Q)) - i8::from(self.held.contains(&LiveKey::E)),
        )
    }

    /// Take the middle drag's travel since the last call, pixels.
    pub fn take_drag(&mut self) -> (f32, f32) {
        std::mem::take(&mut self.drag)
    }

    /// Whether the middle button holds the pointer.
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.middle
    }

    /// The pointer inside the focused window, for the screen-edge pan.
    #[must_use]
    pub fn edge_cursor(&self) -> Option<(f32, f32)> {
        self.cursor.filter(|_| !self.unfocused && !self.middle)
    }

    /// Whether the skip key is held (`SF2-CUT-INPUT`).
    #[must_use]
    pub fn skip_held(&self) -> bool {
        self.held.contains(&LiveKey::Space)
    }

    /// The skip key's auto-repeat: `true` once every [`SKIP_REPEAT_SECONDS`] while it is held.
    /// The first press is the caller's own action, so the clock starts at the press.
    pub fn repeat_skip(&mut self, dt: f32) -> bool {
        if !self.skip_held() {
            self.skip_held = 0.0;
            return false;
        }
        if dt.is_finite() && dt > 0.0 {
            self.skip_held += dt;
        }
        if self.skip_held >= SKIP_REPEAT_SECONDS {
            self.skip_held -= SKIP_REPEAT_SECONDS;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn press(state: &mut InputState, key: LiveKey) -> Option<Action> {
        state.event(LiveEvent::Key { key, pressed: true })
    }

    fn release(state: &mut InputState, key: LiveKey) {
        state.event(LiveEvent::Key {
            key,
            pressed: false,
        });
    }

    #[test]
    fn keys_pan_and_turn_while_held() {
        let mut state = InputState::new();
        press(&mut state, LiveKey::W);
        press(&mut state, LiveKey::Right);
        press(&mut state, LiveKey::E);
        assert_eq!(state.pan_axis(), (1.0, 1.0));
        assert!((state.turn_axis() + 1.0).abs() < 1e-6);
        release(&mut state, LiveKey::W);
        assert_eq!(state.pan_axis(), (1.0, 0.0));
        state.event(LiveEvent::Focus(false));
        assert_eq!(state.pan_axis(), (0.0, 0.0));
        assert_eq!(state.edge_cursor(), None);
    }

    #[test]
    fn the_shortcut_keys_act_once_per_press() {
        let mut state = InputState::new();
        for (key, action) in [
            (LiveKey::Space, Action::Centre),
            (LiveKey::P, Action::Pause),
            (LiveKey::F5, Action::QuickSave),
            (LiveKey::F9, Action::QuickLoad),
            (LiveKey::Escape, Action::Quit),
            (LiveKey::Digit(3), Action::Choose(3)),
        ] {
            assert_eq!(press(&mut state, key), Some(action));
            assert_eq!(press(&mut state, key), None, "a repeat");
            release(&mut state, key);
        }
        assert_eq!(press(&mut state, LiveKey::Digit(8)), None);
        assert_eq!(press(&mut state, LiveKey::Digit(0)), None);
    }

    #[test]
    fn a_click_is_a_press_and_release_without_a_drag() {
        let mut state = InputState::new();
        let left = |pressed| LiveEvent::Button {
            button: LiveButton::Left,
            pressed,
        };
        state.event(LiveEvent::Cursor { x: 100.0, y: 50.0 });
        assert_eq!(state.event(left(true)), None);
        state.event(LiveEvent::Cursor { x: 102.0, y: 51.0 });
        assert_eq!(
            state.event(left(false)),
            Some(Action::Walk { x: 102.0, y: 51.0 })
        );
        state.event(left(true));
        state.event(LiveEvent::Cursor { x: 200.0, y: 51.0 });
        assert_eq!(state.event(left(false)), None);
        assert_eq!(state.event(left(false)), None, "a release without a press");
    }

    #[test]
    fn a_middle_drag_collects_travel_from_either_source() {
        let mut state = InputState::new();
        state.event(LiveEvent::Cursor { x: 10.0, y: 10.0 });
        state.event(LiveEvent::Button {
            button: LiveButton::Middle,
            pressed: true,
        });
        assert!(state.dragging());
        state.event(LiveEvent::Cursor { x: 14.0, y: 9.0 });
        state.event(LiveEvent::Motion { dx: 3.0, dy: 2.0 });
        assert_eq!(state.take_drag(), (7.0, 1.0));
        assert_eq!(state.take_drag(), (0.0, 0.0));
    }

    #[test]
    fn the_held_skip_key_repeats_and_a_tap_does_not() {
        // SF2-CUT-INPUT: one press is one skip; a held key repeats.
        let mut state = InputState::new();
        assert!(!state.repeat_skip(1.0), "nothing held");
        press(&mut state, LiveKey::Space);
        assert!(state.skip_held());
        assert!(!state.repeat_skip(SKIP_REPEAT_SECONDS / 2.0));
        assert!(state.repeat_skip(SKIP_REPEAT_SECONDS), "the repeat");
        assert!(!state.repeat_skip(0.01), "the clock restarted");
        release(&mut state, LiveKey::Space);
        assert!(!state.skip_held());
        assert!(!state.repeat_skip(1.0));
        // A new press starts the clock again.
        press(&mut state, LiveKey::Space);
        assert!(!state.repeat_skip(SKIP_REPEAT_SECONDS / 2.0));
    }
}
