// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-meshhd — the pure-Rust HD-model pipeline (`docs/spec/ASSETS-03-HDMESH.md`).
//!
//! It turns a shipped `.msb` (plus its `.bor`/`.bsi` when it is skinned) into a refined,
//! glTF 2.0 binary [`sf_assets::gltf::HdMesh`] with **32-bit indices**, skinned to the ORIGINAL
//! skeleton. It replaces the Blender/FBX script `game_data/mwe_enhanced.py`; the reasons are
//! ASSETS-03-1 in the spec (boundary corners rounded by the crease curve, a uniform rescale by a
//! signed volume that open shells do not have, a broken rigged FBX round trip, and the original
//! engine's `u16` limit, none of which applies here).
//!
//! # The pipeline, in order
//!
//! 1. [`topology::CornerMesh::from_submesh`] — weld the submesh by position, keep UVs and the
//!    source normals per corner (`ASSETS-03-2`), resolve the skin through the `.bsi` to
//!    skeleton indices (`ASSETS-03-5`).
//! 2. The scheme of the category: [`loop_::subdivide`] (Loop with crease and corner rules,
//!    `ASSETS-03-3`) for buildings and nature, [`pn::refine`] (PN triangles on the source
//!    normals, interpolating, `ASSETS-03-3b`); UVs linear per face (`ASSETS-03-4`). A figure gets one
//!    smooth surface through all its submeshes instead ([`smooth::refine`], FACE-02-71).
//! 3. [`normals::corner_normals`] — one normal per corner, averaged within a smooth cluster
//!    (`ASSETS-03-6`).
//! 4. [`hd::build`] — choose the level from the triangle budget (`ASSETS-03-7`) and pack the
//!    result into the glTF vertex layout.
//!
//! Writing the file itself is [`sf_assets::gltf::write_glb`]; this crate never touches disk.

pub mod hd;
pub mod loop_;
mod near;
pub mod normals;
pub mod pn;
pub mod smooth;
mod sparse;
#[cfg(test)]
mod testmesh;
pub mod topology;

pub use hd::{
    build, figure_segments_within, Category, HdOptions, HdStats, Scheme, FIGURE_SEGMENTS_DEFAULT,
    FIGURE_SEGMENTS_HIGH,
};
pub use loop_::{subdivide, SubdivOptions};
pub use normals::{corner_normals, DEFAULT_SPLIT_ANGLE_DEG};
pub use pn::{ControlNormals, Patch};
pub use topology::{blend_influences, CornerMesh, Skin4, DEFAULT_WELD_EPSILON};

/// The HD model set of a game folder: the folder (and `<folder>.ofpak`) the models High draws are
/// in, entries named `<folder>/<stem>.glb`.
pub const BASE_SET: &str = "models_hd";

/// The optional second set (`models_hd_extreme/`, `models_hd_extreme.ofpak`): only the figures, at
/// [`FIGURE_SEGMENTS_HIGH`], which Model quality Extreme draws in front of [`BASE_SET`]'s
/// (ASSETS-03-18). Everything else, and High, reads the base set.
pub const EXTREME_SET: &str = "models_hd_extreme";

/// The pipeline's version, stamped into the conversion manifest so a rerun skips a model whose
/// source and tool version are unchanged (`ASSETS-r41.md`). **Bump the revision whenever the
/// output of [`build`] changes**, or a rerun keeps stale models.
pub const TOOL_VERSION: &str = "sf-meshhd 11";
