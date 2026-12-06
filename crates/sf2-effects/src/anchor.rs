// SPDX-License-Identifier: GPL-3.0-or-later
//! Where an element hangs: the engine's 29 attachment points, and how a name finds a bone.
//!
//! An effect's [`Link`](crate::Link) names its place in two ways, and the shipped files use both
//! (`SF2-EFFECTS.md`, SF2-FX-ANCHOR):
//!
//! * an **attachment point**, one of 29 names the executable keeps in a `.rdata` table
//!   (`HealthBar`, `LeftHand`, `RightHand`, `Shield`, `Head`, …, `SpellHit`, `SpellCastHand_L`, …);
//! * a **skeleton bone name** verbatim (`Fig_spine_5_tskel_a`), which the figure's skeleton resolves
//!   directly.
//!
//! The name → index function is `src: 0x00777A50 [decomp]`: it walks the 29 pointers at
//! `0x00CAB808`–`0x00CAB878` in order, compares each byte against the caller's `std::string`, and
//! returns the index or `0xFFFFFFFF` for a name it does not know. The `.ams` animation-set reader
//! `src: 0x00779D30 [decomp]` runs every `<slot name="…">` through it and **drops** the slot when the
//! name is unknown — which is why `SpellResolve`, a name five `.ams` files write, never reaches a
//! figure.
//!
//! The `.ams` then binds the slot to a bone: `<slot name="RightHand"><link bone="Fig_palm_r_tskel_a"
//! /></slot>`, with `xOffset`/`yOffset`/`zOffset`. That is the only shipped mapping from an
//! attachment point to a position, because the 100 effects' `setupfilename` setups are editor files
//! that do not ship (measured: none of the names is a path in any install).
//!
//! **Open**: the effect-side consumer that turns an attachment point into the figure's bone. The
//! name→index function has exactly one caller in the image (the `.ams` reader), so the effect path
//! must go through the figure's own attachment table; which of the two — index or name — it keys on
//! is not established. This module therefore resolves by *name* (through the `.ams` slot of the same
//! name), which is the mapping the data supports, and reports every case it cannot answer instead of
//! guessing.
//!
//! # The 29 attachment points
//!
//! The order below is the engine's; the index is the position in its table (`src: 0x00777A50
//! [decomp]`, read out of the image's `.rdata`).

/// The engine's attachment-point names, in its own index order (`src: 0x00777A50 [decomp]`).
///
/// Note `Head` (4) and `A_Head` (20) are two different points, and the two names with a trailing
/// bone name (`SpellHitFeet`, `SpellHitAll`) are their own points.
pub const ATTACHMENT_NAMES: [&str; 29] = [
    "HealthBar",
    "LeftHand",
    "RightHand",
    "Shield",
    "Head",
    "LeftShoulder",
    "RightShoulder",
    "Pelvis",
    "UpperArmLeft",
    "UpperArmRight",
    "LowerArmLeft",
    "LowerArmRight",
    "HipLeft",
    "HipRight",
    "KneeLeft",
    "KneeRight",
    "SpellHit",
    "SpellHitAll",
    "SpellCast",
    "Chest",
    "A_Head",
    "Special_1",
    "Special_2",
    "Special_3",
    "SpellCastHand_R",
    "SpellCastHand_L",
    "SpellCastEye_R",
    "SpellCastEye_L",
    "SpellHitFeet",
];

/// The index of an attachment point, compared byte for byte like the engine's lookup.
#[must_use]
pub fn attachment_index(name: &str) -> Option<usize> {
    ATTACHMENT_NAMES.iter().position(|known| *known == name)
}

/// One `<slot>` of a figure's `.ams`: its name and the bone it links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotRef<'a> {
    /// The slot name as the `.ams` writes it (`SpellHit`, `RightHand`, …).
    pub name: &'a str,
    /// The `bone` of the slot's `<link>`, `None` when the tag omits it, `Some("none")` when the file
    /// says so — the engine's parser keeps the string, so both mean "no bone".
    pub bone: Option<&'a str>,
}

/// What a figure can anchor to: its `.ams` slots and its skeleton's bone names.
#[derive(Debug, Clone, Copy, Default)]
pub struct FigureRef<'a> {
    /// The `.ams` attachment slots, in file order.
    pub slots: &'a [SlotRef<'a>],
    /// Every bone name of the figure's skeleton.
    pub bones: &'a [&'a str],
}

impl<'a> FigureRef<'a> {
    /// A slot by name.
    #[must_use]
    pub fn slot(&self, name: &str) -> Option<SlotRef<'a>> {
        self.slots.iter().copied().find(|slot| slot.name == name)
    }

    /// Whether the skeleton has a bone of that name.
    #[must_use]
    pub fn has_bone(&self, name: &str) -> bool {
        self.bones.contains(&name)
    }
}

/// What an element's slot resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor<'a> {
    /// The slot is empty: the element sits in its parent's own frame.
    Parent,
    /// The name is a skeleton bone.
    Bone(&'a str),
    /// The name is an attachment point, and the figure's `.ams` binds it to this bone.
    Slot { slot: &'a str, bone: &'a str },
}

