// SPDX-License-Identifier: GPL-3.0-or-later
//! Animation playback: frame selection and pose sampling from a `.bob`'s own key times.
//!
//! # The unit, and why it is a measurement
//!
//! The `.bob` time unit is settled as **1 raw unit = 1 second** (`docs/FORMATS.md` §9, an
//! exporter-proven fact: FBX `KeyTime / 46186158000`). So a tick maps to seconds by dividing by
//! the tick rate, and the animation loops over its own clip length. The default rate is the
//! workspace's [`DEFAULT_TICKS_PER_SECOND`] (40, from `sf_core::tick::TicksPerSecond`), and it
//! is a parameter everywhere — never baked into a frame number.
//!
//! # The quaternion component order is a measurement, not the reader's doc comment
//!
//! `crates/sf-assets/src/bob.rs` describes a rotation value as `(ix, iy, iz, real)`. Measured
//! on the corpus, that order is wrong: the first rotation key of a `.bob` track equals the
//! same-stem `.bor` bone's `(Rre, Rim)` reference rotation **only** when the four stored floats
//! are read as `(real, ix, iy, iz)` — i.e. `(w, x, y, z)`. Every one of the eight tracks of
//! `building_darkelf_foodstore_crane.bob` matches its `.bor` bone this way (e.g. track 1 key 0
//! `(0.5, -0.5, -0.5, 0.5)` = `Rre 0.499890, Rim (-0.500110, -0.499890, 0.500110)`), and under
//! the documented order the match is impossible for any of them. This module reads the corrected
//! order; the measurement is recorded in `evidence/wave-m-11-render.md`.
//!
//! # The `.bob` ↔ `.bor` binding
//!
//! A `.bob` carries no bone names and no ids, so the only binding the format admits is ordinal:
//! track `i` animates the `.bor`'s bone `i`. [`ANIMATION_BINDING_NOTE`] states it, with the
//! measurement that makes it as strong as the format allows.

use crate::error::{path_err, ErrorKind, R};
use crate::math::{Quat, Vec3};
use sf_assets::{BobDocument, BorDocument};

/// The workspace tick rate (`sf_core::tick::TicksPerSecond::default`), repeated so a caller that
/// has no clock can still name a rate explicitly.
pub const DEFAULT_TICKS_PER_SECOND: u32 = 40;

/// What the `.bob` ↔ `.bor` ordinal binding is, and is not.
pub const ANIMATION_BINDING_NOTE: &str = "A .bob carries no bone names or ids, so its track i is \
bound to the same-stem .bor's bone i ordinally — the only binding the format admits ([RW] \
measured 31/36 same-stem pairs with equal counts). Measured here (crates/sf-render, \
evidence/wave-m-11-render.md): the first rotation key of every .bob track equals that bone's \
[SV0] reference rotation when the four stored floats are read (real, ix, iy, iz), and every \
.bor bone's Id equals its file-order index, so the ordinal binding and the id binding coincide \
on the corpus. This is a consistency measurement, not an identity proof.";

/// One bone's animation: a rotation record and a position record sharing one time axis.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimTrack {
    /// The track's position in the file — its only identity.
    pub bone_index: usize,
    /// The record duration in seconds, as the file states it.
    pub duration: f32,
    /// Rotation key times, non-decreasing, seconds.
    pub rotation_times: Vec<f32>,
    /// Rotation key values, in `(w, x, y, z)` order (see the module doc).
    pub rotations: Vec<Quat>,
    /// Position key times, non-decreasing, seconds.
    pub position_times: Vec<f32>,
    /// Position key values.
    pub positions: Vec<Vec3>,
}

impl AnimTrack {
    pub fn rotation_key_count(&self) -> usize {
        self.rotations.len().min(self.rotation_times.len())
    }

    pub fn position_key_count(&self) -> usize {
        self.positions.len().min(self.position_times.len())
    }

    /// The index of the last rotation key at or before `seconds`.
    pub fn rotation_index_at(&self, seconds: f32) -> usize {
        last_at_or_before(&self.rotation_times, self.rotation_key_count(), seconds)
    }

    /// The index of the last position key at or before `seconds`.
    pub fn position_index_at(&self, seconds: f32) -> usize {
        last_at_or_before(&self.position_times, self.position_key_count(), seconds)
    }

