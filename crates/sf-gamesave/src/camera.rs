// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera's save block (chunk `0xFA1`, CAM-01-10).
//!
//! The engine writes the view into the current map's dump. The save helper `0x007E8850` creates
//! the chunk, writes the active mode's id (`0x007E66B0`) and hands the stream to that mode's own
//! save (vtable `+8`); the load `0x007E72F0` reads the id, switches the mode without a
//! notification (`0x007E9770`) and hands the stream to the mode's load (vtable `+4`). The two
//! blocks this port models, as read from the mode bodies:
//!
//! | mode | block after the id byte | writer / reader |
//! |---|---|---|
//! | 0 standard | `f32 target x, y, z` (`0x007E88C0` / `0x007E7390` through `0x00786DF0` / `0x00786B30`), one `f32` yaw and one `f32` roll - the angle object stores its angle (`0x00786DC0` / `0x00786AF0`; the setter `0x005E6CB0` re-derives sin/cos) - and one `u8` zoom step (`0x00786F60` / `0x007867F0`) | 22 bytes |
//! | 2 third person | the followed **figure's engine handle** as two `u32` words (`0x00787080`; the mode's own writer stores `handle & 0xff` then `handle >> 8`), one `u8` step, one `f32` yaw and one `f32` pitch target (the mode's writer and reader, CAM-01-10) | 18 bytes |
//!
//! The handle is the engine's entity handle, not a figure slot of ours: its **low byte is the
//! entity kind** (`1` = figure; `0x0086E740`'s switch reads the kind and looks the id up in the
//! 0x2B3-byte figure table, CORE-00-anchors) and its upper 24 bits are the record id. Writing our
//! own slot into the kind byte made the original look up a different record (SAV-07).
//!
//! The standard mode stores no distance and no pitch: both follow from the step (CAM-01-02). Its
//! roll is always 0 in the shipped mode (CAM-01-02), so a save of ours writes 0 and a load ignores
//! it. The mode byte is the engine's mode id (0 standard, 1 free, 2 third person, 3 scripted,
//! 4 editor, 5 dialog, CAM-01-01); a block of a mode this port does not model is left exactly as
//! the source wrote it, because the engine's own mode objects own those layouts.

/// The chunk id of the camera block in the current map's dump.
pub const CHUNK: u16 = 0xFA1;
/// The chunk version every retail save carries.
pub const VERSION: u16 = 1;
/// Mode 0: the standard in-game camera.
pub const STANDARD: u8 = 0;
/// Mode 2: the third-person ("RPG") camera.
pub const THIRD_PERSON: u8 = 2;

/// The standard block's length: mode + target + yaw + roll + step.
pub const STANDARD_LEN: usize = 22;
/// The third-person block's length: mode + two handle words + step + yaw + pitch.
pub const THIRD_PERSON_LEN: usize = 18;

/// The low byte of an engine handle that names a **figure** (`0x0086E740` case 1 reads the
/// 0x2B3-byte figure table for it; the other kinds are objects, buildings and the like).
pub const FIGURE_KIND: u32 = 1;

/// The view a save records, as the engine's camera writes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraSave {
    /// Mode 0: the orbit target in world units (the standard eye does not use its z, CAM-01-05),
    /// the yaw, the roll and the zoom step.
    Standard {
        target: [f32; 3],
        yaw: f32,
        roll: f32,
        step: u8,
    },
    /// Mode 2: the figure the camera follows - the **id part** of the engine's figure handle, not a
    /// slot of ours - its one zoom step, the yaw and the pitch the view eases to (CAM-01-14).
    ThirdPerson {
        figure: u16,
        step: u8,
        yaw: f32,
        pitch: f32,
    },
}

impl CameraSave {
    /// The mode id the block's first byte carries.
    pub fn mode(self) -> u8 {
        match self {
            CameraSave::Standard { .. } => STANDARD,
            CameraSave::ThirdPerson { .. } => THIRD_PERSON,
        }
    }

