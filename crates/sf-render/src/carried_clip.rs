// SPDX-License-Identifier: GPL-3.0-or-later
//! Shipped movies carried over from one body to another (ours, FIG-JOB-60; IMPROVE-C2).
//!
//! The engine gives every figure library one death movie (`kGdJobDie`, `object_figure_init.lua`)
//! and the troll's library no talking movie at all, so ten fallen skeletons lie in one pose and a
//! talking troll stands still. The figures' skeletons share the biped's bone names under a prefix
//! of their own (`Bip skelett L Thigh`, `bip_orc L Thigh`), so a movie made for one body can turn
//! the bones of another. Every key is a shipped one.
//!
//! The rule: a bone both bodies have takes the donor's rotation; every bone keeps its own length
//! (the first keys of the host library's own movie), and a bone the donor lacks keeps its first
//! rotation. The biped's root follows the donor's path scaled by the two standing hip heights, and
//! its height is corrected so the lowest body joint keeps the height over the ground that this
//! body itself stands at and, lying, that its own death lies at. A fall takes the time a body of
//! this height falls: the donor's times the square root of the same two hip heights' ratio.
//!
//! `tools/figpose/pose_strip.py` is the same rule as an offline picture.

use std::collections::BTreeMap;

use crate::anim::{AnimTrack, Animation, Pose};
use crate::art::Art;
use crate::figure_anim::ClipKind;
use crate::math::{Quat, Vec3};
use crate::scene::Skeleton;

/// One carried movie: the library that gets it, and the library it is taken from, both by the name
/// the units' `animset` gives. The bodies are the ones whose skeletons name the bones of each
/// library's movies.
struct Carried {
    library: &'static str,
    body: &'static str,
    kind: ClipKind,
    /// The library's own movie its bone lengths and its height over the ground are read from.
    own: &'static str,
    donor: &'static str,
    donor_body: &'static str,
    movies: &'static [&'static str],
}

const GOBLIN: (&str, &str) = ("figure_npc_goblin", "figure_npc_goblin_green");
const HUMAN: (&str, &str) = ("figure_human", "figure_human_recruit_cold");
const ELF: (&str, &str) = ("figure_elf", "figure_elf_ranger_cold");
const DWARF: (&str, &str) = ("figure_dwarf", "figure_dwarf_warrior_cold");
const ORC: (&str, &str) = ("figure_orc", "figure_orc_fighter_cold");
const TROLL: (&str, &str) = ("figure_troll", "figure_troll_smasher_cold");
const SKELETON: (&str, &str) = ("figure_npc_skeleton", "figure_npc_skeleton_normal");
const OGRE: (&str, &str) = ("figure_npc_ogre", "figure_npc_ogre_greater");
const KITHAR: (&str, &str) = ("figure_npc_kithar", "figure_npc_kithar");
const WEREWOLF: (&str, &str) = ("figure_npc_werewolf", "figure_npc_werewolf");
const BUFFALO: (&str, &str) = ("figure_animal_buffalo", "figure_animal_buffalo");
const CATTLE: (&str, &str) = ("figure_animal_cattle", "figure_animal_cattle_normal");
const DEER: (&str, &str) = ("figure_animal_deer_old", "figure_animal_deer_old");
const MOOSE: (&str, &str) = ("figure_animal_moose_normal", "figure_animal_moose_normal");
const WILDBOAR: (&str, &str) = (
    "figure_animal_wildboar_normal",
    "figure_animal_wildboar_normal",
);
const WOLF: (&str, &str) = ("figure_animal_wolf", "figure_animal_wolf_black");

const fn death(host: (&'static str, &'static str), donor: (&'static str, &'static str)) -> Carried {
    Carried {
        library: host.0,
        body: host.1,
        kind: ClipKind::Die,
        own: "die",
        donor: donor.0,
        donor_body: donor.1,
        movies: &["die"],
    }
}