    /// The interpolated local pose at `seconds`.
    pub fn sample(&self, seconds: f32) -> LocalPose {
        let rotation = sample_rotation(
            &self.rotation_times,
            &self.rotations,
            self.rotation_key_count(),
            seconds,
        );
        let position = sample_position(
            &self.position_times,
            &self.positions,
            self.position_key_count(),
            seconds,
        );
        LocalPose { position, rotation }
    }
}

/// One bone's local pose: a position and a rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalPose {
    pub position: Vec3,
    pub rotation: Quat,
}

impl LocalPose {
    pub const IDENTITY: LocalPose = LocalPose {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
}

/// A full pose: one local pose per track, in track order.
#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    pub bones: Vec<LocalPose>,
}

impl Pose {
    /// This pose blended toward `other` by `t` (`0` is this pose, `1` the other): positions
    /// linearly, rotations by the short-arc nlerp. A bone only one of the two poses has (a clip
    /// with fewer tracks, RENDER-06-I6) takes that pose's value: the engine blends a bone's own
    /// active channels, so a bone with one channel copies it (RENDER-06-I5, 0x00ADFC40).
    pub fn mix(&self, other: &Pose, t: f32) -> Pose {
        let t = t.clamp(0.0, 1.0);
        let count = self.bones.len().max(other.bones.len());
        let bones = (0..count)
            .filter_map(|i| match (self.get(i), other.get(i)) {
                (Some(a), Some(b)) => Some(LocalPose {
                    position: a.position + (b.position - a.position).scale(t),
                    rotation: Quat::nlerp(a.rotation, b.rotation, t),
                }),
                (a, b) => a.or(b),
            })
            .collect();
        Pose { bones }
    }

    pub fn bone_count(&self) -> usize {
        self.bones.len()
    }

    pub fn get(&self, index: usize) -> Option<LocalPose> {
        self.bones.get(index).copied()
    }
}

/// Which key each track selected at a moment in time — the frame, as the brief uses the word.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// The clip time the frame was selected at, in seconds.
    pub seconds: f32,
    /// The selected rotation key index, per track.
    pub rotation_keys: Vec<usize>,
    /// The selected position key index, per track.
    pub position_keys: Vec<usize>,
}

impl Frame {
    pub fn track_count(&self) -> usize {
        self.rotation_keys.len()
    }
}

/// A parsed `.bob` clip, in the renderer's own types.
#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    /// Shared: every model that plays the movie holds the one set of keys (PERF-01-94).
    pub tracks: std::sync::Arc<Vec<AnimTrack>>,
    /// The clip length in seconds: the longest of the tracks' durations and last key times.
    pub duration: f32,
}

impl Animation {
    /// Convert a parsed `.bob` document. The document's floats are carried through unchanged
    /// (no normalisation), except that the rotation quadruple is re-ordered to `(w, x, y, z)`.
    pub fn from_bob(doc: &BobDocument) -> Animation {
        let mut tracks = Vec::with_capacity(doc.tracks.len());
        let mut duration = 0.0f32;
        for track in &doc.tracks {
            let mut rotation_times = Vec::with_capacity(track.rotations.len());
            let mut rotations = Vec::with_capacity(track.rotations.len());
            for key in &track.rotations {
                rotation_times.push(key.time);
                rotations.push(Quat::from_file_components(key.value));
            }
            let mut position_times = Vec::with_capacity(track.positions.len());
            let mut positions = Vec::with_capacity(track.positions.len());
            for key in &track.positions {
                position_times.push(key.time);
                positions.push(Vec3::from_array(key.value));
            }
            duration = duration.max(track.duration);
            for t in rotation_times.iter().chain(position_times.iter()) {
                if t.is_finite() {
                    duration = duration.max(*t);
                }
            }
            tracks.push(AnimTrack {
                bone_index: track.bone_index,
                duration: track.duration,
                rotation_times,
                rotations,
                position_times,
                positions,
            });
        }
        Animation {
            tracks: std::sync::Arc::new(tracks),
            duration,
        }
    }

