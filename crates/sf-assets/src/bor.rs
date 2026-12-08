// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.bor` reader — a **named reference skeleton** in the DES-family text container
//! (`docs/FORMATS.md` §9). It is the skeleton half of the animation family: names, hierarchy and
//! one reference pose, no animation samples.
//!
//! ```text
//! // DES file 'Y:\Phenomic\Gebäude\Orc\krassexport\foodstore\building_orc_foodstore_box.bor'.
//! // Do not modify.
//! // Massive Bone Reference Frame Exporter, v1.0
//! [AnimData]
//! {
//!     NOB  = 7                 -- bones
//!     NOSV = 291               -- skinned vertices
//!     [B0] { N = "Object01"  Id = 0  F = -1
//!         [SV0] { T = 0.000000
//!                 P   = x, y, z          -- reference position
//!                 Rre = r                -- rotation, real part
//!                 Rim = x, y, z          -- rotation, imaginary part
//!                 [V0] { I = 0  P = x, y, z  W = 1.000000 }   -- a bound vertex
//!         }
//!     }
//! }
//! ```
//!
//! # What this reader measures, and what the knowledge base already knew
//!
//! The `[RW]` facts are reproduced exactly by this reader's own census (denominator: the 1,044
//! `.bor` files of `%SPELLFORCE_CORPUS%\animation`):
//!
//! | measurement | this reader | `docs/FORMATS.md` §9 (`[RW]`) |
//! |---|---:|---:|
//! | files that parse and re-encode byte-exactly | 1,044 / 1,044 | 1,044 |
//! | `[SV<n>]` records | 61,017 | 61,017, all `T = 0` |
//! | distinct `T` values | exactly one: `0.000000` | all `T = 0` |
//! | bones (`NOB`) | 61,017 | (same total, one per record) |
//! | `[V<n>]` vertex bindings | 939,006 | (not stated separately) |
//!
//! `NOSV` totals 119,370 over the corpus and is **not** the record count — the knowledge base's
//! warning (`NOSV` is neither the sample count nor the vertex-binding count) is reproduced: there
//! are 61,017 records and 939,006 bindings, so `NOSV` is a third quantity. Its meaning stays
//! **unknown** and it is carried verbatim.
//!
//! # Two things this reader does not do
//!
//! * **It does not assign a time unit.** `T` is `0.000000` in every record, so the corpus cannot
//!   settle the unit (`[RW]` leaves it `unknown`); the field is preserved as written.
//! * **It does not pair with `.bob` by identity.** See [`crate::bob::BorPairing`].

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};

use crate::bsi::MAX_BONES;
use crate::des::{DesBlock, DesDocument};

/// The block that carries the whole skeleton.
pub const ANIM_DATA: &str = "AnimData";
/// The record that counts the bones.
pub const KEY_BONE_COUNT: &str = "NOB";
/// The record whose meaning is unknown (the knowledge base's `NOSV` warning).
pub const KEY_SKINNED_VERTEX_COUNT: &str = "NOSV";

/// A parsed `.bor` file.
#[derive(Clone, Debug, PartialEq)]
pub struct BorDocument {
    /// The DES text tree, verbatim. Every accessor here is a typed view over it.
    pub des: DesDocument,
}

