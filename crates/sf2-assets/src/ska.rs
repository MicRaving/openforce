// SPDX-License-Identifier: GPL-3.0-or-later
//! `.ska` animation clips: sparse Hermite curves over normalised time, and sampling them into a
//! per-bone pose.
//!
//! `src: 0x004E6BD0 [decomp]` reads the marker and calls `src: 0x004E69D0 [decomp]`; the curve
//! tables are read by `src: 0x004E67F0 [decomp]`, and `src: 0x004AE230 [decomp]` is the sampler
//! (`SkSampler.cpp`).
//!
//! ```text
//! u32  marker           0xA7148107
//! u32  type             2, 3, 4, 5 or 6 (6 in 8,990 of the 9,994 retail files)
//! u32  track_count
//! track x track_count:
//!     u32 first_key     index of the track's first key in the key arrays
//!     u32 key_count
//!     u32 kind          0 = position, 1 = rotation
//!     u32 bone_id       the skeleton bone's animation id, not its index
//! u32  key_count
//! f32  times[key_count]                  0 .. 1, the fraction of the duration
//! key x key_count: 8 f32 = x, y, z, w, then the four tangents
//! -- then, by type:
//! 2:  f32 duration
//! 3:  f32 duration, u32
//! 4:  f32 duration, u32, u32, u32
//! 5:  f32 duration, u32, u32, u32, u32 count + u32 x count
//! 6:  f32 duration, u32, u32, u32, u32 count + u32 x count, u32 count + 8-byte entries,
//!     then a string and per-text-entry (f32 time, u16 offset, u16 length) into it
//! ```
//!
//! A rotation key stores its quaternion with **w negated** (`[rtsmuseum]`), so sampling flips it
//! back. The tangents are slopes per unit of the normalised time (`[rtsmuseum]`: they match finite
//! differences of the values); [`crate::ska`]'s sampler builds the same cubic the engine's sampler
//! builds:
//!
//! ```text
//! u = (t - t0) / (t1 - t0)
//! value = a u^3 + b u^2 + c u + d
//! a = 2 (p0 - p1) + dt (m0 + m1)
//! b = 3 (p1 - p0) - dt (2 m0 + m1)
//! c = dt m0
//! d = p0
//! ```
//!
//! (`src: 0x004AE230 [decomp]`, the `interpolation mode 2` branch: it forms exactly these four
//! coefficients from the two keys and their tangents.)
//!
//! A track rarely has keys at 0 and 1: with the loop rule a clip runs from its last key round to
//! its first, so the segment between them spans the wrap (`[rtsmuseum]`: without it idles jumped by
//! up to 60°). [`Clip::sample`] implements that when it is asked for a looping pose.
//!
//! **Measured**: 9,994 clips, types 2 (33), 3 (858), 4 (53), 5 (60) and 6 (8,990), every one
//! closing exactly.

use std::collections::HashMap;

use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::figure::quaternion_of;
use crate::math::{identity, normalize_quaternion};
use crate::skeleton::Skeleton;

/// First word of a clip: `A7 14 81 07`.
pub const SKA_MARKER: u32 = 0xA714_8107;

/// A track's kind: a position curve.
pub const KIND_POSITION: u32 = 0;
/// A track's kind: a rotation curve (a quaternion with `w` negated).
pub const KIND_ROTATION: u32 = 1;

/// Upper bound for keys in one clip; the corpus' largest is 6,000.
const MAX_KEYS: u32 = 1 << 18;
/// Upper bound for tracks in one clip; the corpus' largest is 134.
const MAX_TRACKS: u32 = 1 << 12;

/// One keyframe: a value of four floats and its four tangents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    /// x, y, z, w; for a rotation the w is stored negated.
    pub value: [f32; 4],
    /// The four tangents, slopes per unit of normalised time.
    pub tangent: [f32; 4],
}

/// One curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    /// Index of the track's first key in [`Clip::times`] and [`Clip::keys`].
    pub first_key: u32,
    /// Number of keys.
    pub key_count: u32,
    /// [`KIND_POSITION`] or [`KIND_ROTATION`].
    pub kind: u32,
    /// The bone a track animates: the **CRC-32 of its name**, which is what a skeleton stores per
    /// bone (measured; rtsmuseum calls it an animation id).
    pub bone_id: u32,
}