    /// Read and convert a `.bob` file.
    pub fn load(path: &std::path::Path) -> R<Animation> {
        let doc = BobDocument::load(path).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
        Ok(Animation::from_bob(&doc))
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    pub fn key_count(&self) -> usize {
        self.tracks
            .iter()
            .map(|t| t.rotation_key_count() + t.position_key_count())
            .sum()
    }

    /// The clip time for a tick: `tick / ticks_per_second`, wrapped over the clip length so the
    /// animation loops. A zero-length clip reads as time 0.
    pub fn seconds_at_tick(&self, tick: u64, ticks_per_second: u32) -> f32 {
        let tps = ticks_per_second.max(1) as f32;
        let t = tick as f32 / tps;
        if self.duration > 1e-6 && t.is_finite() {
            let wrapped = t - (t / self.duration).floor() * self.duration;
            wrapped.clamp(0.0, self.duration)
        } else {
            0.0
        }
    }

    /// The frame at a clip time: the last key at or before `seconds`, per track.
    pub fn frame_at(&self, seconds: f32) -> Frame {
        let mut rotation_keys = Vec::with_capacity(self.tracks.len());
        let mut position_keys = Vec::with_capacity(self.tracks.len());
        for track in self.tracks.iter() {
            rotation_keys.push(track.rotation_index_at(seconds));
            position_keys.push(track.position_index_at(seconds));
        }
        Frame {
            seconds,
            rotation_keys,
            position_keys,
        }
    }

    /// The frame at a tick, with an explicit tick rate.
    pub fn frame_at_tick(&self, tick: u64, ticks_per_second: u32) -> Frame {
        self.frame_at(self.seconds_at_tick(tick, ticks_per_second))
    }

    /// The interpolated pose at a clip time.
    pub fn pose_at(&self, seconds: f32) -> Pose {
        Pose {
            bones: self.tracks.iter().map(|t| t.sample(seconds)).collect(),
        }
    }

    /// The clip time `seconds`, wrapped over the clip's length: a *looped* movie
    /// (`kDrwPlayLooped`, e.g. the idle) keeps playing instead of freezing on its last key.
    /// A zero-length clip reads as 0.
    pub fn looped_time(&self, seconds: f32) -> f32 {
        if self.duration > 1e-6 && seconds.is_finite() {
            let wrapped = seconds - (seconds / self.duration).floor() * self.duration;
            wrapped.clamp(0.0, self.duration)
        } else {
            0.0
        }
    }

    /// The interpolated pose at `seconds`, wrapped over the clip's length (a looping movie).
    pub fn pose_at_looped(&self, seconds: f32) -> Pose {
        self.pose_at(self.looped_time(seconds))
    }

    /// The interpolated pose at a tick.
    pub fn pose_at_tick(&self, tick: u64, ticks_per_second: u32) -> Pose {
        self.pose_at(self.seconds_at_tick(tick, ticks_per_second))
    }

    /// The `t`-th key time of a track, for a caller that wants to name frames by the file's own
    /// times (the animation tests do).
    pub fn rotation_key_time(&self, track: usize, key: usize) -> Option<f32> {
        self.tracks.get(track)?.rotation_times.get(key).copied()
    }
}

/// The engine's play guard (RENDER-06-I6, 0x0086AC20): a clip is bound only when the skeleton
/// has at least as many bones as the clip has tracks. Track `i` then drives bone `i`; the bones
/// past the last track are unbound and keep their reference pose. A clip with no track binds
/// nothing.
pub fn clip_fits(track_count: usize, bone_count: usize) -> bool {
    track_count > 0 && track_count <= bone_count
}

/// The `.bob` ↔ `.bor` binding for one figure: ordinal, and only as strong as the measurement.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationBinding {
    pub track_count: usize,
    pub bone_count: usize,
    /// `true` when every track `i` has a bone `i` to bind to (RENDER-06-I6): the clip has at
    /// least one track and no more tracks than the skeleton has bones.
    pub bound: bool,
    pub note: String,
}

impl AnimationBinding {
    pub fn new(track_count: usize, bone_count: usize) -> Self {
        Self {
            track_count,
            bone_count,
            bound: clip_fits(track_count, bone_count),
            note: ANIMATION_BINDING_NOTE.to_string(),
        }
    }

    pub fn from_documents(bob: &BobDocument, bor: &BorDocument) -> Self {
        Self::new(bob.track_count(), bor.bone_count().unwrap_or(0) as usize)
    }

    pub fn is_bound(&self) -> bool {
        self.bound
    }

    /// Why the binding failed, for a scene note.
    pub fn gap(&self) -> Option<String> {
        if self.bound {
            None
        } else {
            Some(format!(
                "the .bob has {} tracks but the .bor has {} bones, so track i has no bone i; \
                 the figure is drawn unskinned",
                self.track_count, self.bone_count
            ))
        }
    }
}