impl BorDocument {
    /// Parse a `.bor` image. Failures name the line (via [`DesDocument::parse`]) or the record.
    pub fn parse(bytes: &[u8]) -> R<BorDocument> {
        let des = DesDocument::parse(bytes)?;
        let doc = Self { des };
        // A skeleton that is not `[AnimData]`-shaped is refused: the section is the entry point
        // every reader of this format uses.
        if doc.des.root.child(ANIM_DATA).is_none() {
            let names: Vec<String> = doc.des.root.children().map(|b| b.name.clone()).collect();
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "bor has no [{ANIM_DATA}] section; top-level sections were [{}]",
                names.join(", ")
            )));
        }
        Ok(doc)
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<BorDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// Re-encode the document. Byte-stable — the DES reader preserves every line.
    pub fn write(&self) -> Vec<u8> {
        self.des.write()
    }

    /// The `[AnimData]` block.
    pub fn anim_data(&self) -> Option<&DesBlock> {
        self.des.root.child(ANIM_DATA)
    }

    /// `NOB`, the bone count as the file states it.
    pub fn bone_count(&self) -> Option<u32> {
        self.anim_data()?.record(KEY_BONE_COUNT)?.as_u32()
    }

    /// `NOSV`. Carried because its meaning is unknown; do not treat it as a record count.
    pub fn skinned_vertex_count(&self) -> Option<u32> {
        self.anim_data()?.record(KEY_SKINNED_VERTEX_COUNT)?.as_u32()
    }

    /// The `[B<n>]` blocks, in file order.
    pub fn bone_blocks(&self) -> impl Iterator<Item = &DesBlock> {
        self.anim_data().into_iter().flat_map(|b| b.children())
    }

    /// The typed bones, in file order. A bone whose records do not read is skipped rather than
    /// guessed at; [`BorDocument::audit`] names it.
    pub fn bones(&self) -> Vec<BorBone> {
        self.bone_blocks().filter_map(BorBone::read).collect()
    }

    /// The skeleton as a **forest**: the parent links validated, the roots named, and every bone
    /// reachable from exactly one of them. A file whose links do not close is refused with the
    /// offending bones named — see [`BorForest`].
    pub fn forest(&self) -> Result<BorForest, Vec<String>> {
        BorForest::build(&self.bones())
    }

    /// The bone names, in file order — Windows-1252 source bytes, exactly as the exporter wrote
    /// them.
    pub fn bone_names(&self) -> Vec<String> {
        self.bone_blocks()
            .filter_map(|b| b.record("N"))
            .filter_map(|r| r.as_quoted())
            .map(str::to_string)
            .collect()
    }

    /// The number of `[SV<n>]` reference-pose records across every bone.
    pub fn record_count(&self) -> usize {
        self.bone_blocks()
            .map(|b| b.children().filter(|c| c.name.starts_with("SV")).count())
            .sum()
    }

    /// The number of `[V<n>]` vertex bindings across every reference-pose record.
    pub fn vertex_binding_count(&self) -> usize {
        self.anim_data()
            .map(|root| count_named(root, "V"))
            .unwrap_or(0)
    }

    /// The hard invariants, as messages. An empty `Vec` means [`BorDocument::validate`] passes.
    pub fn audit(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let bones = self.bones();
        if let Some(stated) = self.bone_count() {
            if stated as usize != bones.len() {
                errors.push(format!(
                    "NOB states {stated} bones but {n} [B<n>] sections parsed",
                    n = bones.len()
                ));
            }
        } else {
            errors.push(format!("[{ANIM_DATA}] has no {KEY_BONE_COUNT} record"));
        }
        if bones.len() > MAX_BONES {
            errors.push(format!(
                "{} bones exceeds the {MAX_BONES} the engine allows for animated mesh \
                 computation",
                bones.len()
            ));
        }
        // The forest closure: every `F` in range, no cycle, every bone reached from a root. The
        // corpus has 1,017 files with more than one root, so "one tree" is not the invariant -
        // "each bone in exactly one tree" is.
        if let Err(forest_errors) = BorForest::build(&bones) {
            errors.extend(forest_errors);
        }
        // `Id` equals the file-order index in every bone of the corpus. That is what makes the
        // ordinal `.bob` track -> `.bor` bone binding meaningful at all (`crate::bob::BobBinding`).
        for (n, bone) in bones.iter().enumerate() {
            match bone.id {
                Some(id) if id as usize != n => errors.push(format!(
                    "bone {n} ('{}'): Id is {id}, not its file-order index {n}",
                    bone.name
                )),
                Some(_) => {}
                None => errors.push(format!("bone {n} ('{}') has no Id record", bone.name)),
            }
        }
        for (n, bone) in bones.iter().enumerate() {
            let Some(reference) = &bone.reference else {
                errors.push(format!("bone {n} ('{}') has no [SV0] record", bone.name));
                continue;
            };
            if reference.time != 0.0 {
                errors.push(format!(
                    "bone {n} ('{}'): T is {} but every record of the corpus is 0",
                    bone.name, reference.time
                ));
            }
            if !reference.is_finite() {
                errors.push(format!(
                    "bone {n} ('{}'): a non-finite float in the reference pose",
                    bone.name
                ));
            }
        }
        errors
    }

    /// The hard invariants.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let errors = self.audit();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Count the `[<prefix><n>]` blocks below `root`, at any depth.
fn count_named(root: &DesBlock, prefix: &str) -> usize {
    let mut n = 0usize;
    let mut stack: Vec<&DesBlock> = vec![root];
    while let Some(block) = stack.pop() {
        for child in block.children() {
            if child.name.starts_with(prefix) {
                n = n.saturating_add(1);
            }
            stack.push(child);
        }
    }
    n
}

/// One bone: its name, its `Id` and `F`, its reference pose, and the vertices it binds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorBone {
    /// The `N` record, with the surrounding quotes removed. Source CP1252 bytes.
    pub name: String,
    /// The `Id` record.
    pub id: Option<u32>,
    /// The `F` record as written. Its meaning is **unknown**; it is not named `parent`.
    pub f: Option<i32>,
    /// The reference pose — the only pose a `.bor` carries.
    pub reference: Option<BorReferencePose>,
    /// The vertices this bone binds, in file order.
    pub bindings: Vec<BorVertexBinding>,
}