    /// The block the engine writes, byte for byte.
    pub fn encode(self) -> Vec<u8> {
        match self {
            CameraSave::Standard {
                target,
                yaw,
                roll,
                step,
            } => {
                let mut out = Vec::with_capacity(STANDARD_LEN);
                out.push(STANDARD);
                for v in target.into_iter().chain([yaw, roll]) {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.push(step);
                out
            }
            CameraSave::ThirdPerson {
                figure,
                step,
                yaw,
                pitch,
            } => {
                // The mode's writer stores the handle's low byte and the handle shifted by 8 as two
                // u32 words (`0x00787080` stores four bytes each; CAM-01-10), then the step byte
                // and two angles. The low byte is the entity kind (1 = figure), the rest the record
                // id; our own figure slot went into the kind byte before (SAV-07).
                let handle = FIGURE_KIND | (u32::from(figure) << 8);
                let mut out = Vec::with_capacity(THIRD_PERSON_LEN);
                out.push(THIRD_PERSON);
                out.extend_from_slice(&(handle & 0xFF).to_le_bytes());
                out.extend_from_slice(&(handle >> 8).to_le_bytes());
                out.push(step);
                for v in [yaw, pitch] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out
            }
        }
    }

    /// The view a block records. `None` for a mode this port does not model, a block that is cut
    /// short, or a value that is not finite (a corrupt block must not reach the camera).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (&mode, rest) = bytes.split_first()?;
        let get = |at: usize| -> Option<f32> {
            let raw: [u8; 4] = rest.get(at..at.checked_add(4)?)?.try_into().ok()?;
            let v = f32::from_le_bytes(raw);
            v.is_finite().then_some(v)
        };
        let u8_at = |at: usize| rest.get(at).copied();
        let u32_at = |at: usize| -> Option<u32> {
            let raw: [u8; 4] = rest.get(at..at.checked_add(4)?)?.try_into().ok()?;
            Some(u32::from_le_bytes(raw))
        };
        match mode {
            STANDARD => {
                if bytes.len() != STANDARD_LEN {
                    return None;
                }
                Some(CameraSave::Standard {
                    target: [get(0)?, get(4)?, get(8)?],
                    yaw: get(12)?,
                    roll: get(16)?,
                    step: u8_at(20)?,
                })
            }
            THIRD_PERSON => {
                if bytes.len() != THIRD_PERSON_LEN {
                    return None;
                }
                let low = u32_at(0)?;
                let high = u32_at(4)?;
                if low > 0xFF || high > 0xFFFF {
                    return None;
                }
                let handle = low | (high << 8);
                // The engine's mode follows whatever the handle names; this port models the figure
                // (kind 1) only, so an object's handle leaves the view at the default instead of
                // following something the third-person camera is never entered on (CAM-01-11).
                if handle & 0xFF != FIGURE_KIND {
                    return None;
                }
                Some(CameraSave::ThirdPerson {
                    figure: u16::try_from(handle >> 8).ok()?,
                    step: u8_at(8)?,
                    yaw: get(9)?,
                    pitch: get(13)?,
                })
            }
            _ => None,
        }
    }

    /// Whether two records are the same view in the fields this port models. The standard
    /// target's z and the roll are not modelled (CAM-01-02, -05), and a third-person handle is the
    /// engine's own figure numbering: a save that has not moved keeps the source's exact bytes,
    /// unknown fields and all.
    pub fn same_view(&self, other: &Self) -> bool {
        match (self, other) {
            (
                CameraSave::Standard {
                    target: a,
                    yaw: ay,
                    step: astep,
                    ..
                },
                CameraSave::Standard {
                    target: b,
                    yaw: by,
                    step: bstep,
                    ..
                },
            ) => a[0] == b[0] && a[1] == b[1] && ay == by && astep == bstep,
            (
                CameraSave::ThirdPerson {
                    yaw: ay,
                    pitch: ap,
                    step: astep,
                    ..
                },
                CameraSave::ThirdPerson {
                    yaw: by,
                    pitch: bp,
                    step: bstep,
                    ..
                },
            ) => ay == by && ap == bp && astep == bstep,
            _ => false,
        }
    }