/// The full answer, including the cases that yield no position; the corpus test reports these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution<'a> {
    /// An anchor exists.
    Anchored(Anchor<'a>),
    /// The figure's `.ams` has no slot of that name, and no bone carries it either.
    Unknown,
    /// The `.ams` slot exists but names no bone (`bone="none"` or the attribute is absent).
    SlotWithoutBone(&'a str),
    /// The `.ams` slot names a bone the skeleton does not have.
    SlotBoneMissing { slot: &'a str, bone: &'a str },
}

impl<'a> Resolution<'a> {
    /// The anchor, when there is one.
    #[must_use]
    pub fn anchor(self) -> Option<Anchor<'a>> {
        match self {
            Self::Anchored(anchor) => Some(anchor),
            _ => None,
        }
    }
}

/// Resolve an element's `slot` against one figure, in the engine's order of precedence.
///
/// 1. an empty slot is the parent's frame;
/// 2. a skeleton bone of that exact name wins (this is how `Fig_spine_5_tskel_a` and the props'
///    `flag_top_1`/`tail_tip` resolve);
/// 3. otherwise the figure's `.ams` slot of that name decides, through the bone it links to;
/// 4. otherwise there is no position.
#[must_use]
pub fn resolve_anchor<'a>(slot: &'a str, figure: &FigureRef<'a>) -> Resolution<'a> {
    if slot.is_empty() {
        return Resolution::Anchored(Anchor::Parent);
    }
    if figure.has_bone(slot) {
        return Resolution::Anchored(Anchor::Bone(slot));
    }
    let Some(named) = figure.slot(slot) else {
        return Resolution::Unknown;
    };
    match named.bone {
        None | Some("none" | "") => Resolution::SlotWithoutBone(named.name),
        Some(bone) if figure.has_bone(bone) => Resolution::Anchored(Anchor::Slot {
            slot: named.name,
            bone,
        }),
        Some(bone) => Resolution::SlotBoneMissing {
            slot: named.name,
            bone,
        },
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

    fn figure<'a>(slots: &'a [SlotRef<'a>], bones: &'a [&'a str]) -> FigureRef<'a> {
        FigureRef { slots, bones }
    }

    #[test]
    fn the_attachment_table_keeps_the_engine_order() {
        assert_eq!(ATTACHMENT_NAMES.len(), 29);
        assert_eq!(attachment_index("HealthBar"), Some(0));
        assert_eq!(attachment_index("Head"), Some(4));
        assert_eq!(attachment_index("SpellHit"), Some(16));
        assert_eq!(attachment_index("A_Head"), Some(20));
        assert_eq!(attachment_index("SpellHitFeet"), Some(28));
        // `SpellResolve` is written by five `.ams` files and is not an attachment point;
        // `flag_top_1` is a bone, not a slot.
        assert_eq!(attachment_index("SpellResolve"), None);
        assert_eq!(attachment_index("flag_top_1"), None);
        // The lookup is byte for byte: no trimming, no case folding.
        assert_eq!(attachment_index(" spellhit"), None);
        assert_eq!(attachment_index("SpellHit "), None);
    }

    #[test]
    fn a_bone_wins_over_a_slot_of_the_same_name() {
        let slots = [SlotRef {
            name: "SpellHit",
            bone: Some("Fig_other"),
        }];
        let bones = ["SpellHit", "Fig_other"];
        assert_eq!(
            resolve_anchor("SpellHit", &figure(&slots, &bones)),
            Resolution::Anchored(Anchor::Bone("SpellHit"))
        );
    }

    #[test]
    fn a_slot_resolves_through_the_bone_its_ams_links() {
        let slots = [SlotRef {
            name: "SpellCastHand_L",
            bone: Some("Fig_palm_l_tskel_a"),
        }];
        let bones = ["Fig_palm_l_tskel_a"];
        assert_eq!(
            resolve_anchor("SpellCastHand_L", &figure(&slots, &bones)),
            Resolution::Anchored(Anchor::Slot {
                slot: "SpellCastHand_L",
                bone: "Fig_palm_l_tskel_a"
            })
        );
    }

    #[test]
    fn the_three_ways_a_slot_can_fail_are_told_apart() {
        let slots = [
            SlotRef {
                name: "Shield",
                bone: Some("none"),
            },
            SlotRef {
                name: "Chest",
                bone: Some("Fig_gone"),
            },
            SlotRef {
                name: "Head",
                bone: None,
            },
        ];
        let bones = ["Fig_spine_1"];
        let fig = figure(&slots, &bones);
        assert_eq!(
            resolve_anchor("Shield", &fig),
            Resolution::SlotWithoutBone("Shield")
        );
        assert_eq!(
            resolve_anchor("Chest", &fig),
            Resolution::SlotBoneMissing {
                slot: "Chest",
                bone: "Fig_gone"
            }
        );
        assert_eq!(
            resolve_anchor("Head", &fig),
            Resolution::SlotWithoutBone("Head")
        );
        assert_eq!(resolve_anchor("SpellHit", &fig), Resolution::Unknown);
        assert_eq!(resolve_anchor("", &fig).anchor(), Some(Anchor::Parent));
    }

    #[test]
    fn an_unresolved_slot_has_no_anchor() {
        let bones = ["Fig_head_tskel_a"];
        let fig = figure(&[], &bones);
        assert_eq!(resolve_anchor("SpellHit", &fig).anchor(), None);
        assert_eq!(
            resolve_anchor("Fig_head_tskel_a", &fig).anchor(),
            Some(Anchor::Bone("Fig_head_tskel_a"))
        );
    }
}
