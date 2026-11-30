// SPDX-License-Identifier: GPL-3.0-or-later
//! The **figure** a clip names, and the **rig files** that carry it.
//!
//! `docs/FORMATS.md` §9 binds a `.bob` to a `.bor` by count and by nothing else: a `.bob`
//! carries no bone name, no bone id and no parent link. Thirty-six `.bob` files share a stem
//! with a `.bor`; the other 1,629 do not, and Wave AF grouped those 1,629 by *how* a figure
//! might name them: 674 whose figure stem names one skeleton of the right size, 6 that two
//! stems name equally, 9 whose size does not match, and **940 that no stem names**.
//!
//! # What the 940 are
//!
//! They are not figures whose rig is missing. A figure's rig is shipped under the **mesh
//! variant's** name, not under the figure's own name: the release carries
//! `figure_animal_bear_black.bor`, `figure_animal_bear_brown.bor` and `figure_animal_bear_ice.bor`
//! — three files, one bear rig — and no `figure_animal_bear.bor` at all. The clip
//! `figure_animal_bear_idle.bob` names the *figure*; the figure's rig is one of those three.
//!
//! So the name relation runs the **other** way from the rule Wave AF used. AF looked for a
//! skeleton whose stem is a *prefix* of the clip's stem (`figure_npc_skeleton` names
//! `figure_npc_skeleton_attack1`). The 940 need the reverse: a skeleton whose stem is
//! *prefixed by* the clip's figure stem (`figure_animal_bear` names
//! `figure_animal_bear_black`).
//!
//! # The rule
//!
//! > **R-RIG (the variant-family binding).** A clip with no same-stem skeleton names a
//! > **figure** — the longest token-boundary prefix of its stem that prefixes at least one
//! > shipped skeleton stem — and that figure's **rig family** is the shipped skeletons whose
//! > stem starts with the figure stem. The clip binds to the family when
//!
//! > 1. the family holds a skeleton whose bone count is the clip's track count, and
//! > 2. the family's best **ordinal agreement** is not beaten by any **other skeleton** of
//! >    that same bone count.
//!
//! > A tie is not a win: it binds only when the tie is against a **pose-identical** file — the
//! > same rig under a second name — because then the rig is identified even though the file
//! > is not. A tie against a *different* skeleton leaves the clip ambiguous, and a loss leaves it
//! > contradicted: the figure's name is then not the rig the clip was cut for.
//!
//! # What "another skeleton" means
//!
//! **The comparison is between skeletons, not between files.** A `.bor` file carries a skeleton
//! *and* a reference pose, and the reference pose belongs to the **mesh**: the muscleman's rig
//! and the human's rig carry the same 61 bone names and different poses, because the muscleman
//! is a re-proportioned human. A file of the figure's own skeleton is therefore **not a rival**,
//! however well or badly it scores — the rest pose it carries is the mesh's, not the skeleton's
//! (see [`crate::skeleton`]).
//!
//! # What the ordinal agreement is
//!
//! Track `i`'s **first key** against bone `i`'s reference pose, at `POSE_TOLERANCE`. This is
//! the same test `tests/bob_order.rs` pins for the 36 same-stem pairs, and the same one
//! Wave AF used for the scene clips. An animated bone's first key is its pose at time zero,
//! not its reference pose, so the score is a *lower* bound on the correspondence, never a
//! proof of it; the comparison against the field is what carries the claim. A clip's track
//! list may also sit a place or two along the rig's bone list (the elf queen's clips do), and
//! the alignment is measured, not assumed — see [`crate::skeleton::best_alignment`].
//!
//! # What the tie-break is
//!
//! A score counts matches; it does not say **which bone** a matching track is. When the
//! family and the field **tie**, the clip's own track order settles it: a clip's *static*
//! tracks carry the rest poses of the mesh it was cut on, so the shipped rig file that
//! reproduces those poses is that mesh's file, and the mesh's bone list **is** the clip's
//! track list. A rival that carries a different bone at a position the clip witnesses is
//! refuted by the clip itself — see [`crate::skeleton::witness_track_order`] and
//! [`crate::skeleton::order_conflicts`].
//!
//! The tie-break fires only on an exact tie, so it is a narrow instrument: over the corpus's
//! 1,629 clips it moves **four** verdicts and no others.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::bob::BobDocument;
use crate::sceneclip::{FigureClipNaming, RestPose, SkeletonSummary, POSE_TOLERANCE};
use crate::skeleton::{
    agreement_at, best_alignment, order_conflicts, same_skeleton, witness_track_order, TrackOrder,
};