/// The table, each pair chosen by looking at its pose strip: a body that falls forward in its own
/// movie gets one that falls back (the goblin's) and the other way round. A library that is not here
/// keeps its one death: nothing shipped looked right on it (FIG-JOB-60 lists them).
const CARRIED: [Carried; 36] = [
    death(SKELETON, GOBLIN),
    death(GOBLIN, DWARF),
    death(HUMAN, GOBLIN),
    death(ELF, HUMAN),
    death(DWARF, GOBLIN),
    death(ORC, GOBLIN),
    death(("figure_darkelf", "figure_darkelf_assassin_cold"), ELF),
    death(TROLL, ORC),
    // The special bodies, and the heroes' own library (bandits and rune heroes wear it too).
    death(("figure_npc_ghoul", "figure_npc_ghoul_cloth1"), GOBLIN),
    death(("figure_npc_zombie", "figure_npc_zombie_cloth1"), OGRE),
    death(OGRE, GOBLIN),
    death(("figure_npc_giant", "figure_npc_giant_cloth1"), GOBLIN),
    death(("figure_npc_gladiator", "figure_npc_gladiator"), DWARF),
    death(
        ("figure_npc_minotaur", "figure_npc_minotaur_greater"),
        GOBLIN,
    ),
    death(("figure_npc_muscleman", "figure_npc_muscleman"), GOBLIN),
    death(WEREWOLF, KITHAR),
    death(KITHAR, WEREWOLF),
    death(("figure_npc_sabretooth", "figure_npc_sabretooth"), WEREWOLF),
    death(("figure_npc_wraith", "figure_npc_wraith"), SKELETON),
    death(
        ("figure_npc_spectre_normal", "figure_npc_spectre_normal"),
        SKELETON,
    ),
    death(("figure_hero_male", "figure_hero_male_chest_naked"), GOBLIN),
    death(
        ("figure_hero_female", "figure_hero_female_chest_naked"),
        GOBLIN,
    ),
    death(
        ("figure_dwarf_demolisher", "figure_dwarf_demolisher_cold"),
        DWARF,
    ),
    death(("figure_dwarf_siege", "figure_dwarf_siege_cold"), GOBLIN),
    death(
        ("figure_darkelf_siege", "figure_darkelf_siege_cold"),
        GOBLIN,
    ),
    death(("figure_troll_siege", "figure_troll_siege_cold"), TROLL),
    // The animals: another four-legged body that goes down on another side or another way.
    death(("figure_animal_bear", "figure_animal_bear_black"), WOLF),
    death(BUFFALO, CATTLE),
    death(CATTLE, WILDBOAR),
    death(DEER, MOOSE),
    death(
        ("figure_animal_deer_young", "figure_animal_deer_young"),
        DEER,
    ),
    death(MOOSE, DEER),
    death(WILDBOAR, BUFFALO),
    death(WOLF, DEER),
    death(("figure_animal_rabbit", "figure_animal_rabbit"), WOLF),
    // The troll's talk: the orc's two gestures. Both races stand hunched, so the arms move as the
    // orc's do and the stance stays a troll's; the human's movies would stand it upright.
    Carried {
        library: TROLL.0,
        body: TROLL.1,
        kind: ClipKind::Talk,
        own: "idle",
        donor: ORC.0,
        donor_body: ORC.1,
        movies: &["talk1", "talk2"],
    },
];

/// The keys a carried movie is written with, per second (the shipped movies' own rate is 25-30).
const KEYS_PER_SECOND: f32 = 30.0;
/// The most keys a carried movie may have (the longest shipped one used is 3 s).
const MAX_KEYS: usize = 1024;

/// The body joints that can be the lowest point of a standing or lying body.
const JOINTS: [&str; 7] = ["Foot", "Toe0", "Pelvis", "Spine1", "Head", "Hand", "Calf"];

/// The movies carried over to `library`, empty for a library without a row or when a file is
/// missing. Read through [`Art::carried_clips`], which keeps them.
pub fn carried_clips(art: &Art, library: &str) -> BTreeMap<ClipKind, Vec<Animation>> {
    CARRIED
        .iter()
        .filter(|row| row.library == library)
        .map(|row| (row.kind, movies_of(art, row)))
        .filter(|(_, movies)| !movies.is_empty())
        .collect()
}

