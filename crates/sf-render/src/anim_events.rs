// SPDX-License-Identifier: GPL-3.0-or-later
//! Timed animation events of a drawn figure (`docs/spec/RENDER-06-FIGURES.md`
//! RENDER-06-D9 and RENDER-06-D35).
//!
//! src: 0x0086B330 (the list walk), 0x0086B3D0 (one event fire), 0x008B0EB0 (the pair lookup),
//! 0x00D76368 (the hook) [decomp]
//!
//! The engine fires sound cues from animation clips. An animated object holds a vector of
//! four-byte entries at `+0x20..+0x24`; the walk (0x0086B330) calls the event fire once per
//! entry, and the animation name it hands over is built fresh on every iteration from the
//! object's own first animation record (`+0x14` list, name at `+0x34`, 0x0086AF20) - never from
//! the entry being visited. A figure with N entries therefore fires the same event set N times,
//! not one clip per entry.
//!
//! One fire (0x0086B3D0) computes the elapsed clip times (the world time at `0x00D75D38+0x9C`
//! and the second time at `+0xA0`, each minus the caller's start), wraps both by the record's
//! loop length (`+0xC - +0x8`) while its loop flag `+0x14` is 1, and then either
//! - takes the (time, value) pair of the shared time record that the frame covers
//!   (0x008B0EB0: the first pair whose time is at most the later time and above the earlier
//!   one), using its value as the event id, `-1` falling back to the record's `+0x38`; or
//! - when the time record is not ready, fires the record's `+0x38` id only if
//!   `+0x34 + +0x3C` (offset + delay) lies between the two times.
//!
//! The hook the engine calls is the sound system's (`0x00D76368`, installed by the sound
//! main's `0x005BE530` handler): the event id names a Lua sound function and the animation
//! name and payload are its arguments. The event rows are built from Lua when the figure library
//! loads (`object/object_figure_init.lua`'s `AddSound`/`SetSoundOffset`, ids by
//! `script/DrwSound.lua`'s sorted keys, RENDER-06-D35); ours plays those cues through the sound
//! lane's own tables (`sf_sound`'s work/combat rows and `apps/openforce/src/play/sound.rs`), so
//! this module stays the dispatch only; [`fire_all`] is the entry the figure draw would call.
//!
//! That is the final resolution of RENDER-06-D35's open row (sound159): the engine's event list
//! lives in animation records the shipped `.bob`/`.bor` files do not carry (no event section),
//! while the Lua rows are already consumed by cue name - wiring this dispatch to the same rows
//! would play every cue twice. The hook's own job, picking one file from a cue's list, is
//! `sf_sound`'s (`SOUND-01-19`).

/// The engine's placeholder animation name when an object has no animation record
/// (0x0086AF20's literal).
pub const NO_ANIMATION_NAME: &str = "-no animation name-";

/// One event record of an animated object: the fields the fire 0x0086B3D0 reads.
///
/// The engine keeps the loop flag and the selected pair value in the same word at `+0x14`
/// (the flag is read before the lookup, the value written and read after it); here they are
/// two fields, and [`fire_event`] follows the same order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimEvent {
    /// `+0x08` / `+0x0C`: the loop range, in seconds.
    pub loop_start: f32,
    pub loop_end: f32,
    /// `+0x14`: the loop flag; `1` wraps the elapsed times by the loop length.
    pub loop_flag: i32,
    /// `+0x34`: the event's offset in the clip.
    pub offset: f32,
    /// `+0x38`: the event id fired when no keyed value matches.
    pub id: i32,
    /// `+0x3C`: the delay after the offset.
    pub delay: f32,
    /// `+0x40`: the payload handed to the hook.
    pub payload: u32,
    /// `+0xA0`: the record's own end time (the second elapsed time's source).
    pub end: f32,
    /// `+0x04`: the gate 0x00784380 tests; the keyed-value path runs only when it is non-zero.
    pub gate: i32,
}

/// The shared time record 0x008B0EB0 looks a pair up in: its (time, value) pairs at
/// `+0x08..+0x0C` and the selected value at `+0x14`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeKeys {
    pub pairs: Vec<(f32, f32)>,
    /// The value the last successful [`TimeKeys::lookup`] selected.
    pub selected: f32,
}