impl Track {
    /// The key range as a slice range, or `None` when it is not inside the key arrays.
    #[must_use]
    pub fn range(&self) -> Option<core::ops::Range<usize>> {
        let start = self.first_key as usize;
        let end = start.checked_add(self.key_count as usize)?;
        Some(start..end)
    }
}

/// A text/emote entry of a type-6 clip: a time, and a slice of the clip's text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextEntry {
    /// Seconds from the clip's start.
    pub time: f32,
    /// Byte offset into [`Clip::text`].
    pub offset: u16,
    /// Byte length inside [`Clip::text`].
    pub length: u16,
}

/// A whole `.ska` clip.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// The clip type, 2 to 6.
    pub clip_type: u32,
    /// The tracks.
    pub tracks: Vec<Track>,
    /// Key times, 0 to 1 (the fraction of the duration).
    pub times: Vec<f32>,
    /// The keys, parallel to `times`.
    pub keys: Vec<Key>,
    /// Length in seconds; 1.0 for a type-1 clip and absent (0) for a clip without a duration.
    pub duration: f32,
    /// The three words after the duration; their meaning is open (the middle one is 2 in every
    /// file this lane read, the others vary).
    pub setup: [u32; 3],
    /// The type-5/6 extra array (4-byte entries), as read.
    pub extra_a: Vec<u32>,
    /// The type-6 text and its entries.
    pub text: String,
    /// The type-6 text entries.
    pub text_entries: Vec<TextEntry>,
}

impl Clip {
    /// Read a `.ska` clip.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes, "ska");
        let marker = c.u32()?;
        if marker != SKA_MARKER {
            return Err(Error::Marker {
                what: "ska",
                at: 0,
                expected: SKA_MARKER,
                found: marker,
            });
        }
        let clip_type = c.u32()?;
        if !(2..=6).contains(&clip_type) && clip_type != 1 {
            return Err(Error::Unsupported {
                what: "ska type",
                value: clip_type,
            });
        }

        let track_count = c.count(16)?;
        if track_count as u32 > MAX_TRACKS {
            return Err(Error::Count {
                what: "ska tracks",
                value: track_count as u32,
                limit: MAX_TRACKS,
            });
        }
        let mut tracks = Vec::with_capacity(track_count);
        for _ in 0..track_count {
            tracks.push(Track {
                first_key: c.u32()?,
                key_count: c.u32()?,
                kind: c.u32()?,
                bone_id: c.u32()?,
            });
        }

        let key_count = c.count(4)?;
        if key_count as u32 > MAX_KEYS {
            return Err(Error::Count {
                what: "ska keys",
                value: key_count as u32,
                limit: MAX_KEYS,
            });
        }
        let mut times = Vec::with_capacity(key_count);
        for _ in 0..key_count {
            times.push(c.f32()?);
        }
        let mut keys = Vec::with_capacity(key_count);
        for _ in 0..key_count {
            let value = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
            let tangent = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
            keys.push(Key { value, tangent });
        }

        let mut duration = 1.0f32;
        let mut setup = [0u32; 3];
        if clip_type >= 2 {
            duration = c.f32()?;
        }
        if clip_type == 3 {
            setup[0] = c.u32()?;
        }
        if clip_type >= 4 {
            setup[0] = c.u32()?;
            setup[1] = c.u32()?;
            setup[2] = c.u32()?;
        }

        let mut extra_a = Vec::new();
        if clip_type >= 5 {
            let count = c.count(4)?;
            extra_a.reserve(count);
            for _ in 0..count {
                extra_a.push(c.u32()?);
            }
        }

        let mut text = String::new();
        let mut text_entries = Vec::new();
        if clip_type >= 6 {
            let count = c.count(8)?;
            text_entries.reserve(count);
            for _ in 0..count {
                let time = c.f32()?;
                let offset = c.u16()?;
                let length = c.u16()?;
                text_entries.push(TextEntry {
                    time,
                    offset,
                    length,
                });
            }
            text = c.string()?;
        }