/// The movies of one row of the table.
fn movies_of(art: &Art, row: &Carried) -> Vec<Animation> {
    let skeleton = |stem: &str| {
        art.bor(&format!("animation/{stem}.bor"))
            .map(|b| Skeleton::from_bor(&b))
    };
    // The cattle's library registers its movies under `<library>_normal`, as the figure model reads
    // them.
    let movie = |lib: &str, name: &str| {
        art.movie(&format!("animation/{lib}_{name}.bob"))
            .or_else(|| art.movie(&format!("animation/{lib}_normal_{name}.bob")))
    };
    let (Some(host), Some(donor), Some(own)) = (
        skeleton(row.body),
        skeleton(row.donor_body),
        movie(row.library, row.own),
    ) else {
        return Vec::new();
    };
    row.movies
        .iter()
        .filter_map(|name| {
            let falls = row.kind == ClipKind::Die;
            carry_over(&host, &own, &donor, &movie(row.donor, name)?, falls)
        })
        .collect()
}

/// Each bone's name without the rig's own prefix: the part after the biped root's name, `None` for
/// a bone outside the biped (a weapon hook, a cape's bone) and for the rig's loose `Bone01`s.
fn biped_names(skeleton: &Skeleton) -> Vec<Option<&str>> {
    let root = skeleton
        .bones
        .iter()
        .map(|b| b.name.as_str())
        .find(|n| n.to_ascii_lowercase().starts_with("bip"));
    skeleton
        .bones
        .iter()
        .map(|b| {
            let rest = b.name.strip_prefix(root?)?.trim();
            let loose = rest
                .strip_prefix("Bone")
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
            (!loose).then_some(rest)
        })
        .collect()
}

/// `pose` with every bone of `skeleton`: the reference for a bone the movie has no track for.
fn whole(skeleton: &Skeleton, mut pose: Pose) -> Pose {
    pose.bones.truncate(skeleton.bones.len());
    for b in pose.bones.len()..skeleton.bones.len() {
        pose.bones.push(skeleton.reference_local(b));
    }
    pose
}

/// The height of the lowest of the bones `joints` in `pose`.
fn lowest(skeleton: &Skeleton, pose: &Pose, joints: &[usize]) -> f32 {
    let world = skeleton.world_pose(pose);
    joints
        .iter()
        .filter_map(|j| world.get(*j))
        .map(|m| m.transform_point(Vec3::ZERO).z)
        .fold(f32::INFINITY, f32::min)
}

