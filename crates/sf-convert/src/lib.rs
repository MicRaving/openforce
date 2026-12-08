// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-convert — the open-format conversion toolkit (WP-15).
//!
//! Layer 3 of the workspace: it consumes the layer-2 readers (`sf-assets`, `sf-map`, `sf-data`,
//! `sf-io`) plus `sf-core`, and produces files. It never owns game state and is never a runtime
//! dependency — the game reads the original formats directly; conversion is a tooling lane.
//!
//! This crate is the owner-sanctioned **alternative path** of `docs/FORMATS.md` §13, which
//! applies *only where full functionality is preserved*. For meshes the rule is specific: the
//! rewrite's glTF exporter quantises positions and dedupes vertices, so a faithful comparison
//! compares **submesh count, triangle count, material count and bounding boxes — never raw
//! vertex counts** — and the left-handed winding must be preserved (a standard Blender FBX export
//! inverts it and makes single-sided figures invisible; this crate never flips a corner).
//!
//! Every converter is paired with a **fidelity contract test** (see [`FidelityReport`]) and a
//! reload reader (see [`fidelity_from_gltf`]) so the dual-path rule holds: a report measured
//! from the source equals a report read back from the export.
//!
//! # What is here now
//!
//! * [`msb::msb_to_gltf`] — one `.msb` mesh to glTF (WP-15 MSB row). The 206-byte material block
//!   stays opaque and is carried base64 in `extras`; the material name is the labelled heuristic
//!   of `sf_assets::msb`, never an invented offset.
//! * [`msh::msh_to_gltf`] — one Krass `.msh` to glTF (per-corner UVs expanded to per-vertex).
//! * [`fidelity`] / [`fidelity_from_gltf`] — the §13 measurement and its glTF reload half.
//! * [`census::convert_msb_dir`] — export a whole corpus tree and aggregate.
//! * [`fbx`] / [`oracle`] — the **official-tool peer oracle** (dev-time only): a hand-written
//!   reader for `SF1_tool_fbx_io.exe`'s binary FBX output and the instrument that compares its
//!   submesh/triangle/material counts and bounding boxes against our reader
//!   (`docs/FORMATS.md` §13). No runtime path calls either.
//!
//! # Out of scope
//!
//! CFF→JSON, PAK→directory, map→JSON+terrain, `.bob`→glTF animation, video and save conversion
//! are separate converters with their own readers and fidelity tests; the game runtime; any
//! GPU/render use of the exported glTF.

pub mod census;
pub mod fbx;
pub mod gltf;
pub mod msb;
pub mod msh;
pub mod normal;
pub mod oracle;

pub use census::{convert_msb_dir, ConversionCensus};
pub use gltf::{dump_json, fidelity_from_gltf, FidelityReport, GltfView, GENERATOR, GLTF_SCHEMA};
pub use msb::{fidelity, msb_bytes_to_gltf, msb_to_gltf, msb_to_gltf_named};
pub use msh::{msh_bytes_to_gltf, msh_to_gltf, msh_to_gltf_named};