impl TimeKeys {
    /// 0x008B0EB0: take the first pair whose time is at most `later` and above `earlier`,
    /// store its value at `+0x14` and answer true; false when no pair brackets the window.
    pub fn lookup(&mut self, later: f32, earlier: f32) -> bool {
        for (time, value) in &self.pairs {
            if *time <= later && earlier < *time {
                self.selected = *value;
                return true;
            }
        }
        false
    }
}

/// One event handed to the hook: the event id, the animation name and the record's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FiredEvent<'a> {
    pub id: i32,
    pub name: &'a str,
    pub payload: u32,
}

/// Wrap two elapsed times by the loop length while it is shorter than the first
/// (0x0086B3D0's `for (; loop < first; first -= loop) second -= loop;`).
fn wrap_loop(event: &AnimEvent, first: f32, second: f32) -> (f32, f32) {
    let (mut first, mut second) = (first, second);
    if event.loop_flag == 1 {
        let length = event.loop_end - event.loop_start;
        while length < first {
            first -= length;
            second -= length;
        }
    }
    (first, second)
}

/// One event fire (0x0086B3D0).
///
/// `start` is the caller's clip start and `world_time` the world clock at `0x00D75D38+0x9C`;
/// the second time is the record's own `+0xA0` (`end`). `keys` is the shared time record;
/// `name_has_keys` is whether the named animation's record is ready (`0x008B0F00` non-zero).
/// The result is the event the hook would fire, if any.
pub fn fire_event<'a>(
    event: &AnimEvent,
    name: &'a str,
    name_has_keys: bool,
    keys: &mut TimeKeys,
    start: f32,
    world_time: f32,
) -> Option<FiredEvent<'a>> {
    let first = world_time - start;
    let second = event.end - start;
    if event.gate != 0 && name_has_keys {
        let (first, second) = wrap_loop(event, first, second);
        if keys.lookup(first, second) {
            let mut id = keys.selected as i32;
            if id == -1 {
                id = event.id;
            }
            return Some(FiredEvent {
                id,
                name,
                payload: event.payload,
            });
        }
        return None;
    }
    let (first, second) = wrap_loop(event, first, second);
    let at = event.offset + event.delay;
    if at <= first && second < at {
        Some(FiredEvent {
            id: event.id,
            name,
            payload: event.payload,
        })
    } else {
        None
    }
}