impl BorBone {
    /// Read one `[B<n>]` block. `None` when the block has no `N` record at all.
    fn read(block: &DesBlock) -> Option<Self> {
        let name = block.record("N")?.as_quoted()?.to_string();
        let mut bindings = Vec::new();
        let mut reference = None;
        for sv in block.children().filter(|c| c.name.starts_with("SV")) {
            if let Some(pose) = BorReferencePose::read(sv) {
                if reference.is_none() {
                    reference = Some(pose);
                }
            }
            for v in sv.children().filter(|c| c.name.starts_with('V')) {
                if let Some(binding) = BorVertexBinding::read(v) {
                    bindings.push(binding);
                }
            }
        }
        Some(Self {
            name,
            id: block.record("Id").and_then(|r| r.as_u32()),
            f: block.record("F").and_then(|r| r.as_i32()),
            reference,
            bindings,
        })
    }

    /// The number of vertices this bone binds.
    pub fn binding_count(&self) -> usize {
        self.bindings.len()
    }
}

/// The `F` value that marks a forest root: the bone has no parent in this file.
pub const NO_PARENT: i32 = -1;

/// One validated parent link. The file's `F` is `-1` for a root and a bone index otherwise;
/// anything else (missing, below `-1`, past the bone count) is refused by [`BorForest::build`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoneParent {
    /// `F = -1`: this bone starts a tree.
    Root,
    /// `F = <index>`: this bone hangs off the bone at that file-order index.
    Bone(usize),
}

/// The skeleton as a **forest** (`docs/FORMATS.md` §9): one parent link per bone, the roots, and
/// the child lists.
///
/// The first-root-only reading is wrong for this corpus: **1,017 of 1,044 `.bor` files have two
/// or more roots** (the histogram is pinned by `tests/animation_corpus.rs`); the trees compose
/// independently and `F` stays a genuine parent link in every one of them. This type is that fact
/// as a checked structure. It refuses, naming the bone: a missing `F`, an `F` outside
/// `{-1} ∪ [0, N)`, a cycle, and a bone no root reaches. A refused skeleton is never half-built.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorForest {
    parents: Vec<Option<usize>>,
    roots: Vec<usize>,
    children: Vec<Vec<usize>>,
}

impl BorForest {
    /// Resolve the bones' `F` records into a forest, or return every link that does not close.
    pub fn build(bones: &[BorBone]) -> Result<BorForest, Vec<String>> {
        let n = bones.len();
        let mut errors = Vec::new();
        let mut parents: Vec<Option<usize>> = Vec::with_capacity(n);
        for (i, bone) in bones.iter().enumerate() {
            let parent = match bone.f {
                Some(NO_PARENT) => None,
                Some(f) if f > NO_PARENT => {
                    let parent = f as usize;
                    if parent >= n {
                        errors.push(format!(
                            "bone {i} ('{}'): F = {f} is outside [0, {n})",
                            bone.name
                        ));
                        None
                    } else {
                        Some(parent)
                    }
                }
                Some(f) => {
                    errors.push(format!(
                        "bone {i} ('{}'): F = {f} is neither {NO_PARENT} nor a bone index",
                        bone.name
                    ));
                    None
                }
                None => {
                    errors.push(format!(
                        "bone {i} ('{}') has no F record, so its place in the forest is unknown",
                        bone.name
                    ));
                    None
                }
            };
            parents.push(parent);
        }

        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (bone, parent) in parents.iter().enumerate() {
            if let Some(list) = parent.and_then(|parent| children.get_mut(parent)) {
                list.push(bone);
            }
        }

        // A cycle leaves no root above it. One walk per bone, with a colour per bone: 1 while it
        // is on the current chain, 2 once it is known to reach a root.
        let mut colour = vec![0u8; n];
        for start in 0..n {
            if colour.get(start).copied().unwrap_or(2) != 0 {
                continue;
            }
            let mut chain = Vec::new();
            let mut node = start;
            loop {
                match colour.get(node).copied() {
                    Some(0) => {}
                    Some(1) => {
                        let name = bones.get(start).map(|b| b.name.as_str()).unwrap_or("?");
                        errors.push(format!(
                            "bone {start} ('{name}'): the F links form a cycle through bone {node}"
                        ));
                        break;
                    }
                    _ => break,
                }
                if let Some(slot) = colour.get_mut(node) {
                    *slot = 1;
                }
                chain.push(node);
                match parents.get(node).copied().flatten() {
                    Some(parent) => node = parent,
                    None => break,
                }
            }
            for bone in chain {
                if let Some(slot) = colour.get_mut(bone) {
                    *slot = 2;
                }
            }
        }

        let roots: Vec<usize> = (0..n)
            .filter(|i| parents.get(*i).copied().flatten().is_none())
            .collect();
        // Reachability from the roots over the child lists: with a cycle fixed above this is the
        // closure that says "every bone belongs to exactly one tree".
        let mut reached = vec![false; n];
        let mut stack = roots.clone();
        while let Some(bone) = stack.pop() {
            let Some(slot) = reached.get_mut(bone) else {
                continue;
            };
            if *slot {
                continue;
            }
            *slot = true;
            if let Some(list) = children.get(bone) {
                stack.extend(list.iter().copied());
            }
        }
        if let Some(bone) = (0..n).find(|i| reached.get(*i).copied() != Some(true)) {
            let name = bones.get(bone).map(|b| b.name.as_str()).unwrap_or("?");
            errors.push(format!(
                "bone {bone} ('{name}') is not reachable from any root"
            ));
        }

        if errors.is_empty() {
            Ok(BorForest {
                parents,
                roots,
                children,
            })
        } else {
            Err(errors)
        }
    }

