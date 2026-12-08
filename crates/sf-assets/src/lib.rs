// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-assets — the asset layer: meshes, animation, figure templates (WP-05).
//!
//! Layer 2 of the workspace (`docs/ARCHITECTURE.md` §2): this crate reads `sf-io` and
//! `sf-core` and nothing above it. It owns the **decoders** for every original asset family
//! and their validation; conversion to open formats is a separate obligation
//! (`crates/sf-convert`, `docs/FORMATS.md` §13).
//!
//! # What is here now
//!
//! * [`msb`] — the mesh reader and writer, and [`census()`] — the whole-corpus measurement that
//!   turned `docs/FORMATS.md` §8 from an imported `[RW]` fact into a **rust-reverified** one.
//! * The **animation and skeleton family** (`docs/FORMATS.md` §9): [`bob`] for the binary
//!   local-pose tracks, [`bor`] for the named reference skeleton, [`bsi`] for the local bone
//!   palette sidecar and its pairing with `skinning\*.msb`, and [`msh`] for the Krass text mesh.
//! * [`des`] — the **one** DES-family text reader the three text formats of the family share
//!   (`.bor`, `.msh`, `.des`), with the Windows-1252 codec they are all written in.
//! * [`texture`] — the texture **name** convention: the `_l<level>` mip suffix a material stem
//!   frequently needs, since the shipped file for a stem is often a level of it rather than the
//!   full size (`docs/FORMATS.md` §10). Names only; the decoders are `sf-image`.
//!
//! # The two invariants this crate lives by
//!
//! 1. **Preservation.** Unknown bytes survive a read and a write. The 206-byte MSB material
//!    block is the working example: its tag, its texture-name buffer, its tiling factor and its
//!    submesh bounds are decoded fields, and **every byte** is carried and re-emitted, so the
//!    parts with no established meaning (`+0x04`, `+0x08..+0x0E`, the second half of the block)
//!    round-trip untouched. The text family is the other half of the same rule: every line the
//!    grammar does not type keeps its verbatim source.
//! 2. **No panics.** Original data is untrusted input (`AGENTS.md`, rule "No panics on input"): every count is bounded
//!    before an allocation, every read is fallible, and every parser ships with a fuzz target
//!    the day it lands.
//!
//! # Out of scope
//!
//! Rendering, the GPU upload, skinning evaluation against a `.bor` skeleton and the glTF export
//! belong to `sf-render`, `sf-game` and `sf-convert`. This crate produces data, not pictures.

pub mod bc_encode;
pub mod bob;
pub mod bor;
pub mod bsi;
pub mod census;
pub mod curated_textures;
pub mod des;
pub mod figureclip;
pub mod gamedata;
pub mod gltf;
pub mod modelimport;
pub mod msb;
pub mod msh;
pub mod paknames;
pub mod sceneclip;
pub mod skeleton;
pub mod texture;

pub use bob::{
    BobBinding, BobDocument, BobKey, BobTrack, BorPairing, BOB_DESCRIPTOR_SIZE, BOB_END_TIME_SIZE,
    BOB_HEADER_SIZE, BOB_HEADER_WEIGHT, BOB_RECORD_HEADER_SIZE, BOB_RECORD_TAG, BOB_RESERVED,
    BOB_VERSION, POSITION_FIRST_KEY_SIZE, POSITION_KEY_SIZE, ROTATION_FIRST_KEY_SIZE,
    ROTATION_KEY_SIZE,
};
pub use bor::{
    BoneParent, BorBone, BorDocument, BorForest, BorReferencePose, BorVertexBinding, ANIM_DATA,
    KEY_BONE_COUNT, KEY_SKINNED_VERTEX_COUNT, NO_PARENT,
};
pub use bsi::{
    BsiDocument, BsiRecord, SkinPair, SkinPairing, BSI_HEADER_SIZE, BSI_RECORD_HEADER_SIZE,
    BSI_WORD_SIZE, MAX_BONES,
};
pub use census::{
    animation_census, bone_palette_census, census, census_file, ids_are_rig_bones, model_census,
    skeleton_summaries, AnimationCensus, BonePalettePair, FigureClipCensus, ModelBindingRow,
    ModelCensus, MsbCensus, MsbFileCensus, SceneClipRow,
};
pub use des::{decode_cp1252, encode_cp1252, DesBlock, DesDocument, DesItem, DesRecord, COMMENT};
pub use figureclip::{
    absent_evidence, bind_figure_clip, count_rigs, count_skeletons, figure_rig_census, figure_stem,
    mixed_rig_classes, ordinal_agreement, same_rig, AbsentEvidence, FigureBinder, FigureClipRow,
    FigureRigCensus, FigureVerdict, RigChange,
};
pub use gamedata::{
    archive_first, ArchiveSource, FileSource, GamedataDir, LooseFolder, Sources, ARCHIVE_ENV,
    ARCHIVE_NAME, GAMEDATA_ENV, SHARD_HINT,
};
pub use gltf::{
    read_glb, write_glb, HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex, HD_GENERATOR, HD_MAX_BONES,
    HD_SCHEMA,
};
pub use modelimport::{
    material_block, read_model, skeleton_bone_names, texture_stem, to_msb, ImportModel,
    ImportSubMesh, ImportVertex, Mat4, Written, MAX_NODE_DEPTH, MAX_SUBMESHES,
};
pub use msb::{
    material_bounds_from_block, material_name_from_block, material_texture_name_from_block,
    material_tiling_u_from_block, MeshAudit, MeshTriangle, MeshVertex, MsbDocument, SubMesh,
    BBOX_TRAILER_SIZE, FILE_HEADER_SIZE, MATERIAL_BLOCK_SIZE, MATERIAL_BOUNDS_OFFSET,
    MATERIAL_NAME_MIN_RUN, MATERIAL_TEXTURE_NAME_MAX, MATERIAL_TEXTURE_NAME_OFFSET,
    MATERIAL_TEXTURE_NAME_SIZE, MATERIAL_TILING_U_OFFSET, MATERIAL_VEC_MATERIAL_SIZE,
    MAX_AUDIT_ERRORS, MAX_VERTICES, SUBMESH_HEADER_SIZE, SUBMESH_TAG, TRIANGLE_SIZE, VERTEX_SIZE,
};
pub use msh::{
    MshAudit, MshBounds, MshDocument, MshMaterial, MshPolygon, MshSectionCensus, MshTextureMap,
    MshVertex, SECTION_MATERIAL, SECTION_POLYGON, SECTION_VERTEX,
};
pub use paknames::{pak_animation_names, pak_files, PakAnimationNames, MAX_NAME_TABLE_BYTES};
pub use sceneclip::{
    attachment_merges, diagnose, figure_clip_naming, stem_names, FigureClipNaming, OwnershipRun,
    PoseClasses, RestPose, SceneClipDiagnosis, SceneClipMember, SkeletonSummary, TrackOwner,
    POSE_TOLERANCE,
};
pub use skeleton::{
    agreement_at, best_alignment, order_conflicts, same_skeleton, witness_track_order, Alignment,
    TrackOrder, MARKER_BONES, MAX_ALIGNMENT_SHIFT,
};
pub use texture::{
    mip_level_dimension, mip_level_of_stem, stem_with_mip_level, MAX_TEXTURE_MIP_LEVEL,
    MAX_TEXTURE_MIP_LEVEL_DIGITS, MIN_TEXTURE_MIP_LEVEL,
};
