// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-effects — SpellForce 2's special effects, as data.
//!
//! An effect is an XML file under `base/gfx/effects/` (740 in the Gold PAKs). It names a
//! [`Element`] tree — emitters, lights, billboards, meshes, decals, satellites, animated meshes and
//! embedded sub-effects — and every element carries a [`Link`] (where it hangs: a bone or an
//! attachment slot), [`Static`] constants (the sound set) and [`Track`]s: keyed curves over a time
//! base with a mode for what happens outside their span.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("effect_absorbed_hit.xml")?;
//! let effect = sf2_effects::parse(&bytes, Some("effect_absorbed_hit.xml".to_string()))?;
//! println!("{} elements, {} tracks", effect.elements().len(), effect.tracks().len());
//! for reference in sf2_effects::references(&effect) {
//!     println!("{} {}", reference.kind.as_str(), reference.name);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # What this crate is, and is not
//!
//! It is a **reader**: it types the XML, keeps every attribute (unknown ones included), samples a
//! track ([`sample`]) and resolves an element's anchor against a figure ([`anchor`]). It does not
//! draw anything and it does not simulate particles; the mapping onto OpenForce's effect evaluator
//! and the cost of extending it are in `SF2\docs\spec\SF2-EFFECTS.md`.
//!
//! # Sources
//!
//! * the executable's own model, by RTTI: `CFxNodeMaster`, `CFxNodeLight`, `CFxNodeEmitter`,
//!   `CFxNodeBillboard`, `CFxNodeMesh`, `CFxNodeDecal`, `CFxNodeAnimatedMesh`, `CFxNodeSatellite`,
//!   `CFxTrackFloat`/`CFxTrackVector3`, `CFxTableInterpolate*`, `CFxNodeLink` and `CFxXmlStrings`
//!   (`Rust/target/decomp/sf2/index/rtti.tsv`, `0x00CAB0B4` … `0x00CB8928`);
//! * `src: 0x00930170 [decomp]`, the function that builds the track-name vocabulary, and
//!   `src: 0x0092CEB0 [decomp]`, `CFxNodeEmitter`'s constructor registering the track indices it
//!   reads;
//! * the GPL-3.0 BattleForge Special Effect Editor (Skylords Reborn) for the successor format's
//!   enums: `TrackType` (190 entries), `TrackDim`, `TrackMode`, `TrackInterpolationType`,
//!   `ParticleBlendMode`, `PlaybackMode`, `TimeAddress`, `ShadowMode`, `AlignmentAxis` and the
//!   rest of `Models/Enums`. Read as documentation; no code was copied from it.

pub mod anchor;
pub mod attrs;
pub mod model;
pub mod parse;
pub mod refs;
pub mod sample;
pub mod tracks;

pub use anchor::{
    attachment_index, resolve_anchor, Anchor, FigureRef, Resolution, SlotRef, ATTACHMENT_NAMES,
};
pub use attrs::Attrs;
pub use model::{
    Dim, Effect, Element, ElementKind, Entry, Link, Mode, Static, Track, KNOWN_EFFECT_ATTRS,
    KNOWN_ELEMENT_ATTRS, KNOWN_ENTRY_ATTRS, KNOWN_LINK_ATTRS, KNOWN_TRACK_ATTRS,
};
pub use parse::{parse, Error, MAX_DEPTH, MAX_ELEMENTS, MAX_ENTRIES};
pub use refs::{candidate_paths, references, RefKind, Reference};
pub use sample::{hold, key_clock, parameter, sample, Clock, Sampled};
pub use tracks::{track_index, EMITTER_TRACKS, TRACK_TYPES, UNREGISTERED_TRACK_NAMES};
