// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-assets — how a SpellForce 2 figure becomes a skinned, animated model.
//!
//! A figure is a `.drs` "drawing resource": a small container of class payloads. The four classes a
//! renderer needs are
//!
//! * [`mesh::MeshFile`] (`CDspMeshFile`) — the drawn meshes, their vertex streams and materials;
//! * [`skeleton::Skeleton`] (`CSkSkeleton`) — the bind pose and the bone tree;
//! * [`classes::Skin`] (`CSkSkinInfo`) — four weights and four bones per unique position;
//! * [`classes::Geometry`] (`CGeoMesh`) — the collision hull whose positions the skin is indexed by.
//!
//! Beside them a `.drs` may carry a `CDspJointMap` ([`classes::JointMap`]), a locator list
//! ([`classes::LocatorList`], the attachment points) and collision/occlusion OBB trees, which this
//! crate preserves but does not decode. Clips are separate `.ska` files ([`ska::Clip`]) and the
//! job → clip mapping is an XML `.ams` ([`ams::AnimSet`]). [`draw::ModelData`] is the flat,
//! renderer-neutral form of a model, [`crossfade::Crossfade`] the blend times between jobs.
//!
//! Trees are not figures and have no mesh: [`spt::Spt`] reads a SpeedTreeRT parameter file
//! (its picture names and dimension header) and [`treeatlas::Atlas`] the per-folder `data.txt`
//! that says which cell of the folder's composite map each leaf card uses;
//! [`treeatlas::TreeFiles`] resolves a database tree model to the art beside it.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("figure_human_guard.drs")?;
//! let drs = sf2_assets::drs::Drs::parse(&bytes)?;
//! let figure = sf2_assets::figure::Figure::from_drs(&drs).ok_or("not a skinned figure")?;
//! let bind = figure.pose(None, 0.0, false);
//! let matrices = figure.skin_matrices(&bind);
//! let obj = sf2_assets::obj::write_figure(&figure, &matrices, sf2_assets::obj::Mode::Bind, "bind");
//! println!("{}", &obj[..obj.len().min(200)]);
//! # Ok(())
//! # }
//! ```
//!
//! # What is measured and what is open
//!
//! `SF2\docs\spec\SF2-ASSETS.md` carries one entry per rule with its source. In short: the
//! container, the name hash, the mesh/geometry/skeleton/skin/joint/locator layouts, the clip
//! layout and the sampling cubic, and the `.ams` shape are confirmed against the Gold
//! executable's own readers (`src:` addresses in each module) **and** close byte for byte over the
//! whole retail corpus. The meaning of a few preserved fields is open and marked as such where it
//! appears (the 48-byte mesh-file tail, the skeleton's trailing matrix, the joint-map groups, the
//! locator transform's order, the clip's three setup words, the material texture suffix).
//!
//! # Two containers, one set of classes
//!
//! 30 of the 3,532 retail `.drs` files use `srrd` ([`srrd::Srrd`]), a flat run of tagged chunks
//! instead of a node table. The class payloads inside are the same, with the plain-count mesh form
//! and no 48-byte tails, so [`figure::Figure::from_srrd`] reads those figures too.

pub mod ams;
pub mod assemble;
pub mod classes;
pub mod crc;
pub mod crossfade;
pub mod cursor;
pub mod draw;
pub mod drs;
pub mod error;
pub mod figure;
pub mod math;
pub mod mesh;
pub mod obj;
pub mod ska;
pub mod skeleton;
pub mod spt;
pub mod srrd;
pub mod tak;
pub mod treeatlas;
pub mod visjob;

pub use ams::{pick_variant, AnimSet, Chosen, Select};
pub use assemble::{Assembly, EffectRef, PartRef, ResolvedPart, UnitParts};
pub use classes::{Geometry, JointMap, Locator, LocatorList, Skin, SkinVertex};
pub use crossfade::Crossfade;
pub use draw::{ModelData, ModelMaterial, ModelSkin, SubModel};
pub use drs::{Drs, Node, Payload};
pub use error::{Error, Result};
pub use figure::{Figure, Pose};
pub use mesh::{Bounds, Material, Mesh, MeshFile, Stream, Texture};
pub use ska::{blend, Clip, ClipBinding, LocalPose, Track};
pub use skeleton::{Bone, Skeleton};
pub use spt::Spt;
pub use srrd::Srrd;
pub use treeatlas::{Atlas, AtlasError, AtlasModel, Names, TreeFiles};

/// The names the engine gives the `.drs` classes, for reports and for the path lookups
/// `src: 0x008F7EB0 [decomp]` performs.
pub const CLASS_NAMES: [&str; 7] = [
    "CDspMeshFile",
    "CGeoMesh",
    "CSkSkeleton",
    "CSkSkinInfo",
    "CDspJointMap",
    "CGdLocatorList",
    "CGeoOBBTree",
];

/// Classify a `.spt` or `.dft`, so a caller can say what it is.
///
/// * `.spt` — a SpeedTreeRT tree parameter file (`__IdvSpt_02_` header, Bezier branch curves). The
///   tree's geometry is generated at run time from these parameters, so there is no mesh to read
///   (`SF2-PLAN-REVIEW.md` E5; 509 files in the Gold PAKs). [`spt::Spt`] reads its text chunks, its
///   picture names and its dimension header; the generator parameters inside the curve chunks stay
///   open.
/// * `.dft` — a bitmap font used by the UI (15 files in the Gold PAKs). Out of scope here.
#[must_use]
pub fn classify_out_of_scope(extension: &str) -> Option<&'static str> {
    match extension.to_ascii_lowercase().as_str() {
        "spt" => Some("SpeedTreeRT tree parameters (geometry generated at run time)"),
        "dft" => Some("UI bitmap font"),
        _ => None,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_class_names_hash_to_their_words() {
        assert_eq!(crc::class_id(CLASS_NAMES[0]), 0x8EBA_438C);
    }

    #[test]
    fn out_of_scope_formats_are_named() {
        assert!(classify_out_of_scope("spt").is_some());
        assert!(classify_out_of_scope("DFT").is_some());
        assert_eq!(classify_out_of_scope("drs"), None);
    }
}