/// The figure a clip names.
///
/// The longest **token-boundary** prefix of `clip_stem` that a shipped skeleton names. The
/// clip's stem is `<figure>_<action>`, so the figure ends where the action begins; the
/// skeleton side is a *token* prefix, because a rig file may carry extra tokens the clip's
/// figure does not (`figure_darkelf_worker` is shipped as `figure_darkelf_slave_worker_cold`)
/// or a numbered variant (`figure_npc_giantape1`).
///
/// The figure needs at least two tokens: the corpus spells its names `<namespace>_<name>`
/// (`figure_animal_bear`, `building_elf_sawmill`), and a single token would match any
/// skeleton that shares it.
///
/// `None` when no shipped skeleton names that figure: nothing in the release names it.
pub fn figure_stem(clip_stem: &str, skeleton_stems: &[String]) -> Option<String> {
    let figures = named_figures(skeleton_stems.iter().map(|s| s.as_str()));
    figure_of(clip_stem, &figures)
}

/// The figure names the shipped skeletons name.
///
/// A skeleton `S` names the figures that are a **token** prefix of it — `S` itself
/// (`figure_npc_skeleton`), every token prefix of it (`figure_npc`) and the prefixes that
/// end at a numbered variant (`figure_npc_giantape` for `figure_npc_giantape1`).
fn named_figures<'a, I>(skeletons: I) -> BTreeSet<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut figures = BTreeSet::new();
    for stem in skeletons {
        let bytes = stem.as_bytes();
        for index in 1..bytes.len() {
            let byte = match bytes.get(index) {
                Some(byte) => *byte,
                None => continue,
            };
            if byte != b'_' && !byte.is_ascii_digit() {
                continue;
            }
            let prefix = &stem[..index];
            if prefix.contains('_') {
                figures.insert(prefix.to_string());
            }
        }
        if stem.contains('_') {
            figures.insert(stem.to_string());
        }
    }
    figures
}

/// The longest token-boundary prefix of `clip_stem` that the figures name.
fn figure_of(clip_stem: &str, figures: &BTreeSet<String>) -> Option<String> {
    let bytes = clip_stem.as_bytes();
    for index in (1..bytes.len()).rev() {
        if bytes.get(index) != Some(&b'_') {
            continue;
        }
        let prefix = &clip_stem[..index];
        if !prefix.contains('_') {
            continue;
        }
        if figures.contains(prefix) {
            return Some(prefix.to_string());
        }
    }
    None
}

