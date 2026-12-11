// SPDX-License-Identifier: GPL-3.0-or-later
//! Visual effects: the engine's effect objects built from the shipped scripts, evaluated per
//! frame for what the sim and the scripts publish, and drawn over the scene (EFFECT-01).
//!
//! * [`library`] runs `object/object_effect_*.lua` against a recording host and keeps the
//!   effect objects, their movies and the registry `(effect type, line) -> object`;
//! * [`movie`] holds the tracks and the rules that map the effect clock to a track's parameter;
//! * [`eval`] walks an effect instance's object tree for one moment and emits billboards,
//!   meshes and target tints;
//! * [`draw`] uploads what [`eval`] emits and draws it after the scene's translucent pass.
//!
//! Rendering only reads: the instances come from the sim's effect records and the scripts'
//! effect table, timed by the sim tick plus the frame's interpolation.

pub mod beam;
pub mod consts;
pub mod draw;
pub mod eval;
pub mod glow;
pub mod library;
pub mod movie;
pub mod ring;

pub use draw::{EffectArt, EffectBatch, EffectLight, EffectRenderer, MAX_EFFECT_LIGHTS};
pub use eval::{
    billboard_palette, evaluate, evaluate_for, evaluate_with, flame_top, pool_light, stamped_alpha,
    standing_palette, Anchor, Draw, EffectInstance, Emitted, LightClass, LightDraw, Placement,
    Trails, BONE_COUNT, BONE_SHOOT, DISC_LIGHT, FLAME_GAIN, FLAME_RANGE, FLIGHT_CAP,
};
pub use library::{EffectLibrary, EffectObject, Element, LightElement, ObjectId};
pub use ring::GroundRing;

/// A figure's fade (`0..=1`, drawn as a dither in sixteenths) and `TargetColor` tint (`rgb`,
/// four bits a channel) in one number, the form [`crate::GpuRenderer::set_node_fades`] takes.
pub fn pack_fade_tint(fade: f32, tint: [f32; 3]) -> f32 {
    let q = (fade.clamp(0.0, 1.0) * 16.0).round();
    let ch = |v: f32| 15 - (v.clamp(0.0, 1.0) * 15.0).round() as u32;
    let inverse = (ch(tint[0]) << 8) | (ch(tint[1]) << 4) | ch(tint[2]);
    q + 17.0 * inverse as f32
}

/// The fade (`0..=1`) and the tint's inverse (15 minus each 4-bit channel, packed as a number
/// the shader unpacks; 0 is white) of a [`pack_fade_tint`] value.
pub fn unpack_fade_tint(packed: f32) -> (f32, f32) {
    let n = packed.max(0.0).round() as u32;
    ((n % 17) as f32 / 16.0, (n / 17) as f32)
}

#[cfg(test)]
mod fade_tint_tests {
    use super::*;

    #[test]
    fn a_fade_and_a_tint_survive_packing() {
        let (fade, inverse) = unpack_fade_tint(pack_fade_tint(0.5, [1.0, 0.0, 1.0]));
        assert!((fade - 0.5).abs() < 1e-6);
        assert_eq!(inverse as u32, 15 << 4);
        assert_eq!(unpack_fade_tint(pack_fade_tint(0.0, [1.0; 3])), (0.0, 0.0));
    }
}