/// The list walk (0x0086B330): one event fire per four-byte entry of the object's
/// `+0x20..+0x24`, each with the name rebuilt from the object's first animation record.
///
/// `entries` is that range's entry count, `first_anim_name` the first animation record's name
/// (`None` when the `+0x14` list is empty: the engine's [`NO_ANIMATION_NAME`] is passed).
/// Because the loop never reads the entries, every iteration fires the same event set.
pub fn fire_all<'a>(
    event: &AnimEvent,
    entries: usize,
    first_anim_name: Option<&'a str>,
    name_has_keys: bool,
    keys: &mut TimeKeys,
    start: f32,
    world_time: f32,
) -> Vec<FiredEvent<'a>> {
    let name = first_anim_name.unwrap_or(NO_ANIMATION_NAME);
    let mut fired = Vec::new();
    for _ in 0..entries {
        if let Some(e) = fire_event(event, name, name_has_keys, keys, start, world_time) {
            fired.push(e);
        }
    }
    fired
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn event() -> AnimEvent {
        AnimEvent {
            loop_start: 0.0,
            loop_end: 1.0,
            loop_flag: 0,
            offset: 0.25,
            id: 42,
            delay: 0.25,
            payload: 7,
            end: 10.0,
            gate: 0,
        }
    }

    /// 0x008B0EB0 brackets a window: the first pair at most the later time and above the
    /// earlier one; the boundary belongs to the later time.
    #[test]
    fn the_pair_lookup_brackets_the_window() {
        let mut keys = TimeKeys {
            pairs: vec![(1.0, 7.0), (2.0, 9.0)],
            selected: 0.0,
        };
        assert!(keys.lookup(1.5, 0.5));
        assert_eq!(keys.selected, 7.0);
        // The upper bound is inclusive, the lower one exclusive.
        assert!(keys.lookup(2.0, 1.0));
        assert_eq!(keys.selected, 9.0);
        assert!(!keys.lookup(2.0, 2.0));
        assert!(!keys.lookup(0.5, 0.0));
        // The selected value is kept on a miss.
        assert_eq!(keys.selected, 9.0);
    }

    /// 0x0086B3D0: the keyed value fires when the frame covers it, -1 falls back to the
    /// record's id, and the fallback offset + delay fires only inside the window.
    #[test]
    fn a_keyed_value_or_the_offset_window_names_the_event() {
        let mut keys = TimeKeys {
            pairs: vec![(1.0, 7.0), (2.0, -1.0)],
            selected: 0.0,
        };
        let mut e = event();
        e.end = 0.3;
        e.gate = 1;
        // The window is (second, first]: start 0, world time 1.5, second time 0.3.
        let fired = fire_event(&e, "walk", true, &mut keys, 0.0, 1.5);
        assert_eq!(fired.map(|f| f.id), Some(7));
        // A value of -1 falls back to the record's own id (only the second pair brackets).
        e.end = 1.5;
        let fired = fire_event(&e, "walk", true, &mut keys, 0.0, 2.5);
        assert_eq!(fired.map(|f| f.id), Some(e.id));
        // No pair covers it: the keyed path fires nothing (no fallback).
        e.end = 2.5;
        assert_eq!(fire_event(&e, "walk", true, &mut keys, 0.0, 3.0), None);
        // Without a ready record, offset + delay (0.5) fires inside (0.3, 1.0].
        e.end = 0.3;
        let fired = fire_event(&e, "walk", false, &mut keys, 0.0, 1.0);
        assert_eq!(fired.map(|f| (f.id, f.payload)), Some((42, 7)));
        assert_eq!(fire_event(&e, "walk", false, &mut keys, 0.0, 0.4), None);
    }

    /// The loop wrap subtracts the loop length while the elapsed time is longer, so the same
    /// window comes back every period.
    #[test]
    fn the_loop_wrap_repeats_the_window_every_period() {
        let mut looping = event();
        looping.loop_flag = 1;
        looping.end = 0.5;
        looping.gate = 1;
        let mut keys = TimeKeys {
            pairs: vec![(0.8, 3.0)],
            selected: 0.0,
        };
        // One period: the window (0.5, 0.9] covers the pair at 0.8.
        let fired = fire_event(&looping, "walk", true, &mut keys, 0.0, 0.9);
        assert_eq!(fired.map(|f| f.id), Some(3));
        // The same window one period later: elapsed 1.9 wraps to 0.9 (the second time wraps
        // with it) and the pair at 0.8 is covered again.
        let fired = fire_event(&looping, "walk", true, &mut keys, 0.0, 1.9);
        assert_eq!(fired.map(|f| f.id), Some(3));
        // Just outside it: nothing.
        assert_eq!(
            fire_event(&looping, "walk", true, &mut keys, 0.0, 2.4),
            None
        );
    }

    /// 0x0086B330: N entries fire the same event set N times; an empty animation list passes
    /// the engine's placeholder name.
    #[test]
    fn every_entry_fires_the_same_event_set() {
        let keys = &mut TimeKeys::default();
        let mut e = event();
        e.end = 0.3;
        let fired = fire_all(&e, 3, Some("walk"), false, keys, 0.0, 1.0);
        assert_eq!(fired.len(), 3);
        assert!(fired
            .iter()
            .all(|f| f.id == 42 && f.name == "walk" && f.payload == 7));
        assert!(fire_all(&e, 0, Some("walk"), false, keys, 0.0, 1.0).is_empty());
        let unnamed = fire_all(&e, 1, None, false, keys, 0.0, 1.0);
        assert_eq!(unnamed.first().map(|f| f.name), Some(NO_ANIMATION_NAME));
    }
}