    /// The zoom step clamped to the four the standard mode has (CAM-01-02). A corrupt byte must
    /// not index the step tables.
    pub fn clamped_step(step: u8) -> u8 {
        step.min(3)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;

    /// The retail Greyfell start save's block: target (93.44, 366.24, 0), yaw 0, roll 0, step 2.
    const RETAIL: &str = "00e385ba420b1fb74300000000000000000000000002";

    fn retail_bytes() -> Vec<u8> {
        (0..RETAIL.len() / 2)
            .filter_map(|i| u8::from_str_radix(&RETAIL[i * 2..i * 2 + 2], 16).ok())
            .collect()
    }

    #[test]
    fn the_retail_standard_block_reads_and_writes_back_byte_for_byte() {
        let bytes = retail_bytes();
        let view = CameraSave::decode(&bytes).expect("the T-001 start save's camera block");
        let CameraSave::Standard {
            target,
            yaw,
            roll,
            step,
        } = view
        else {
            panic!("mode 0 is the standard view");
        };
        assert!((target[0] - 93.2615).abs() < 1e-3, "{target:?}");
        assert!((target[1] - 366.242_5).abs() < 1e-3, "{target:?}");
        assert_eq!(target[2], 0.0);
        assert_eq!(yaw, 0.0);
        assert_eq!(roll, 0.0);
        assert_eq!(step, 2);
        assert_eq!(
            view.encode(),
            bytes,
            "untouched, the block is byte-identical"
        );
        assert_eq!(bytes.len(), STANDARD_LEN);
    }

    #[test]
    fn the_standard_view_round_trips_with_a_turned_view_and_the_far_step() {
        let view = CameraSave::Standard {
            target: [123.5, 456.25, 0.0],
            yaw: 1.2,
            roll: 0.0,
            step: 3,
        };
        let bytes = view.encode();
        assert_eq!(bytes.len(), STANDARD_LEN);
        assert_eq!(CameraSave::decode(&bytes), Some(view));
    }

    #[test]
    fn the_third_person_block_round_trips_with_its_two_handle_words() {
        // The engine's writer stores the handle's low byte and the handle shifted by 8 as two
        // four-byte words (0x00787080; CAM-01-10), then step, yaw and the pitch target. The low
        // byte is the entity kind - 1 for a figure (0x0086E740) - and the second word the record.
        let view = CameraSave::ThirdPerson {
            figure: 0x1234,
            step: 0,
            yaw: 0.5,
            pitch: 0.1,
        };
        let bytes = view.encode();
        assert_eq!(bytes.len(), THIRD_PERSON_LEN);
        assert_eq!(
            bytes[1..5],
            1u32.to_le_bytes(),
            "the handle's kind byte: figure"
        );
        assert_eq!(bytes[5..9], 0x1234u32.to_le_bytes(), "the figure record id");
        assert_eq!(CameraSave::decode(&bytes), Some(view));
    }

    #[test]
    fn an_unknown_mode_or_a_cut_block_is_not_read() {
        // Free (1), scripted (3), editor (4) and dialog (5) have their own mode objects.
        for mode in [1u8, 3, 4, 5] {
            let mut bytes = retail_bytes();
            bytes[0] = mode;
            assert_eq!(CameraSave::decode(&bytes), None, "mode {mode}");
        }
        assert_eq!(CameraSave::decode(&[]), None);
        assert_eq!(CameraSave::decode(&retail_bytes()[..21]), None);
        assert_eq!(CameraSave::decode(&retail_bytes()[..12]), None);
        // Not a number.
        let mut nan = retail_bytes();
        nan[1..5].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(CameraSave::decode(&nan), None);
        // A handle whose kind byte is not a figure (2 = a world object) is not the mode's figure.
        let mut object = CameraSave::ThirdPerson {
            figure: 1,
            step: 0,
            yaw: 0.0,
            pitch: 0.0,
        }
        .encode();
        object[1..5].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(CameraSave::decode(&object), None);
        // A figure id past the 16-bit slots this port has is refused, not truncated.
        let mut wide = CameraSave::ThirdPerson {
            figure: 1,
            step: 0,
            yaw: 0.0,
            pitch: 0.0,
        }
        .encode();
        wide[5..9].copy_from_slice(&0x1_0000u32.to_le_bytes());
        assert_eq!(CameraSave::decode(&wide), None);
    }

    #[test]
    fn the_unmodelled_fields_do_not_make_a_view_different() {
        let a = CameraSave::Standard {
            target: [1.0, 2.0, 0.0],
            yaw: 1.2,
            roll: 0.0,
            step: 2,
        };
        let b = CameraSave::Standard {
            target: [1.0, 2.0, 9.5],
            yaw: 1.2,
            roll: 0.3,
            step: 2,
        };
        assert!(a.same_view(&b), "z and roll are not modelled");
        let c = CameraSave::Standard {
            target: [1.0, 2.5, 0.0],
            yaw: 1.2,
            roll: 0.0,
            step: 2,
        };
        assert!(!a.same_view(&c), "the target moved");
        let tp = CameraSave::ThirdPerson {
            figure: 7,
            step: 0,
            yaw: 1.2,
            pitch: 0.0,
        };
        let other_hero = CameraSave::ThirdPerson {
            figure: 9,
            step: 0,
            yaw: 1.2,
            pitch: 0.0,
        };
        assert!(tp.same_view(&other_hero), "the engine's handle is not ours");
        assert!(!tp.same_view(&a), "a different mode is a different view");
    }

    #[test]
    fn the_step_is_clamped_to_the_four_the_mode_has() {
        assert_eq!(CameraSave::clamped_step(0), 0);
        assert_eq!(CameraSave::clamped_step(3), 3);
        assert_eq!(CameraSave::clamped_step(4), 3);
        assert_eq!(CameraSave::clamped_step(255), 3);
    }
}