/// The index of the last time at or before `seconds`, over the first `count` entries.
fn last_at_or_before(times: &[f32], count: usize, seconds: f32) -> usize {
    let mut index = 0usize;
    for (i, t) in times.iter().take(count).enumerate() {
        if *t <= seconds {
            index = i;
        } else {
            break;
        }
    }
    index
}

fn sample_position(times: &[f32], values: &[Vec3], count: usize, seconds: f32) -> Vec3 {
    if count == 0 {
        return Vec3::ZERO;
    }
    let i = last_at_or_before(times, count, seconds);
    let t0 = times.get(i).copied().unwrap_or(0.0);
    let v0 = values.get(i).copied().unwrap_or(Vec3::ZERO);
    if i + 1 >= count {
        return v0;
    }
    let t1 = times.get(i + 1).copied().unwrap_or(t0);
    let v1 = values.get(i + 1).copied().unwrap_or(v0);
    let span = t1 - t0;
    let f = if span > 1e-6 {
        ((seconds - t0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Vec3::new(
        v0.x + (v1.x - v0.x) * f,
        v0.y + (v1.y - v0.y) * f,
        v0.z + (v1.z - v0.z) * f,
    )
}

fn sample_rotation(times: &[f32], values: &[Quat], count: usize, seconds: f32) -> Quat {
    if count == 0 {
        return Quat::IDENTITY;
    }
    let i = last_at_or_before(times, count, seconds);
    let t0 = times.get(i).copied().unwrap_or(0.0);
    let v0 = values.get(i).copied().unwrap_or(Quat::IDENTITY);
    if i + 1 >= count {
        return v0;
    }
    let t1 = times.get(i + 1).copied().unwrap_or(t0);
    let v1 = values.get(i + 1).copied().unwrap_or(v0);
    let span = t1 - t0;
    let f = if span > 1e-6 {
        ((seconds - t0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Quat::nlerp(v0, v1, f)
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
    use sf_assets::{BobDocument, BorDocument};

    fn bor_text(nob: usize) -> Vec<u8> {
        let mut t = String::from("[AnimData]\n{\n\tNOB = ");
        t.push_str(&nob.to_string());
        t.push_str("\n\tNOSV = 0\n");
        for i in 0..nob {
            t.push_str(&format!(
                "\t[B{i}]\n\t{{\n\t\tN = \"bone{i}\"\n\t\tId = {i}\n\t\tF = -1\n\t\t[SV0]\n\t\t{{\n\t\t\tT = 0.000000\n\t\t\tP = 0.000000, 0.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}}\n\t}}\n"
            ));
        }
        t.push_str("}\n");
        t.into_bytes()
    }

    /// A one-track `.bob` with three rotation keys at 0 s, 1 s and 2 s, and positions likewise.
    fn three_key_bob() -> BobDocument {
        // Build the bytes through the crate's own writer so the layout is the reader's.
        let track = sf_assets::BobTrack {
            bone_index: 0,
            duration: 4.0,
            track_type: sf_assets::BOB_RECORD_TAG,
            rotations: vec![
                sf_assets::BobKey {
                    time: 0.0,
                    value: [1.0, 0.0, 0.0, 0.0],
                },
                sf_assets::BobKey {
                    time: 1.0,
                    value: [0.0, 1.0, 0.0, 0.0],
                },
                sf_assets::BobKey {
                    time: 2.0,
                    value: [0.0, 0.0, 1.0, 0.0],
                },
            ],
            positions: vec![
                sf_assets::BobKey {
                    time: 0.0,
                    value: [0.0, 0.0, 0.0],
                },
                sf_assets::BobKey {
                    time: 1.0,
                    value: [1.0, 0.0, 0.0],
                },
                sf_assets::BobKey {
                    time: 2.0,
                    value: [2.0, 0.0, 0.0],
                },
            ],
        };
        let doc = BobDocument {
            version: sf_assets::BOB_VERSION,
            header_reserved: (0, 0, 1.0),
            tracks: vec![track],
        };
        let bytes = doc.write();
        BobDocument::parse(&bytes).unwrap()
    }

    #[test]
    fn the_quaternion_order_is_real_first() {
        // Key 1's stored quadruple (0,1,0,0) must read as w=0, x=1: a 180° turn about X.
        let anim = Animation::from_bob(&three_key_bob());
        let track = anim.tracks.first().unwrap();
        let q = track.rotations.get(1).copied().unwrap();
        assert_eq!((q.w, q.x, q.y, q.z), (0.0, 1.0, 0.0, 0.0));
    }

    #[test]
    fn three_ticks_choose_three_frames_deterministically() {
        let anim = Animation::from_bob(&three_key_bob());
        // 1 raw unit = 1 s; at 1 tick/s the three key times are ticks 0, 1, 2.
        let a = anim.frame_at_tick(0, 1);
        let b = anim.frame_at_tick(1, 1);
        let c = anim.frame_at_tick(2, 1);
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
        assert_eq!(a.rotation_keys, vec![0]);
        assert_eq!(b.rotation_keys, vec![1]);
        assert_eq!(c.rotation_keys, vec![2]);
        // Determinism: the same tick always gives the same frame.
        assert_eq!(anim.frame_at_tick(1, 1), anim.frame_at_tick(1, 1));
    }

    #[test]
    fn the_pose_interpolates_between_the_bracketing_keys() {
        let anim = Animation::from_bob(&three_key_bob());
        let mid = anim.pose_at(0.5);
        let p = mid.bones.first().copied().unwrap();
        assert!((p.position.x - 0.5).abs() < 1e-5, "{p:?}");
    }

    #[test]
    fn the_clip_loops_over_its_own_duration() {
        let anim = Animation::from_bob(&three_key_bob());
        // 4 s clip at 1 tick/s: tick 4 wraps to 0 s, tick 5 to 1 s.
        assert!((anim.seconds_at_tick(4, 1)).abs() < 1e-5);
        assert!((anim.seconds_at_tick(5, 1) - 1.0).abs() < 1e-5);
        // A looping movie (the character preview's idle, `kDrwPlayLooped`) wraps too: the pose
        // one full clip later is the pose at the start, and does not freeze on the last key.
        assert!((anim.looped_time(9.25) - 1.25).abs() < 1e-5);
        let a = anim.pose_at(1.25);
        let b = anim.pose_at_looped(9.25);
        assert_eq!(a, b);
        assert_ne!(anim.pose_at(9.25), b);
    }

    // Retired with RENDER-06-I6: `a_binding_is_bound_only_when_the_counts_agree`. It pinned an
    // equality test of ours; the engine's guard (0x0086AC20) binds a clip with fewer tracks
    // than the skeleton has bones and refuses only a clip with more.
    #[test]
    fn a_clip_binds_unless_it_has_more_tracks_than_bones() {
        let bob = three_key_bob();
        let bor = BorDocument::parse(&bor_text(1)).unwrap();
        assert!(AnimationBinding::from_documents(&bob, &bor).is_bound());
        let bor2 = BorDocument::parse(&bor_text(2)).unwrap();
        assert!(AnimationBinding::from_documents(&bob, &bor2).is_bound());
        let surplus = AnimationBinding::new(3, 2);
        assert!(!surplus.is_bound());
        assert!(surplus.gap().unwrap().contains("2 bones"));
        assert!(!AnimationBinding::new(0, 2).is_bound());
        // The food stores of kinds 111 and 132: refused by the engine too.
        assert!(!clip_fits(26, 21));
        assert!(!clip_fits(34, 26));
    }

    #[test]
    fn a_shorter_pose_mixes_with_a_longer_one_bone_by_bone() {
        let one = LocalPose {
            position: Vec3::new(1.0, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        };
        let a = Pose { bones: vec![one] };
        let b = Pose {
            bones: vec![LocalPose::IDENTITY, one],
        };
        let mixed = a.mix(&b, 0.5);
        assert_eq!(mixed.bone_count(), 2);
        assert!((mixed.get(0).unwrap().position.x - 0.5).abs() < 1e-6);
        assert_eq!(mixed.get(1), Some(one));
    }

    #[test]
    fn a_zero_length_clip_reads_as_time_zero() {
        let doc = BobDocument {
            version: sf_assets::BOB_VERSION,
            header_reserved: (0, 0, 1.0),
            tracks: vec![sf_assets::BobTrack {
                bone_index: 0,
                duration: 0.0,
                track_type: sf_assets::BOB_RECORD_TAG,
                rotations: vec![sf_assets::BobKey {
                    time: 0.0,
                    value: [1.0, 0.0, 0.0, 0.0],
                }],
                positions: vec![sf_assets::BobKey {
                    time: 0.0,
                    value: [0.0, 0.0, 0.0],
                }],
            }],
        };
        let anim = Animation::from_bob(&doc);
        assert_eq!(anim.seconds_at_tick(999, 40), 0.0);
        assert_eq!(anim.frame_at_tick(999, 40).rotation_keys, vec![0]);
    }
}