/// `movie`, made for the skeleton `donor`, as a movie of `host`, whose own movie `own` gives the
/// bone lengths and the heights it stands and lies at. `None` when the two share no biped.
///
/// A movie that `falls` goes at the pace of the host's height: the way down is as many times the
/// donor's as the hips stand higher, and under the same gravity that takes the square root of it
/// in time. A gesture keeps the donor's seconds.
pub fn carry_over(
    host: &Skeleton,
    own: &Animation,
    donor: &Skeleton,
    movie: &Animation,
    falls: bool,
) -> Option<Animation> {
    let (mine, theirs) = (biped_names(host), biped_names(donor));
    let pairs: Vec<(usize, usize)> = mine
        .iter()
        .enumerate()
        .filter_map(|(h, name)| {
            let name = (*name)?;
            Some((h, theirs.iter().position(|n| *n == Some(name))?))
        })
        .collect();
    let root = |names: &[Option<&str>]| names.iter().position(|n| *n == Some(""));
    let (host_root, donor_root) = (root(&mine)?, root(&theirs)?);
    let joints = |names: &[Option<&str>]| -> Vec<usize> {
        names
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.and_then(|n| n.split(' ').next_back())
                    .is_some_and(|last| JOINTS.contains(&last))
            })
            .map(|(i, _)| i)
            .collect()
    };
    let (host_joints, donor_joints) = (joints(&mine), joints(&theirs));
    if host_joints.is_empty() || donor_joints.is_empty() || movie.duration <= 0.0 {
        return None;
    }
    let rest = whole(host, own.pose_at(0.0));
    let first = whole(donor, movie.pose_at(0.0));
    let last = whole(donor, movie.pose_at(movie.duration));
    let hips = |pose: &Pose, bone: usize| pose.get(bone).map(|b| b.position.z);
    let (stand, lie) = (hips(&first, donor_root)?, hips(&last, donor_root)?);
    let scale = hips(&rest, host_root)? / stand;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let duration = movie.duration * if falls { scale.sqrt() } else { 1.0 };
    let host_level = (
        lowest(host, &rest, &host_joints),
        lowest(host, &whole(host, own.pose_at(own.duration)), &host_joints),
    );
    let donor_level = (
        lowest(donor, &first, &donor_joints),
        lowest(donor, &last, &donor_joints),
    );

    let count = ((duration * KEYS_PER_SECOND).ceil() as usize + 1).clamp(2, MAX_KEYS);
    let tracks = host.bones.len().min(own.track_count());
    let mut times = Vec::with_capacity(count);
    let mut rotations: Vec<Vec<Quat>> = vec![Vec::with_capacity(count); tracks];
    let mut path = Vec::with_capacity(count);
    for k in 0..count {
        let way = k as f32 / (count - 1) as f32;
        let there = whole(donor, movie.pose_at(movie.duration * way));
        let mut here = rest.clone();
        for (h, d) in &pairs {
            if let (Some(to), Some(from)) = (here.bones.get_mut(*h), there.bones.get(*d)) {
                to.rotation = from.rotation;
            }
        }
        let from = there.get(donor_root)?.position;
        // How far down the donor is: 0 standing, 1 as at its movie's end. A movie that does not go
        // down (a gesture) stays at the standing height.
        let fall = stand - lie;
        let down = if fall > 0.2 {
            ((stand - from.z) / fall).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let between = |level: (f32, f32)| level.0 + (level.1 - level.0) * down;
        let above = lowest(donor, &there, &donor_joints) - between(donor_level);
        let mut at = from.scale(scale);
        here.bones.get_mut(host_root)?.position = at;
        at.z += between(host_level) + above * scale - lowest(host, &here, &host_joints);
        if !at.is_finite() {
            return None;
        }
        times.push(duration * way);
        path.push(at);
        for (list, bone) in rotations.iter_mut().zip(&here.bones) {
            list.push(bone.rotation);
        }
    }
    let tracks = rotations
        .into_iter()
        .enumerate()
        .map(|(b, turned)| {
            let moving = pairs.iter().any(|(h, _)| *h == b);
            let still = rest.get(b).unwrap_or(crate::anim::LocalPose::IDENTITY);
            AnimTrack {
                bone_index: b,
                duration,
                rotation_times: if moving { times.clone() } else { vec![0.0] },
                rotations: if moving { turned } else { vec![still.rotation] },
                position_times: if b == host_root {
                    times.clone()
                } else {
                    vec![0.0]
                },
                positions: if b == host_root {
                    path.clone()
                } else {
                    vec![still.position]
                },
            }
        })
        .collect();
    Some(Animation {
        tracks: std::sync::Arc::new(tracks),
        duration,
    })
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
    use crate::anim::LocalPose;
    use crate::scene::SkeletonBone;

    /// A two-bone body: hips at `hip`, a foot hanging `hip` below them, and a loose hook.
    fn body(prefix: &str, hip: f32) -> Skeleton {
        let bone = |index, name: String, parent, position| SkeletonBone {
            index,
            name,
            id: Some(index as u32),
            parent,
            reference_position: position,
            reference_rotation: Quat::IDENTITY,
        };
        Skeleton {
            bones: vec![
                bone(0, "hook".into(), None, Vec3::new(9.0, 0.0, 0.0)),
                bone(1, prefix.into(), None, Vec3::new(0.0, 0.0, hip)),
                bone(
                    2,
                    format!("{prefix} L Foot"),
                    Some(1),
                    Vec3::new(0.0, 0.0, -hip),
                ),
            ],
        }
    }

    /// A movie of `body` whose hips turn a quarter about x and sink from `hip` to `low`.
    fn fall(body: &Skeleton, hip: f32, low: f32) -> Animation {
        let quarter = Quat::new(
            std::f32::consts::FRAC_1_SQRT_2,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
        );
        let tracks = body
            .bones
            .iter()
            .map(|b| {
                let root = b.index == 1;
                AnimTrack {
                    bone_index: b.index,
                    duration: 1.0,
                    rotation_times: vec![0.0, 1.0],
                    rotations: vec![Quat::IDENTITY, if root { quarter } else { Quat::IDENTITY }],
                    position_times: vec![0.0, 1.0],
                    positions: if root {
                        vec![Vec3::new(0.0, 0.0, hip), Vec3::new(0.0, 1.0, low)]
                    } else {
                        vec![b.reference_position; 2]
                    },
                }
            })
            .collect();
        Animation {
            tracks: std::sync::Arc::new(tracks),
            duration: 1.0,
        }
    }

    #[test]
    fn a_carried_movie_turns_the_host_as_the_donor_and_keeps_its_own_ground() {
        let (host, donor) = (body("Bip skelett", 2.0), body("Bip01", 1.0));
        let (own, movie) = (fall(&host, 2.0, 0.3), fall(&donor, 1.0, 0.1));
        let made = carry_over(&host, &own, &donor, &movie, false).unwrap();
        assert_eq!(made.duration, 1.0, "a gesture keeps its seconds");
        assert_eq!(made.track_count(), 3, "the host library's own track count");
        let (start, end) = (made.pose_at(0.0), made.pose_at(1.0));
        // It stands as the host stands and lies as deep as the host's own movie lies.
        assert!((start.bones[1].position.z - 2.0).abs() < 1e-4);
        assert!((end.bones[1].position.z - 0.3).abs() < 1e-3, "{end:?}");
        // The way is the donor's at the host's size, the turn the donor's own.
        assert!((end.bones[1].position.y - 2.0).abs() < 1e-4);
        assert!((end.bones[1].rotation.x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        // The host's bone lengths and its hook stay.
        assert_eq!(end.bones[2].position, Vec3::new(0.0, 0.0, -2.0));
        assert_eq!(
            end.bones[0],
            LocalPose {
                position: Vec3::new(9.0, 0.0, 0.0),
                rotation: Quat::IDENTITY
            }
        );
    }

    /// A body four times as high falls twice as long, one a quarter as high half as long, and what
    /// reads the movie (the throw, the pool) finds the landing at the new time.
    #[test]
    fn a_carried_fall_takes_the_time_of_the_bodys_own_height() {
        use crate::figure_motion::FallWindow;
        let donor = body("Bip01", 1.0);
        let movie = fall(&donor, 1.0, 0.1);
        let there = FallWindow::of(&movie);
        for (hip, pace) in [(4.0, 2.0), (1.0, 1.0), (0.25, 0.5)] {
            let host = body("Bip skelett", hip);
            let own = fall(&host, hip, hip * 0.1);
            let made = carry_over(&host, &own, &donor, &movie, true).unwrap();
            assert!((made.duration - pace).abs() < 1e-5, "{hip}");
            assert!(made.tracks.iter().all(|t| t.duration == made.duration));
            // The same pose at the same share of the way.
            let (here, theirs) = (made.pose_at(0.5 * pace), movie.pose_at(0.5));
            let (a, b) = (here.bones[1].rotation, theirs.bones[1].rotation);
            assert!(
                (a.x - b.x).abs() < 0.02 && (a.w - b.w).abs() < 0.02,
                "{hip}"
            );
            if hip >= 1.0 {
                let lands = FallWindow::of(&made).end;
                assert!((lands - there.end * pace).abs() < 0.05 * pace, "{lands}");
            }
        }
    }

    #[test]
    fn bodies_without_a_common_biped_carry_nothing() {
        let (host, donor) = (body("Bip01", 1.0), body("spider", 1.0));
        let movie = fall(&donor, 1.0, 0.1);
        assert!(carry_over(&host, &fall(&host, 1.0, 0.1), &donor, &movie, true).is_none());
    }

    #[test]
    fn every_row_of_the_table_is_its_librarys_only_one_and_never_its_own_donor() {
        for (i, row) in CARRIED.iter().enumerate() {
            assert_ne!(row.library, row.donor);
            assert!(!CARRIED
                .iter()
                .skip(i + 1)
                .any(|r| r.library == row.library && r.kind == row.kind));
        }
    }
}