        c.finish()?;
        Ok(Self {
            clip_type,
            tracks,
            times,
            keys,
            duration,
            setup,
            extra_a,
            text,
            text_entries,
        })
    }

    /// The text an entry points at.
    #[must_use]
    pub fn entry_text(&self, entry: &TextEntry) -> &str {
        let start = entry.offset as usize;
        let end = start.saturating_add(entry.length as usize);
        self.text.get(start..end).unwrap_or_default()
    }

    /// The index, inside one track's own `times` (sorted), of the last key at or before `t`.
    /// The clip's time array holds one run per track, each starting over.
    #[must_use]
    fn segment(times: &[f32], t: f32) -> Option<usize> {
        times
            .iter()
            .take_while(|time| **time <= t)
            .count()
            .checked_sub(1)
    }

    /// Sample one track at `t` (0 to 1 of the duration).
    ///
    /// With `looping`, the segment from the last key wraps to the first (`[rtsmuseum]`); without
    /// it, a time outside the keys holds the nearest key's value.
    #[must_use]
    pub fn sample_track(&self, track: &Track, t: f32) -> Option<[f32; 4]> {
        self.sample_track_mode(track, t, false)
    }

    /// Sample one track, choosing whether the clip loops.
    #[must_use]
    pub fn sample_track_mode(&self, track: &Track, t: f32, looping: bool) -> Option<[f32; 4]> {
        let range = track.range()?;
        let keys = self.keys.get(range.clone())?;
        let times = self.times.get(range)?;
        let first = keys.first()?;
        if keys.len() == 1 {
            return Some(first.value);
        }
        let last_index = keys.len().checked_sub(1)?;
        let last_time = times.get(last_index).copied()?;

        // The last key is the wrap point when looping: past it the curve runs to the first key one
        // duration later.
        if t > last_time {
            if looping {
                let span = (1.0 - last_time) + times.first().copied().unwrap_or(0.0);
                let u = if span > f32::EPSILON {
                    (t - last_time) / span
                } else {
                    1.0
                };
                return Some(hermite(
                    keys.get(last_index)?.value,
                    keys.get(last_index)?.tangent,
                    first.value,
                    first.tangent,
                    span,
                    u.clamp(0.0, 1.0),
                ));
            }
            return Some(keys.get(last_index)?.value);
        }

        let (index, u) = match Self::segment(times, t) {
            Some(index) if index < last_index => {
                let start = times.get(index).copied().unwrap_or(0.0);
                let end = times.get(index + 1).copied().unwrap_or(start);
                let span = end - start;
                let u = if span > f32::EPSILON {
                    (t - start) / span
                } else {
                    0.0
                };
                (index, u)
            }
            Some(_) => (last_index, 1.0),
            None => (0, 0.0),
        };

        let key = keys.get(index)?;
        if index == last_index || u <= 0.0 {
            return Some(key.value);
        }
        let next = keys.get(index + 1)?;
        let start = times.get(index).copied().unwrap_or(0.0);
        let end = times.get(index + 1).copied().unwrap_or(start);
        let span = end - start;
        Some(hermite(
            key.value,
            key.tangent,
            next.value,
            next.tangent,
            span,
            u.clamp(0.0, 1.0),
        ))
    }

    /// Sample every track whose bone ref is `bone_hash` (the CRC-32 of the bone's name),
    /// returning the position and rotation.
    #[must_use]
    pub fn sample_bone(&self, bone_hash: u32, t: f32, looping: bool) -> BoneSample {
        let mut out = BoneSample::default();
        for track in self.tracks.iter().filter(|t| t.bone_id == bone_hash) {
            match track.kind {
                KIND_POSITION => {
                    if let Some(value) = self.sample_track_mode(track, t, looping) {
                        out.position = Some([value[0], value[1], value[2]]);
                    }
                }
                KIND_ROTATION => {
                    if let Some(value) = self.sample_track_mode(track, t, looping) {
                        // Stored with w negated.
                        out.rotation = Some(crate::math::normalize_quaternion([
                            value[0], value[1], value[2], -value[3],
                        ]));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// A bone's local transform: position and a unit rotation quaternion `x y z w` (`w` already
/// un-negated). The level crossfades happen at; world matrices must not be blended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalPose {
    /// Position relative to the parent.
    pub pos: [f32; 3],
    /// Rotation relative to the parent.
    pub rot: [f32; 4],
}

impl Default for LocalPose {
    fn default() -> Self {
        Self {
            pos: [0.0; 3],
            rot: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// Which tracks of one clip drive which pose of one skeleton, resolved once so that a frame does
/// not search the track list per bone. Build it with [`Clip::bind`] and reuse it for every frame of
/// the same pair; it also holds the skeleton's bind locals for the bones no track moves.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipBinding {
    poses: Vec<BoundPose>,
    /// Tracks whose bone hash names no pose of the skeleton (speech clips carry a head subset;
    /// other figures' clips carry more).
    pub unbound_tracks: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BoundPose {
    bind: LocalPose,
    position: Option<u32>,
    rotation: Option<u32>,
}

impl ClipBinding {
    /// Poses of the skeleton this binding covers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.poses.len()
    }

    /// Whether the skeleton had no pose.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.poses.is_empty()
    }

    /// Poses no track moves.
    #[must_use]
    pub fn still_poses(&self) -> usize {
        self.poses
            .iter()
            .filter(|p| p.position.is_none() && p.rotation.is_none())
            .count()
    }
}

impl Clip {
    /// Resolve this clip's tracks against a skeleton, by the bones' name hashes. When a clip holds
    /// two tracks of one kind for a bone the later one counts, as in [`Clip::sample_bone`].
    #[must_use]
    pub fn bind(&self, skeleton: &Skeleton) -> ClipBinding {
        let mut by_hash: HashMap<u32, Vec<usize>> = HashMap::with_capacity(skeleton.len());
        let mut poses: Vec<BoundPose> = (0..skeleton.len())
            .map(|pose| {
                if let Some(hash) = skeleton.hash_of_pose(pose) {
                    by_hash.entry(hash).or_default().push(pose);
                }
                BoundPose {
                    bind: bind_local_pose(skeleton, pose),
                    position: None,
                    rotation: None,
                }
            })
            .collect();
        let mut unbound_tracks = 0;
        for (index, track) in self.tracks.iter().enumerate() {
            let Some(targets) = by_hash.get(&track.bone_id) else {
                unbound_tracks += 1;
                continue;
            };
            let index = u32::try_from(index).ok();
            for pose in targets {
                let Some(bound) = poses.get_mut(*pose) else {
                    continue;
                };
                match track.kind {
                    KIND_POSITION => bound.position = index,
                    KIND_ROTATION => bound.rotation = index,
                    _ => {}
                }
            }
        }
        ClipBinding {
            poses,
            unbound_tracks,
        }
    }

    /// The local pose of every bound skeleton pose at `t`, the fraction of the duration. The caller
    /// wraps the time of a looping clip (`seconds / duration` modulo 1); a `t` outside `0..=1` is
    /// clamped here. `looping` selects the wrap segment from the last key to the first.
    #[must_use]
    pub fn sample_locals(&self, binding: &ClipBinding, t: f32, looping: bool) -> Vec<LocalPose> {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        binding
            .poses
            .iter()
            .map(|bound| {
                let sample = |index: Option<u32>| {
                    let track = self.tracks.get(usize::try_from(index?).ok()?)?;
                    self.sample_track_mode(track, t, looping)
                };
                let mut out = bound.bind;
                if let Some(v) = sample(bound.position) {
                    out.pos = [v[0], v[1], v[2]];
                }
                if let Some(v) = sample(bound.rotation) {
                    // Stored with w negated.
                    out.rot = normalize_quaternion([v[0], v[1], v[2], -v[3]]);
                }
                out
            })
            .collect()
    }
}

/// The bind local transform of a pose as position and quaternion.
pub(crate) fn bind_local_pose(skeleton: &Skeleton, pose: usize) -> LocalPose {
    let m = skeleton.bind_local(pose).unwrap_or_else(identity);
    LocalPose {
        pos: [m[0][3], m[1][3], m[2][3]],
        rot: normalize_quaternion(quaternion_of([
            [m[0][0], m[0][1], m[0][2]],
            [m[1][0], m[1][1], m[1][2]],
            [m[2][0], m[2][1], m[2][2]],
        ])),
    }
}

/// Blend two local poses, bone by bone: `t = 0` is `a`, `t = 1` is `b`. Positions are lerped,
/// rotations lerped along the shorter arc and renormalised. A bone only one side has keeps it.
#[must_use]
pub fn blend(a: &[LocalPose], b: &[LocalPose], t: f32) -> Vec<LocalPose> {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (0..a.len().max(b.len()))
        .map(|index| match (a.get(index), b.get(index)) {
            (Some(a), Some(b)) => blend_one(a, b, t),
            (Some(only), None) | (None, Some(only)) => *only,
            (None, None) => LocalPose::default(),
        })
        .collect()
}

fn blend_one(a: &LocalPose, b: &LocalPose, t: f32) -> LocalPose {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    let dot: f32 = a.rot.iter().zip(b.rot.iter()).map(|(x, y)| x * y).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let mut rot = [0.0f32; 4];
    for (slot, (x, y)) in rot.iter_mut().zip(a.rot.iter().zip(b.rot.iter())) {
        *slot = lerp(*x, y * sign);
    }
    LocalPose {
        pos: [
            lerp(a.pos[0], b.pos[0]),
            lerp(a.pos[1], b.pos[1]),
            lerp(a.pos[2], b.pos[2]),
        ],
        rot: normalize_quaternion(rot),
    }
}

/// What a clip has for one bone at a time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoneSample {
    /// The bone's local position, when the clip has a position track for it.
    pub position: Option<[f32; 3]>,
    /// The bone's local rotation, when the clip has a rotation track for it.
    pub rotation: Option<[f32; 4]>,
}

/// A cubic Hermite segment in `u` over `[0, 1]` with tangents per unit of normalised time.
fn hermite(p0: [f32; 4], m0: [f32; 4], p1: [f32; 4], m1: [f32; 4], span: f32, u: f32) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for ((((slot, a0), a1), t0), t1) in out.iter_mut().zip(p0).zip(p1).zip(m0).zip(m1) {
        let a = 2.0 * (a0 - a1) + span * (t0 + t1);
        let b = 3.0 * (a1 - a0) - span * (2.0 * t0 + t1);
        let c = span * t0;
        let d = a0;
        *slot = ((a * u + b) * u + c) * u + d;
    }
    out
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

    fn straight_line() -> Clip {
        // Two keys, value 0 at t=0 and 1 at t=1, no tangents: the cubic collapses to a straight
        // line, so sampling at the middle must give 0.5.
        Clip {
            clip_type: 2,
            tracks: vec![Track {
                first_key: 0,
                key_count: 2,
                kind: KIND_POSITION,
                bone_id: 7,
            }],
            times: vec![0.0, 1.0],
            keys: vec![
                Key {
                    value: [0.0; 4],
                    tangent: [0.0; 4],
                },
                Key {
                    value: [1.0; 4],
                    tangent: [0.0; 4],
                },
            ],
            duration: 1.0,
            setup: [0; 3],
            extra_a: Vec::new(),
            text: String::new(),
            text_entries: Vec::new(),
        }
    }

    #[test]
    fn a_two_key_curve_interpolates_linearly_without_tangents() {
        let clip = straight_line();
        let track = clip.tracks.first().expect("one track");
        let mid = clip.sample_track(track, 0.5).expect("a value");
        assert!((mid[0] - 0.5).abs() < 1e-5, "{mid:?}");
    }

    #[test]
    fn before_the_first_key_and_after_the_last_one_the_value_holds() {
        let clip = straight_line();
        let track = clip.tracks.first().expect("one track");
        assert_eq!(clip.sample_track(track, -1.0).map(|v| v[0]), Some(0.0));
        assert_eq!(clip.sample_track(track, 2.0).map(|v| v[0]), Some(1.0));
    }

    #[test]
    fn tangent_slopes_bend_the_curve() {
        let mut clip = straight_line();
        if let Some(key) = clip.keys.first_mut() {
            key.tangent = [3.0; 4];
        }
        let track = clip.tracks.first().expect("one track");
        let mid = clip.sample_track(track, 0.5).expect("a value");
        // a = 2(0-1) + 3 = 1, b = 3 - 6 = -3, c = 3, d = 0 -> ((0.5 - 3) * 0.5 + 3) * 0.5 = 0.875.
        assert!((mid[0] - 0.875).abs() < 1e-4, "{mid:?}");
    }

    #[test]
    fn each_track_is_searched_in_its_own_run_of_times() {
        let mut clip = straight_line();
        // A second track whose keys fall elsewhere than the first one's.
        clip.tracks.push(Track {
            first_key: 2,
            key_count: 3,
            kind: KIND_POSITION,
            bone_id: 8,
        });
        clip.times.extend([0.0, 0.2, 1.0]);
        clip.keys.extend([0.0, 10.0, 20.0].map(|v| Key {
            value: [v; 4],
            tangent: [0.0; 4],
        }));
        let track = clip.tracks.get(1).expect("the second track");
        // Half way between its keys at 0.2 and 1.0; the first track's keys are at 0 and 1.
        let mid = clip.sample_track(track, 0.6).expect("a value");
        assert!((mid[0] - 15.0).abs() < 1e-4, "{mid:?}");
    }
    #[test]
    fn blending_takes_the_shorter_arc() {
        let a = LocalPose {
            pos: [0.0; 3],
            rot: [0.0, 0.0, 0.0, 1.0],
        };
        // The same rotation written with the opposite sign must not pass through zero.
        let b = LocalPose {
            pos: [2.0, 0.0, 0.0],
            rot: [0.0, 0.0, 0.0, -1.0],
        };
        let mid = blend(&[a], &[b], 0.5);
        assert_eq!(mid[0].pos, [1.0, 0.0, 0.0]);
        assert_eq!(mid[0].rot, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(blend(&[a], &[b], 0.0)[0], a);
        assert_eq!(blend(&[a], &[], 0.7), vec![a]);
    }

    #[test]
    fn a_binding_follows_the_name_hash_and_counts_what_it_misses() {
        let skeleton = Skeleton {
            magic: crate::skeleton::SKELETON_MAGIC,
            version: 2,
            poses: vec![crate::skeleton::BindPose {
                points: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
                words: [-1, 0, 0, 0],
            }],
            bones: vec![crate::skeleton::Bone {
                hash: 7,
                animation_id: 0,
                name: "root".to_string(),
                children: Vec::new(),
            }],
            tail: Vec::new(),
        };
        let mut clip = straight_line();
        clip.tracks.push(Track {
            first_key: 0,
            key_count: 2,
            kind: KIND_POSITION,
            bone_id: 99,
        });
        let binding = clip.bind(&skeleton);
        assert_eq!((binding.len(), binding.unbound_tracks), (1, 1));
        assert_eq!(binding.still_poses(), 0);
        let mid = clip.sample_locals(&binding, 0.5, false);
        assert!((mid[0].pos[0] - 0.5).abs() < 1e-5);
        // Outside 0..1 the time is clamped: the caller wraps.
        assert_eq!(clip.sample_locals(&binding, 3.0, true)[0].pos[0], 1.0);
        assert_eq!(clip.sample_locals(&binding, f32::NAN, true)[0].pos[0], 0.0);
        let empty = Clip {
            tracks: Vec::new(),
            ..clip
        };
        assert_eq!(empty.bind(&skeleton).still_poses(), 1);
    }

    #[test]
    fn a_rotation_is_stored_with_w_negated() {
        let mut clip = straight_line();
        clip.tracks = vec![Track {
            first_key: 0,
            key_count: 1,
            kind: KIND_ROTATION,
            bone_id: 3,
        }];
        clip.times = vec![0.0];
        clip.keys = vec![Key {
            value: [0.0, 0.0, 0.0, -1.0],
            tangent: [0.0; 4],
        }];
        let sample = clip.sample_bone(3, 0.0, false);
        assert_eq!(sample.rotation, Some([0.0, 0.0, 0.0, 1.0]));
    }
}
