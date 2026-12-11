// SPDX-License-Identifier: GPL-3.0-or-later
//! The shared Off / Low / High entry labels of the Graphics page's drop-downs (the normal maps'
//! relief and the sharpening use them). The wind-blown ambient particles row that stood here (ours,
//! RENDER-04 V-07) was taken out of the menu (owner 2026-12-09) together with its setting: a saved
//! `Graphic.AmbientParticles` is read and dropped (`options_levels::migrate`), and the effect is
//! never switched on by the game (only a scenario's `ambient` rig does).

/// The drop-downs' entries: Off, Low, High (ours).
pub const LABEL_OFF: u16 = 0xF0C1;
pub const LABEL_LOW: u16 = 0xF0C2;
pub const LABEL_HIGH: u16 = 0xF0C3;