/// Are the two skeletons the **same rig** — the same bones, in the same order, with the same
/// reference poses (within `POSE_TOLERANCE`)?
///
/// This is what makes a *tie* meaningful: a mesh variant exported from the same rig carries
/// the same poses in the same order, so a clip that ties against it has still identified its
/// rig; a tie against a *different* rig has identified nothing.
pub fn same_rig(a: &SkeletonSummary, b: &SkeletonSummary) -> bool {
    if a.bones != b.bones {
        return false;
    }
    for (left, right) in a.poses.iter().zip(b.poses.iter()) {
        match (left, right) {
            (None, None) => {}
            (Some(left), Some(right)) => {
                if !left.matches(right, POSE_TOLERANCE) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// How many of a clip's tracks reproduce the **ordinal** bone's reference pose.
///
/// The count is a lower bound: an animated bone's first key is its pose at time zero, not
/// its reference pose, so the bones the clip actually moves never score.
pub fn ordinal_agreement(bob: &BobDocument, skeleton: &SkeletonSummary) -> usize {
    let mut score = 0usize;
    for (index, track) in bob.tracks.iter().enumerate() {
        let Some(pose) = RestPose::of_track(track) else {
            continue;
        };
        let Some(bone) = skeleton.poses.get(index) else {
            break;
        };
        let Some(bone) = bone else { continue };
        if pose.matches(bone, POSE_TOLERANCE) {
            score = score.saturating_add(1);
        }
    }
    score
}

/// What the corpus says about a clip that has no same-stem skeleton.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FigureVerdict {
    /// The figure names a rig family and the pose evidence identifies that rig: the family
    /// beats the field, or it ties the field against a pose-identical file.
    Bound,
    /// The figure names a rig family, but a *different* skeleton of the same size explains the
    /// clip just as well: the name is not contradicted, and it is not proven either.
    Ambiguous,
    /// The figure names a rig family, but another skeleton of the same size explains the clip
    /// better: the name and the pose evidence disagree.
    Contradicted,
    /// No shipped skeleton names the clip's figure at all.
    Absent,
}

/// Why a verdict **moved** from the rest-pose signature's verdict to the skeleton's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum RigChange {
    /// The rival was a file of the figure's **own skeleton**: the same bones under another
    /// mesh's name and another mesh's proportions. The rest-pose signature read the mesh's
    /// proportions as a rival rig.
    SameSkeletonRival,
    /// The clip's track list sits away from the rig's bone list, and the shift is what let
    /// the figure's own rig be seen at all.
    ShiftedAlignment,
    /// The rest-pose signature settled the tie: the rival is the same rig under a second
    /// name.
    RestPoseTie,
}

/// What the release offers a clip whose figure names no rig of its size.
///
/// The measurement is the **null**: the best agreement any shipped rig of the clip's track
/// count offers, and the best agreement any shipped rig of any size offers. A clip no rig
/// explains is absent for a measured reason, not because nothing was tried.
#[derive(Clone, Debug, Default, Serialize)]
pub struct AbsentEvidence {
    /// The clip's track count.
    pub tracks: usize,
    /// The bone counts the release ships for the clip's figure.
    pub figure_bone_counts: Vec<usize>,
    /// The best agreement the shipped rigs **of the clip's size** offer.
    pub same_size_score: usize,
    /// The rigs that reach it.
    pub same_size_rigs: Vec<String>,
    /// The best agreement any shipped rig offers, whatever its size.
    pub any_rig_score: usize,
    /// The rigs that reach it.
    pub any_rig: Vec<String>,
}

impl AbsentEvidence {
    /// The statement, worded for a report.
    pub fn summary(&self) -> String {
        format!(
            "{} tracks; the figure's shipped rigs hold {:?} bones; the rigs of the clip's size \
             explain {} of its tracks, and no rig of any size explains more than {}",
            self.tracks, self.figure_bone_counts, self.same_size_score, self.any_rig_score
        )
    }
}

/// Measure what the release offers a clip whose figure names no rig of its size.
///
/// `figure` is the figure the clip's stem names; the rigs of that figure are the ones whose
/// stem starts with it, and their bone counts are what the release ships for it.
pub fn absent_evidence(
    bob: &BobDocument,
    skeletons: &[SkeletonSummary],
    figure: Option<&str>,
) -> AbsentEvidence {
    let tracks = bob.track_count();
    let mut evidence = AbsentEvidence {
        tracks,
        ..AbsentEvidence::default()
    };
    if let Some(figure) = figure {
        let mut counts: Vec<usize> = Vec::new();
        for skeleton in skeletons {
            if skeleton.stem.starts_with(figure) && !counts.contains(&skeleton.bones) {
                counts.push(skeleton.bones);
            }
        }
        counts.sort_unstable();
        evidence.figure_bone_counts = counts;
    }

    let mut same_size: Vec<&SkeletonSummary> = Vec::new();
    let mut same_size_score = 0usize;
    for skeleton in skeletons {
        if skeleton.bones != tracks {
            continue;
        }
        let agreement = agreement_at(bob, skeleton, 0);
        if same_size.is_empty() || agreement > same_size_score {
            same_size_score = agreement;
            same_size.clear();
            same_size.push(skeleton);
        } else if agreement == same_size_score {
            same_size.push(skeleton);
        }
    }
    evidence.same_size_score = same_size_score;
    evidence.same_size_rigs = same_size.iter().map(|s| s.stem.clone()).collect();

    let mut any: Vec<&SkeletonSummary> = Vec::new();
    let mut any_score = 0usize;
    for skeleton in skeletons {
        let agreement = agreement_at(bob, skeleton, 0);
        if any.is_empty() || agreement > any_score {
            any_score = agreement;
            any.clear();
            any.push(skeleton);
        } else if agreement == any_score {
            any.push(skeleton);
        }
    }
    evidence.any_rig_score = any_score;
    evidence.any_rig = any.iter().map(|s| s.stem.clone()).collect();
    evidence
}

/// One clip with no same-stem skeleton, measured.
#[derive(Clone, Debug, Serialize)]
pub struct FigureClipRow {
    /// The clip's stem.
    pub clip: String,
    /// The clip's track count.
    pub tracks: usize,
    /// The figure the clip's stem names.
    pub figure: Option<String>,
    /// The shipped skeleton files that carry the figure's rig and the clip's track count.
    pub family: Vec<String>,
    /// The best ordinal agreement inside the family, over the measured alignment window.
    pub family_score: usize,
    /// The shift the family's best file needs: the clip's track list sits this far along the
    /// rig's bone list.
    pub family_shift: isize,
    /// The best ordinal agreement outside the family, over the **other skeletons** of the same
    /// bone count. `None` when the clip's bone count is unique in the corpus.
    pub outside_score: Option<usize>,
    /// The skeletons that reach `outside_score`.
    pub outside_winners: Vec<String>,
    /// The files that were **not** rivals because they carry the figure's own skeleton: the
    /// same bones under another mesh's name and another mesh's proportions. This is the
    /// population the rest-pose signature used to read as a contradiction.
    pub same_skeleton_rivals: Vec<String>,
    /// The clip's own track order, as the positions its static tracks witness: the track
    /// index and the bone name the mesh's rig carries there.
    pub witnessed_order: Vec<(usize, String)>,
    /// The shipped rigs whose reference poses reproduce the clip's static tracks — the mesh
    /// the clip was cut on.
    pub order_witnesses: Vec<String>,
    /// The rivals whose bone order the clip's own track list refutes: they carry a different
    /// bone at a position the clip witnesses.
    pub order_refuted: Vec<String>,
    /// Whether the verdict was settled by the clip's own track order — the family and the
    /// field tied, and the clip's static tracks say which bone list it follows.
    pub bound_by_track_order: bool,
    /// What the release offers a clip no rig of its size explains.
    pub absent_evidence: Option<AbsentEvidence>,
    /// The verdict.
    pub verdict: FigureVerdict,
    /// The verdict the **rest-pose signature** gave: the rule that compared the figure's rig
    /// against every file of the same size, mesh against mesh.
    pub previous_verdict: FigureVerdict,
    /// The verdict the **skeleton rule** gave on its own — the score comparison, without the
    /// clip's own track order. Kept so that the track order's contribution is measurable.
    pub skeleton_verdict: FigureVerdict,
    /// Why the verdict moved, when it moved.
    pub change: Option<RigChange>,
    /// The rig the family names, when the verdict is [`FigureVerdict::Bound`]: the family
    /// members that reach `family_score` and share one rig.
    pub rig: Option<String>,
    /// Whether the family only **ties** the field, and the tie is against a pose-identical
    /// file — the same rig under a second name. This is the case the rest-pose signature
    /// settles that a plain score comparison cannot.
    pub same_rig_tie: bool,
    /// How the *figure-clip* rule (the rule that looks for a skeleton whose stem is a prefix
    /// of the clip's stem) named this clip. The caller fills it in; the rig binding does not
    /// need it.
    pub naming: Option<FigureClipNaming>,
}

impl FigureClipRow {
    /// The figure's name, when the clip names one.
    pub fn figure(&self) -> Option<&str> {
        self.figure.as_deref()
    }

    /// Is the clip bound to a rig?
    pub fn is_bound(&self) -> bool {
        self.verdict == FigureVerdict::Bound
    }

    /// The measurement, worded for a report.
    pub fn summary(&self) -> String {
        let Some(figure) = self.figure.as_deref() else {
            return format!(
                "{}: no shipped skeleton names this clip's figure",
                self.clip
            );
        };
        let outside = match self.outside_score {
            Some(score) => score.to_string(),
            None => "no other skeleton of this size".to_string(),
        };
        format!(
            "{}: the figure is {figure}, whose rig family holds {} file(s) of {} bones; the \
             family's best ordinal agreement is {} (shift {:+}) against {outside} from the \
             other skeletons",
            self.clip,
            self.family.len(),
            self.tracks,
            self.family_score,
            self.family_shift,
        )
    }
}

/// Binds the clips with no same-stem skeleton to the figures they name.
///
/// The binder holds the shipped skeletons and the figure names they name, so a census over
/// thousands of clips pays for the name index once.
#[derive(Clone, Debug)]
pub struct FigureBinder<'a> {
    /// Every shipped skeleton.
    pub skeletons: &'a [SkeletonSummary],
    /// The figure names the shipped skeletons name.
    figures: BTreeSet<String>,
}

impl<'a> FigureBinder<'a> {
    /// Index the shipped skeletons.
    pub fn new(skeletons: &'a [SkeletonSummary]) -> FigureBinder<'a> {
        let figures = named_figures(skeletons.iter().map(|s| s.stem.as_str()));
        FigureBinder { skeletons, figures }
    }

    /// The figure a clip's stem names.
    pub fn figure(&self, clip_stem: &str) -> Option<String> {
        figure_of(clip_stem, &self.figures)
    }

    /// Bind one clip to the figure it names.
    pub fn bind(&self, clip: &str, bob: &BobDocument) -> FigureClipRow {
        let tracks = bob.track_count();
        let figure = self.figure(clip);

        let Some(figure) = figure.clone() else {
            return FigureClipRow {
                clip: clip.to_string(),
                tracks,
                figure: None,
                family: Vec::new(),
                family_score: 0,
                family_shift: 0,
                outside_score: None,
                outside_winners: Vec::new(),
                same_skeleton_rivals: Vec::new(),
                witnessed_order: Vec::new(),
                order_witnesses: Vec::new(),
                order_refuted: Vec::new(),
                bound_by_track_order: false,
                absent_evidence: Some(absent_evidence(bob, self.skeletons, None)),
                verdict: FigureVerdict::Absent,
                previous_verdict: FigureVerdict::Absent,
                skeleton_verdict: FigureVerdict::Absent,
                change: None,
                rig: None,
                same_rig_tie: false,
                naming: None,
            };
        };

        let family: Vec<&SkeletonSummary> = self
            .skeletons
            .iter()
            .filter(|s| s.stem.starts_with(&figure) && s.bones == tracks)
            .collect();

        // The family's best agreement, and the shift its best file needs. The shift is the
        // clip's own: a clip whose track list opens with the scene's master bone sits one
        // place along every rig's bone list, so the field is measured at the same shift.
        let mut family_score = 0usize;
        let mut family_shift = 0isize;
        let mut family_best: Vec<&SkeletonSummary> = Vec::new();
        for member in &family {
            let alignment = best_alignment(bob, member);
            if family_best.is_empty() || alignment.score > family_score {
                family_score = alignment.score;
                family_shift = alignment.shift;
                family_best = vec![member];
            } else if alignment.score == family_score {
                family_best.push(member);
            }
        }

        // The field: the **other skeletons** of the clip's size. A file of the figure's own
        // skeleton is not a rival — it carries the same bones under another mesh's name and
        // another mesh's proportions, and the rest pose is the mesh's.
        //
        // Two fields are measured in one pass: the **skeleton's** field (the corrected rule)
        // and the **mesh's** field (the rule the rest-pose signature used), so every clip can
        // be told what moved and why.
        let mut outside_score: Option<usize> = None;
        let mut outside_winners: Vec<String> = Vec::new();
        let mut same_skeleton_rivals: Vec<String> = Vec::new();
        let mut mesh_score: Option<usize> = None;
        let mut mesh_winners: Vec<String> = Vec::new();
        for skeleton in self.skeletons {
            if skeleton.bones != tracks {
                continue;
            }
            if family.iter().any(|member| member.stem == skeleton.stem) {
                continue;
            }
            let same_skeleton = family.iter().any(|member| same_skeleton(member, skeleton));
            if same_skeleton {
                same_skeleton_rivals.push(skeleton.stem.clone());
            }
            // The mesh's field: every file of the clip's size, the figure's own skeleton
            // included, compared in file order. This is the field the rest-pose signature
            // measured.
            let mesh = ordinal_agreement(bob, skeleton);
            match mesh_score {
                None => {
                    mesh_score = Some(mesh);
                    mesh_winners = vec![skeleton.stem.clone()];
                }
                Some(best) if mesh > best => {
                    mesh_score = Some(mesh);
                    mesh_winners = vec![skeleton.stem.clone()];
                }
                Some(best) if mesh == best => mesh_winners.push(skeleton.stem.clone()),
                Some(_) => {}
            }
            // The skeleton's field: only a file of *another* skeleton is a rival.
            if same_skeleton {
                continue;
            }
            let score = agreement_at(bob, skeleton, family_shift);
            match outside_score {
                None => {
                    outside_score = Some(score);
                    outside_winners = vec![skeleton.stem.clone()];
                }
                Some(best) if score > best => {
                    outside_score = Some(score);
                    outside_winners = vec![skeleton.stem.clone()];
                }
                Some(best) if score == best => outside_winners.push(skeleton.stem.clone()),
                Some(_) => {}
            }
        }

        // The rest-pose signature's verdict: the family's own best file, in file order,
        // against every file of the clip's size.
        let mesh_family_score = family
            .iter()
            .map(|member| ordinal_agreement(bob, member))
            .max()
            .unwrap_or(0);
        let mesh_family_best: Vec<&SkeletonSummary> = family
            .iter()
            .copied()
            .filter(|member| ordinal_agreement(bob, member) == mesh_family_score)
            .collect();
        let mesh_same_rig_tie = mesh_winners.iter().any(|winner| {
            self.skeletons
                .iter()
                .find(|s| &s.stem == winner)
                .map(|winner| {
                    mesh_family_best
                        .iter()
                        .any(|member| same_rig(member, winner))
                })
                .unwrap_or(false)
        });
        let previous_verdict = if family.is_empty() {
            FigureVerdict::Absent
        } else {
            match mesh_score {
                None => FigureVerdict::Bound,
                Some(mesh) if mesh_family_score > mesh => FigureVerdict::Bound,
                Some(mesh) if mesh_family_score < mesh => FigureVerdict::Contradicted,
                Some(_) => {
                    if mesh_same_rig_tie {
                        FigureVerdict::Bound
                    } else {
                        FigureVerdict::Ambiguous
                    }
                }
            }
        };

        // A tie is only a tie against the *same rig* when the rival carries the same bones
        // in the same order with the same reference poses: then the rig is identified even
        // though the file is not.
        let same_rig_tie = outside_winners.iter().any(|winner| {
            self.skeletons
                .iter()
                .find(|s| &s.stem == winner)
                .map(|winner| family_best.iter().any(|member| same_rig(member, winner)))
                .unwrap_or(false)
        });

        // The clip's own track order. A clip's static tracks carry the rest poses of the mesh
        // it was cut on, so the rig file that reproduces them is that mesh's file, and the
        // mesh's bone list is the clip's track list. That is a measurement of *which* bone
        // each track is — the thing a score cannot say, because a score counts matches and
        // not the bone behind them.
        let order: TrackOrder = witness_track_order(bob, self.skeletons, family_shift);
        let family_conflicts = family_best
            .iter()
            .map(|member| order_conflicts(member, &order))
            .min();
        let outside_conflicts = outside_winners
            .iter()
            .filter_map(|stem| self.skeletons.iter().find(|s| &s.stem == stem))
            .map(|winner| order_conflicts(winner, &order))
            .min();
        // The rivals the clip's own track list refutes: they carry a different bone at a
        // position the clip witnesses.
        let order_refuted: Vec<String> = outside_winners
            .iter()
            .filter(|stem| {
                self.skeletons
                    .iter()
                    .find(|s| &s.stem == *stem)
                    .map(|winner| order_conflicts(winner, &order) > 0)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        let mut bound_by_track_order = false;

        // The verdict the **skeleton rule** gives on its own — the score comparison alone.
        // It is kept so that the track order's contribution is measurable and not a
        // replacement.
        let skeleton_verdict = if family.is_empty() {
            FigureVerdict::Absent
        } else {
            match outside_score {
                None => FigureVerdict::Bound,
                Some(outside) if family_score > outside => FigureVerdict::Bound,
                Some(outside) if family_score < outside => FigureVerdict::Contradicted,
                Some(_) => {
                    if same_rig_tie {
                        FigureVerdict::Bound
                    } else {
                        FigureVerdict::Ambiguous
                    }
                }
            }
        };

        // The clip's own track order settles the tie the score cannot: the family's rig
        // carries the bone the clip witnesses and the rival's does not.
        let verdict = match skeleton_verdict {
            FigureVerdict::Ambiguous => {
                if family_conflicts == Some(0) && outside_conflicts != Some(0) {
                    bound_by_track_order = true;
                    FigureVerdict::Bound
                } else if family_conflicts != Some(0) && outside_conflicts == Some(0) {
                    bound_by_track_order = true;
                    FigureVerdict::Contradicted
                } else {
                    FigureVerdict::Ambiguous
                }
            }
            other => other,
        };

        // Why the verdict moved. The order is the order of the causes: the alignment first
        // (it is what lets the figure's own rig be seen at all), then the skeleton identity
        // (it is what removes the rival), then the rest-pose tie.
        let change = if previous_verdict == verdict {
            None
        } else if family_shift != 0 {
            Some(RigChange::ShiftedAlignment)
        } else if !same_skeleton_rivals.is_empty() {
            Some(RigChange::SameSkeletonRival)
        } else if mesh_same_rig_tie {
            Some(RigChange::RestPoseTie)
        } else {
            None
        };

        // The rig the family names: the family members that reach the best score and share
        // one rig. `None` when they do not — the name is then a family, not a rig.
        let rig = family_best
            .first()
            .map(|first| {
                family_best
                    .iter()
                    .all(|member| same_rig(first, member))
                    .then(|| first.stem.clone())
            })
            .unwrap_or(None);

        FigureClipRow {
            clip: clip.to_string(),
            tracks,
            figure: Some(figure.clone()),
            family: family.iter().map(|s| s.stem.clone()).collect(),
            family_score,
            family_shift,
            outside_score,
            outside_winners,
            same_skeleton_rivals,
            witnessed_order: order.positions.clone(),
            order_witnesses: order.witnesses.clone(),
            order_refuted,
            bound_by_track_order,
            absent_evidence: if family.is_empty() {
                Some(absent_evidence(bob, self.skeletons, Some(&figure)))
            } else {
                None
            },
            verdict,
            previous_verdict,
            skeleton_verdict,
            change,
            rig,
            same_rig_tie,
            naming: None,
        }
    }
}

/// Bind one clip that has no same-stem skeleton to the figure it names.
///
/// `skeletons` is every shipped skeleton. The comparison is against the **best** skeleton of
/// the same bone count outside the figure's family, which is the strict reading: a name that
/// beats one alternative but loses to another is not a win.
pub fn bind_figure_clip(
    clip: &str,
    bob: &BobDocument,
    skeletons: &[SkeletonSummary],
) -> FigureClipRow {
    FigureBinder::new(skeletons).bind(clip, bob)
}

/// The census of the clips that have no same-stem skeleton, measured against the rigs.
#[derive(Clone, Debug, Default, Serialize)]
pub struct FigureRigCensus {
    /// The clips measured.
    pub clips: usize,
    /// The clips bound to a rig the figure names.
    pub bound: usize,
    /// The bound clips the **rest-pose signature** settles: the family only ties the field,
    /// and the tie is against a pose-identical file.
    pub bound_by_rig_tie: usize,
    /// The bound clips whose only rival was a file of the figure's **own skeleton**: the same
    /// bones under another mesh's name. These are the clips the rest-pose signature used to
    /// read as ambiguous or contradicted.
    pub bound_by_skeleton: usize,
    /// The clips whose track list sits away from the rig's bone list — the shift the figure's
    /// own rig asks for.
    pub shifted: usize,
    /// The clips whose figure's family **beats** every rig of the same size outside it.
    pub family_wins: usize,
    /// The clips whose figure's family **ties** the field.
    pub family_ties: usize,
    /// The clips bound because the clip's **own track order** refutes the rival's bone order:
    /// the family and the field tied, and the clip's static tracks say which bone list it
    /// follows.
    pub bound_by_track_order: usize,
    /// The clips the **skeleton rule** alone — the score comparison, without the clip's own
    /// track order — leaves ambiguous. The "before" of the track-order rule, kept so that the
    /// change is measurable.
    pub skeleton_ambiguous: usize,
    /// The clips the skeleton rule alone leaves contradicted.
    pub skeleton_contradicted: usize,
    /// The rivals the corpus's clips refute by their bone order.
    pub refuted_rivals: usize,
    /// The clips whose figure's family **loses** to a rig of the same size outside it.
    pub family_losses: usize,
    /// The clips whose figure names a rig, but the pose evidence cannot separate it from the
    /// field.
    pub ambiguous: usize,
    /// The clips whose figure names a rig that another rig of the same size explains better.
    pub contradicted: usize,
    /// The clips no shipped skeleton names at all.
    pub absent: usize,
    /// The clips the **rest-pose signature** bound: the same measurement, the mesh's field.
    pub previous_bound: usize,
    /// The clips the rest-pose signature left ambiguous.
    pub previous_ambiguous: usize,
    /// The clips the rest-pose signature contradicted.
    pub previous_contradicted: usize,
    /// The clips the rest-pose signature called absent.
    pub previous_absent: usize,
    /// The clips whose verdict moved because the rival was a file of the figure's own
    /// skeleton.
    pub moved_by_skeleton: usize,
    /// The clips whose verdict moved because the clip's track list sits away from the rig's
    /// bone list.
    pub moved_by_alignment: usize,
    /// The clips whose verdict moved because the rest-pose signature settled the tie.
    pub moved_by_rest_pose: usize,
    /// The clips the *figure-clip* rule names, whose named skeleton **beats** every other
    /// skeleton of the same size: the previous wave's comparison, measured the same way.
    pub named_wins: usize,
    /// The clips the figure-clip rule names, whose named skeleton **ties** the best rival.
    pub named_ties: usize,
    /// The clips the figure-clip rule names, whose named skeleton **loses** to the best
    /// rival.
    pub named_losses: usize,
    /// The clips the figure-clip rule names, whose named skeleton reproduces **nothing**.
    pub named_zero: usize,
    /// The same comparison under the **corrected** rule: the named file's best alignment
    /// against the best file of every **other skeleton** of the same size. The named file's
    /// own skeleton is not a rival — it is the same bones under another mesh.
    pub skeleton_wins: usize,
    /// The same comparison under the corrected rule: a tie.
    pub skeleton_ties: usize,
    /// The same comparison under the corrected rule: a loss.
    pub skeleton_losses: usize,
    /// The same comparison under the corrected rule: the named file reproduces nothing.
    pub skeleton_zero: usize,
    /// The distinct figure stems the clips name.
    pub figures: usize,
    /// The distinct rigs in the corpus (the shipped skeletons, grouped by their reference
    /// poses).
    pub rigs: usize,
    /// The distinct **skeletons** in the corpus (the shipped skeletons, grouped by their bone
    /// names). The rigs count the meshes; this counts the bones.
    pub skeletons: usize,
    /// One row per clip.
    pub rows: Vec<FigureClipRow>,
    /// The figure stems, kept so the count can be maintained without a second pass.
    #[serde(skip)]
    figure_names: Vec<String>,
}

impl FigureRigCensus {
    /// The clips whose figure names a shipped rig family of the right size.
    pub fn named(&self) -> usize {
        self.bound
            .saturating_add(self.ambiguous)
            .saturating_add(self.contradicted)
    }

    /// Fold one measured clip into the census.
    pub fn push(&mut self, row: FigureClipRow) {
        self.clips = self.clips.saturating_add(1);
        match row.verdict {
            FigureVerdict::Bound => {
                self.bound = self.bound.saturating_add(1);
                if row.same_rig_tie {
                    self.bound_by_rig_tie = self.bound_by_rig_tie.saturating_add(1);
                }
                if !row.same_skeleton_rivals.is_empty() {
                    self.bound_by_skeleton = self.bound_by_skeleton.saturating_add(1);
                }
                if row.bound_by_track_order {
                    self.bound_by_track_order = self.bound_by_track_order.saturating_add(1);
                }
            }
            FigureVerdict::Ambiguous => self.ambiguous = self.ambiguous.saturating_add(1),
            FigureVerdict::Contradicted => self.contradicted = self.contradicted.saturating_add(1),
            FigureVerdict::Absent => self.absent = self.absent.saturating_add(1),
        }
        if row.family_shift != 0 {
            self.shifted = self.shifted.saturating_add(1);
        }
        self.refuted_rivals = self.refuted_rivals.saturating_add(row.order_refuted.len());
        match row.previous_verdict {
            FigureVerdict::Bound => self.previous_bound = self.previous_bound.saturating_add(1),
            FigureVerdict::Ambiguous => {
                self.previous_ambiguous = self.previous_ambiguous.saturating_add(1)
            }
            FigureVerdict::Contradicted => {
                self.previous_contradicted = self.previous_contradicted.saturating_add(1)
            }
            FigureVerdict::Absent => self.previous_absent = self.previous_absent.saturating_add(1),
        }
        match row.skeleton_verdict {
            FigureVerdict::Ambiguous => {
                self.skeleton_ambiguous = self.skeleton_ambiguous.saturating_add(1)
            }
            FigureVerdict::Contradicted => {
                self.skeleton_contradicted = self.skeleton_contradicted.saturating_add(1)
            }
            _ => {}
        }
        match row.change {
            Some(RigChange::SameSkeletonRival) => {
                self.moved_by_skeleton = self.moved_by_skeleton.saturating_add(1)
            }
            Some(RigChange::ShiftedAlignment) => {
                self.moved_by_alignment = self.moved_by_alignment.saturating_add(1)
            }
            Some(RigChange::RestPoseTie) => {
                self.moved_by_rest_pose = self.moved_by_rest_pose.saturating_add(1)
            }
            None => {}
        }
        // The plain score comparison, before the rig signature settles the ties. A clip whose
        // figure names no rig of its size has no comparison to make.
        if row.verdict != FigureVerdict::Absent {
            match row.outside_score {
                None => self.family_wins = self.family_wins.saturating_add(1),
                Some(outside) if row.family_score > outside => {
                    self.family_wins = self.family_wins.saturating_add(1)
                }
                Some(outside) if row.family_score == outside => {
                    self.family_ties = self.family_ties.saturating_add(1)
                }
                Some(_) => self.family_losses = self.family_losses.saturating_add(1),
            }
        }
        if let Some(figure) = row.figure() {
            if !self.figure_names.iter().any(|f| f == figure) {
                self.figure_names.push(figure.to_string());
            }
        }
        self.figures = self.figure_names.len();
        self.rows.push(row);
    }
}

/// Measure every clip that has no same-stem skeleton against the shipped rigs.
///
/// `clips` is the clips with no same-stem skeleton, in the caller's order; `skeletons` is
/// every shipped skeleton.
pub fn figure_rig_census(
    clips: &[(String, BobDocument)],
    skeletons: &[SkeletonSummary],
) -> FigureRigCensus {
    let mut census = FigureRigCensus::default();
    for (clip, bob) in clips {
        census.push(bind_figure_clip(clip, bob, skeletons));
    }
    census.rigs = count_rigs(skeletons);
    census
}

/// How many **distinct rigs** the shipped skeletons carry.
///
/// Two skeletons are the same rig when their reference poses agree bone for bone
/// (within `POSE_TOLERANCE`). The count is over every skeleton, not over the figures.
pub fn count_rigs(skeletons: &[SkeletonSummary]) -> usize {
    let mut rigs: Vec<&SkeletonSummary> = Vec::new();
    for skeleton in skeletons {
        if !rigs.iter().any(|rig| same_rig(rig, skeleton)) {
            rigs.push(skeleton);
        }
    }
    rigs.len()
}

/// How many **distinct skeletons** the shipped skeletons carry.
///
/// Two files carry the same skeleton when their bone names agree but for the figure markers
/// (see [`crate::skeleton::same_skeleton`]). This is the count the *skeleton* partition has,
/// as opposed to [`count_rigs`], which counts the **rest poses** — the meshes.
pub fn count_skeletons(skeletons: &[SkeletonSummary]) -> usize {
    let mut seen: Vec<&SkeletonSummary> = Vec::new();
    for skeleton in skeletons {
        if !seen.iter().any(|other| same_skeleton(other, skeleton)) {
            seen.push(skeleton);
        }
    }
    seen.len()
}

/// The rest-pose classes that carry **more than one skeleton**.
///
/// The rest pose is the mesh's, so a class of pose-identical files is a class of *meshes*; a
/// class that spans two skeletons is a class of files that happen to look alike. The count is
/// the measure of how far the two partitions differ.
pub fn mixed_rig_classes(skeletons: &[SkeletonSummary]) -> Vec<String> {
    let mut classes: Vec<&SkeletonSummary> = Vec::new();
    for skeleton in skeletons {
        if !classes.iter().any(|class| same_rig(class, skeleton)) {
            classes.push(skeleton);
        }
    }
    let mut mixed = Vec::new();
    for class in &classes {
        let members: Vec<&SkeletonSummary> = skeletons
            .iter()
            .filter(|skeleton| same_rig(class, skeleton))
            .collect();
        if members
            .iter()
            .any(|member| !members.iter().all(|other| same_skeleton(other, member)))
        {
            mixed.push(class.stem.clone());
        }
    }
    mixed.sort();
    mixed
}