    /// The bone count, equal to the parent and child table lengths.
    pub fn bone_count(&self) -> usize {
        self.parents.len()
    }

    /// The roots, in file order.
    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    /// How many trees the skeleton is made of. One is the common case for a figure; buildings
    /// carry two or more, each composed on its own.
    pub fn root_count(&self) -> usize {
        self.roots.len()
    }

    /// Every parent link, in file order; `None` is a root.
    pub fn parents(&self) -> &[Option<usize>] {
        &self.parents
    }

    /// The validated parent of one bone.
    pub fn parent(&self, bone: usize) -> Option<BoneParent> {
        match self.parents.get(bone)? {
            Some(parent) => Some(BoneParent::Bone(*parent)),
            None => Some(BoneParent::Root),
        }
    }

    /// The children of one bone, in file order; empty for an unknown index.
    pub fn children(&self, bone: usize) -> &[usize] {
        self.children.get(bone).map(Vec::as_slice).unwrap_or(&[])
    }

    /// How many parent links separate `bone` from its root; `None` for an unknown index.
    pub fn depth(&self, bone: usize) -> Option<usize> {
        let mut node = *self.parents.get(bone)?;
        let mut depth = 0usize;
        // `build` has already excluded cycles and out-of-range links, so this terminates.
        while let Some(parent) = node {
            depth = depth.saturating_add(1);
            node = self.parents.get(parent).copied().flatten();
        }
        Some(depth)
    }

    /// Every bone in depth-first order, one tree after another, roots in file order.
    pub fn preorder(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.parents.len());
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(bone) = stack.pop() {
            order.push(bone);
            if let Some(children) = self.children.get(bone) {
                stack.extend(children.iter().rev().copied());
            }
        }
        order
    }
}

/// One `[SV<n>]` record: the reference pose of a bone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorReferencePose {
    /// The `T` record. `0.000000` in every record of the corpus; the unit is unknown.
    pub time: f32,
    /// The `P` record — the reference position.
    pub position: [f32; 3],
    /// The `Rre` record — the rotation's real part.
    pub rotation_real: f32,
    /// The `Rim` record — the rotation's imaginary part.
    pub rotation_imaginary: [f32; 3],
}

impl BorReferencePose {
    /// The rotation as a quaternion in `(x, y, z, w)` order — a *convenience* view, not a stored
    /// field: the file writes the real part separately from the imaginary triple.
    pub fn quaternion(&self) -> [f32; 4] {
        let [x, y, z] = self.rotation_imaginary;
        [x, y, z, self.rotation_real]
    }

    fn read(block: &DesBlock) -> Option<Self> {
        Some(Self {
            time: block.record("T")?.as_f32()?,
            position: vec3(block.record("P")?)?,
            rotation_real: block.record("Rre")?.as_f32()?,
            rotation_imaginary: vec3(block.record("Rim")?)?,
        })
    }

    /// Every float finite.
    pub fn is_finite(&self) -> bool {
        self.time.is_finite()
            && self.position.iter().all(|v| v.is_finite())
            && self.rotation_real.is_finite()
            && self.rotation_imaginary.iter().all(|v| v.is_finite())
    }
}

/// One `[V<n>]` record: a vertex bound to the bone that owns it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorVertexBinding {
    /// The `I` record.
    pub index: u32,
    /// The `P` record.
    pub position: [f32; 3],
    /// The `W` record.
    pub weight: f32,
}

impl BorVertexBinding {
    fn read(block: &DesBlock) -> Option<Self> {
        Some(Self {
            index: block.record("I")?.as_u32()?,
            position: vec3(block.record("P")?)?,
            weight: block.record("W")?.as_f32()?,
        })
    }
}

/// Read a `P`-style record as three finite floats.
fn vec3(record: &crate::des::DesRecord) -> Option<[f32; 3]> {
    let list = record.as_f32_list()?;
    if list.len() != 3 {
        return None;
    }
    let mut out = [0f32; 3];
    for (dst, src) in out.iter_mut().zip(list) {
        *dst = src;
    }
    Some(out)
}
