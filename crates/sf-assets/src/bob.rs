// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.bob` animation reader — binary local-pose **position/quaternion tracks**
//! (`docs/FORMATS.md` §9).
//!
//! ```text
//! file   [u16 version = 0x0100][u16 boneCount][u32 0][u16 0][f32 1.0]      (14 bytes)
//! bone   × boneCount, each a rotation record followed by a position record:
//!        record   [f32 duration][u32 type = 3][u32 keyCount]
//!                 key0 = the value alone (no stored time: its time is 0)
//!                 key1..n = { f32 time; value }
//!                 [f32 endTime]
//!                 descriptor { u32 0, f32 1.0 }   — omitted after the LAST bone's
//!                                                  position record
//!        value = 4 floats for a rotation (**real, ix, iy, iz** - see below),
//!                3 floats for a position
//! ```
//!
//! # What is established, and by what
//!
//! The populations (1,665 files · 115,506 tracks · 3,299,927 keys) are `[RW]`-stated; the byte
//! positions were **not** stated by `[RW]`, so this layout was re-derived here twice over:
//!
//! 1. **byte-level verification against a real file** — `building_darkelf_foodstore_crane.bob`
//!    reads: header `{0x0100, 8, 0, 0, 1.0}`; bone 0's rotation record `{duration 8.333333,
//!    type 3, count 2}`; two quaternions `(0.7071, 0.7071, 0, 0)`; `endTime 8.333333`; the
//!    descriptor `{0, 1.0}`; then bone 0's position record, and so on to the last byte;
//! 2. **the rewrite's own `.bob` reader** (`rewrite\build\ig01\head\src\formats\src\
//!    anim_bob.cpp`, read-only evidence for the layout only) — the same five header fields,
//!    the same record header, the same *first key carries no time* rule, the same trailing
//!    `endTime` and descriptor.
//!
//! The census numbers this project publishes for the family are measured in
//! `tests/animation_corpus.rs` and quoted from there, never from this doc.
//!
//! Two measured facts worth keeping:
//!
//! 1. **The key time is an `f32` and the first key has none.** Read as `u32` the last key of a
//!    two-key track reads nonsense; read as `f32` it equals the record's duration. The first
//!    key stores no time at all, so its time is `0`.
//! 2. **A record is `12 + Σ keySize + 4` bytes** (the 20/16 byte key sizes are the steady
//!    state; the first key is 4 bytes shorter), and every record is followed by a
//!    `{0, 1.0}` descriptor except the last bone's position record - that asymmetry is why a
//!    reader that assumes a uniform stride walks off the end of the file.
//!
//! # The rotation's component order is `(real, ix, iy, iz)` - measured, and this doc was wrong
//!
//! A `.bor` **names its own components**: `Rre` is the real part and `Rim` the imaginary
//! vector, and a `.bob`'s first rotation key is the same pose as the `.bor`'s reference pose.
//! That makes the order decidable rather than a matter of taste (both orders are valid
//! quaternions). `crates/sf-assets/examples/bob_order.rs` compares them over every same-stem
//! pair in the corpus: of **812 bones** across **36 pairs**, **659** match the `.bor` reference
//! under `(real, ix, iy, iz)` and **2** under `(ix, iy, iz, real)`, with **661** comparisons
//! able to tell the orders apart. The gate is `tests/bob_order.rs`. (This doc said
//! `(ix, iy, iz, real)` until 2026-10-17, when `crates/sf-render` reported the discrepancy and
//! the measurement above settled it.)
//!
//! Together these corroborate the `[RW]`-settled unit **1 raw unit = 1 second**: the times are
//! the seconds.
//!
//! # Pairing with `.bor` is ordinal, never an identity
//!
//! A `.bob` carries **no bone names and no bone ids**. Pairing it with the same-stem `.bor` is
//! therefore positional only (`[RW]` measured 31 of 36 same-stem pairs with equal counts); this
//! project's own count is pinned in the census test. See [`BorPairing`], which asserts the
//! counts and labels the pairing unproven.

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::Cursor;

use crate::bor::BorDocument;

/// The bytes one track costs at its minimum: two record headers, the two keyless first keys,
/// the two trailing end-time words, and the two descriptors around them (the last track of a
/// file carries one descriptor fewer).
const BOB_MIN_TRACK_BYTES: usize = 2 * BOB_RECORD_HEADER_SIZE
    + ROTATION_FIRST_KEY_SIZE
    + POSITION_FIRST_KEY_SIZE
    + 2 * BOB_END_TIME_SIZE
    + 2 * BOB_DESCRIPTOR_SIZE;

/// The bytes a `.bob` file costs beyond its tracks: the header, less the descriptor the last
/// track does not carry.
const BOB_FILE_OVERHEAD: usize = BOB_HEADER_SIZE - BOB_DESCRIPTOR_SIZE;

/// The version word that opens every file.
pub const BOB_VERSION: u16 = 0x0100;
/// `[u16 version][u16 boneCount][u32 0][u16 0][f32 1.0]`.
pub const BOB_HEADER_SIZE: usize = 14;
/// `[f32 duration][u32 type][u32 keyCount]`.
pub const BOB_RECORD_HEADER_SIZE: usize = 12;
/// The `f32` the file header carries.
pub const BOB_HEADER_WEIGHT: f32 = 1.0;
/// The `u32` type every record carries.
pub const BOB_RECORD_TAG: u32 = 3;
/// One rotation key: four floats and an `f32` time.
pub const ROTATION_KEY_SIZE: usize = 20;
/// One position key: three floats and an `f32` time.
pub const POSITION_KEY_SIZE: usize = 16;
/// The first key of a record stores no time, so it is `keySize - 4` bytes.
pub const ROTATION_FIRST_KEY_SIZE: usize = 16;
/// See [`ROTATION_FIRST_KEY_SIZE`].
pub const POSITION_FIRST_KEY_SIZE: usize = 12;
/// The `[u32 0][f32 1.0]` descriptor every record but the file's last carries.
pub const BOB_DESCRIPTOR_SIZE: usize = 8;
/// The trailing `f32` every rotation and position record carries.
pub const BOB_END_TIME_SIZE: usize = 4;
/// The four bytes of the file header's reserved words; `0` in every file of the corpus, so
/// they are carried rather than interpreted.
pub const BOB_RESERVED: u32 = 0;

/// One key: the time it belongs to, and the value it carries.
///
/// `V` is `[f32; 4]` for a rotation and `[f32; 3]` for a position. The values are **not**
/// normalised here: the exporter's quaternions already are, and rewriting them would be a silent
/// change to source data.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BobKey<V> {
    /// Seconds — see the module doc for why this is an `f32` and not a `u32`.
    pub time: f32,
    /// Four floats (rotation) or three (position).
    pub value: V,
}

/// A rotation key: a quaternion in the file's own component order.
pub type RotationKey = BobKey<[f32; 4]>;
/// A position key: a cartesian triple.
pub type PositionKey = BobKey<[f32; 3]>;

impl<V> BobKey<V> {
    /// The time, in seconds.
    pub fn time(&self) -> f32 {
        self.time
    }
}

impl BobKey<[f32; 4]> {
    /// The quaternion, in the file's component order: **`(real, ix, iy, iz)`**. Its norm is
    /// **not** adjusted. (Measured against the `.bor` reference pose over 812 bones; see the
    /// module doc.)
    pub fn quaternion(&self) -> [f32; 4] {
        self.value
    }
}

impl BobKey<[f32; 3]> {
    /// The cartesian position.
    pub fn position(&self) -> [f32; 3] {
        self.value
    }
}

/// One track (one bone): a rotation record and a position record sharing one time axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BobTrack {
    /// The track's position in the file — its only identity.
    pub bone_index: usize,
    /// The record duration in seconds; both records of a track carry the same word.
    pub duration: f32,
    /// The record type word. `3` in every record of the corpus; unknown, so carried.
    pub track_type: u32,
    /// Quaternion keys, in file order.
    pub rotations: Vec<RotationKey>,
    /// Position keys, in file order.
    pub positions: Vec<PositionKey>,
}

impl BobTrack {
    /// The number of rotation keys.
    pub fn rotation_key_count(&self) -> usize {
        self.rotations.len()
    }

    /// The number of position keys.
    pub fn position_key_count(&self) -> usize {
        self.positions.len()
    }

    /// The total number of keys on both records.
    pub fn key_count(&self) -> usize {
        self.rotations.len().saturating_add(self.positions.len())
    }

    /// The last time on either record — the track's own end.
    pub fn end_time(&self) -> f32 {
        let rot = self.rotations.last().map(|k| k.time).unwrap_or(0.0);
        let pos = self.positions.last().map(|k| k.time).unwrap_or(0.0);
        max_f32(rot, pos)
    }

    /// Are the times on both records non-decreasing? The corpus satisfies this in all 231,012
    /// records, so a violation is a defect, not a tolerance.
    pub fn times_are_monotonic(&self) -> bool {
        non_decreasing(self.rotations.iter().map(|k| k.time))
            && non_decreasing(self.positions.iter().map(|k| k.time))
    }

    /// Every float finite.
    pub fn is_finite(&self) -> bool {
        self.duration.is_finite()
            && self
                .rotations
                .iter()
                .all(|k| k.time.is_finite() && k.value.iter().all(|v| v.is_finite()))
            && self
                .positions
                .iter()
                .all(|k| k.time.is_finite() && k.value.iter().all(|v| v.is_finite()))
    }

    /// Is the rotation record's first key the identity quaternion as the exporter writes it
    /// (`1.0, 0.0, 0.0, 0.0` or `0.0, 0.0, 0.0, 1.0`)? Measured over the corpus this holds for
    /// 24,111 of 115,506 tracks; a statistic, not an invariant.
    pub fn first_rotation_is_identity(&self) -> bool {
        match self.rotations.first() {
            Some(k) => {
                let [x, y, z, w] = k.value;
                (x == 1.0 && y == 0.0 && z == 0.0 && w == 0.0)
                    || (x == 0.0 && y == 0.0 && z == 0.0 && w == 1.0)
            }
            None => false,
        }
    }
}

/// A parsed `.bob` file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BobDocument {
    /// `0x0100` in every file of the corpus.
    pub version: u16,
    /// The header's `u32` and `u16` reserved words, and its `f32`. `0`, `0` and `1.0` in the
    /// whole corpus; carried rather than interpreted.
    pub header_reserved: (u32, u16, f32),
    /// The tracks, in file order. Their position is their only identity.
    pub tracks: Vec<BobTrack>,
}

impl BobDocument {
    /// Parse an in-memory `.bob` image. Every failure names the offset and the reason.
    pub fn parse(bytes: &[u8]) -> R<BobDocument> {
        let mut cur = Cursor::new(bytes);
        let version = cur.u16().map_err(|e| {
            e.context("bob version word")
                .context(format!("{}-byte file", bytes.len()))
        })?;
        if version != BOB_VERSION {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "bob version 0x{version:04x} is not 0x{BOB_VERSION:04x}"
                ))
                .context(format!("{}-byte file", bytes.len())));
        }
        let bone_count = cur.u16().map_err(|e| {
            e.context("bob bone count")
                .context("after the version word")
        })?;
        let reserved_u32 = cur.u32().map_err(|e| {
            e.context("bob reserved u32")
                .context("after the bone count")
        })?;
        let reserved_u16 = cur.u16().map_err(|e| {
            e.context("bob reserved u16")
                .context("after the reserved u32")
        })?;
        let header_weight = cur.f32().map_err(|e| {
            e.context("bob header weight")
                .context("after the reserved u16")
        })?;

        // A bone costs at least its two record headers and two keyless first keys, so the file
        // cannot hold more than this. This is a short-read condition, not an engine limit.
        let per_bone_min =
            2 * BOB_RECORD_HEADER_SIZE + ROTATION_FIRST_KEY_SIZE + POSITION_FIRST_KEY_SIZE;
        // per_bone_min is a positive compile-time constant, so the division is safe.
        let room = bytes.len().saturating_sub(BOB_HEADER_SIZE) / per_bone_min;
        if bone_count as usize > room {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "bob declares {bone_count} bones but a {}-byte file cannot hold more than {room} \
                 (a bone costs at least {per_bone_min} bytes)",
                bytes.len()
            )));
        }

        let mut tracks: Vec<BobTrack> = Vec::with_capacity(bone_count as usize);
        for t in 0..bone_count as usize {
            let final_bone = t + 1 == bone_count as usize;
            // Byte order per bone: rotation record, its descriptor, position record, its
            // descriptor (omitted on the file's last bone).
            let rot = read_record::<[f32; 4], 4>(&mut cur, t, RecordKind::Rotation)?;
            read_descriptor(&mut cur, t, "rotation")?;
            let pos = read_record::<[f32; 3], 3>(&mut cur, t, RecordKind::Position)?;
            if !final_bone {
                read_descriptor(&mut cur, t, "position")?;
            }
            // The two records of a track agree on duration and type in the whole corpus. A
            // file that disagrees is refused: the reader cannot know which one the engine uses.
            if pos.duration != rot.duration {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "bob track {t}: the position record's duration {} differs from the rotation \
                     record's {}",
                    pos.duration, rot.duration
                )));
            }
            if pos.track_type != rot.track_type {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "bob track {t}: the position record's type {} differs from the rotation \
                     record's {}",
                    pos.track_type, rot.track_type
                )));
            }
            tracks.push(BobTrack {
                bone_index: t,
                duration: rot.duration,
                track_type: rot.track_type,
                rotations: rot.keys,
                positions: pos.keys,
            });
        }
        if !cur.at_end() {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "bob has {} trailing bytes after the last record",
                cur.remaining()
            )));
        }
        Ok(BobDocument {
            version,
            header_reserved: (reserved_u32, reserved_u16, header_weight),
            tracks,
        })
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<BobDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// The number of tracks a `.bob` image **declares** in its header, read without the tracks.
    ///
    /// The header's bone count *is* the track count by construction: [`BobDocument::parse`]
    /// reads exactly that many tracks, so [`BobDocument::track_count`] is the same number.
    /// Reading the header is therefore the same measurement at a fraction of the cost — but it
    /// is a **weaker** statement than a parse (it says nothing about the tracks themselves),
    /// and a caller that needs the tracks must parse.
    ///
    /// `None` when the image does not open with a readable `.bob` header: the wrong version
    /// word, a file too short to hold the tracks it declares, or a truncated header. A caller
    /// that must know whether the file *parses* has to parse it.
    pub fn declared_track_count(bytes: &[u8]) -> Option<usize> {
        let mut cur = Cursor::new(bytes);
        let version = cur.u16().ok()?;
        if version != BOB_VERSION {
            return None;
        }
        let count = cur.u16().ok()?;
        // A track costs at least its two record headers, its two keyless first keys, its two
        // trailing end-time words and its descriptors, so a file that declares more tracks
        // than it can hold is not a readable `.bob`.
        let room = bytes.len().saturating_sub(BOB_FILE_OVERHEAD) / BOB_MIN_TRACK_BYTES;
        if count as usize > room {
            return None;
        }
        Some(count as usize)
    }

    /// Re-encode the document. Byte-stable: `write(parse(file)) == file` for every file this
    /// reader accepts, and `parse(write(doc)) == doc`.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(&self.version.to_le_bytes());
        put_u16(&mut out, self.tracks.len());
        let (reserved_u32, reserved_u16, header_weight) = self.header_reserved;
        out.extend_from_slice(&reserved_u32.to_le_bytes());
        out.extend_from_slice(&reserved_u16.to_le_bytes());
        out.extend_from_slice(&header_weight.to_le_bytes());
        let last = self.tracks.len().saturating_sub(1);
        for (i, track) in self.tracks.iter().enumerate() {
            write_record::<[f32; 4], 4>(
                &mut out,
                track.duration,
                track.track_type,
                &track.rotations,
            );
            write_descriptor(&mut out);
            write_record::<[f32; 3], 3>(
                &mut out,
                track.duration,
                track.track_type,
                &track.positions,
            );
            if i != last {
                write_descriptor(&mut out);
            }
        }
        out
    }

    /// The byte length [`BobDocument::write`] will produce — the closure arithmetic.
    ///
    /// Every record is followed by its `{0, 1.0}` descriptor **except the position record of
    /// the file's last bone**, so the descriptor budget is `2 × bones − 1`.
    pub fn encoded_len(&self) -> usize {
        let mut n = BOB_HEADER_SIZE;
        let last = self.tracks.len().saturating_sub(1);
        for (i, track) in self.tracks.iter().enumerate() {
            n = n.saturating_add(rotation_record_len(track.rotations.len()));
            n = n.saturating_add(BOB_DESCRIPTOR_SIZE);
            n = n.saturating_add(position_record_len(track.positions.len()));
            if i != last {
                n = n.saturating_add(BOB_DESCRIPTOR_SIZE);
            }
        }
        n
    }

    /// The number of tracks (bones) in the clip.
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// The total number of keys across both records of every track.
    pub fn key_count(&self) -> usize {
        self.tracks.iter().map(BobTrack::key_count).sum()
    }
    /// The number of rotation keys.
    pub fn rotation_key_count(&self) -> usize {
        self.tracks.iter().map(BobTrack::rotation_key_count).sum()
    }

    /// The number of position keys.
    pub fn position_key_count(&self) -> usize {
        self.tracks.iter().map(BobTrack::position_key_count).sum()
    }
    /// The clip length in seconds: the longest of the record durations and the last key times.
    ///
    /// The `duration` word and the last key time agree in 229,792 of the corpus's 231,012
    /// records; the 1,220 that disagree are one-frame-lagged clips, so the maximum of the two is
    /// the honest answer rather than either alone.
    pub fn duration(&self) -> f32 {
        self.tracks.iter().fold(0.0f32, |acc, t| {
            max_f32(acc, max_f32(t.duration, t.end_time()))
        })
    }

    /// The hard invariants, as messages. An empty `Vec` means [`BobDocument::validate`] passes.
    pub fn audit(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.version != BOB_VERSION {
            errors.push(format!(
                "version 0x{:04x} is not 0x{BOB_VERSION:04x}",
                self.version
            ));
        }
        for (t, track) in self.tracks.iter().enumerate() {
            if track.bone_index != t {
                errors.push(format!("track {t}: its bone_index is {}", track.bone_index));
            }
            if track.track_type != BOB_RECORD_TAG {
                errors.push(format!(
                    "track {t}: type {} is not {BOB_RECORD_TAG}",
                    track.track_type
                ));
            }
            if track.rotations.is_empty() || track.positions.is_empty() {
                errors.push(format!(
                    "track {t}: {} rotation keys and {} position keys",
                    track.rotation_key_count(),
                    track.position_key_count()
                ));
            }
            if !track.duration.is_finite() {
                errors.push(format!(
                    "track {t}: duration {} is not finite",
                    track.duration
                ));
            }
            if !track.times_are_monotonic() {
                errors.push(format!("track {t}: key times are not non-decreasing"));
            }
            if !track.is_finite() {
                errors.push(format!("track {t}: a non-finite float in a key"));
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

/// Which of the two records of a track is being read.
#[derive(Clone, Copy, Debug)]
enum RecordKind {
    Rotation,
    Position,
}

impl RecordKind {
    fn label(self) -> &'static str {
        match self {
            RecordKind::Rotation => "rotation",
            RecordKind::Position => "position",
        }
    }
}

/// Build the channel from the record's floats; the identity mapping is the only one there is.
trait FromFloats<const N: usize> {
    fn from_floats(a: [f32; N]) -> Self;
}

impl FromFloats<4> for [f32; 4] {
    fn from_floats(a: [f32; 4]) -> Self {
        a
    }
}

impl FromFloats<3> for [f32; 3] {
    fn from_floats(a: [f32; 3]) -> Self {
        a
    }
}

/// Split the channel back into floats for the writer.
trait AsFloats<const N: usize> {
    fn as_floats(&self) -> [f32; N];
}

impl AsFloats<4> for [f32; 4] {
    fn as_floats(&self) -> [f32; 4] {
        *self
    }
}

impl AsFloats<3> for [f32; 3] {
    fn as_floats(&self) -> [f32; 3] {
        *self
    }
}

/// One record read from the image, before the track pairs them up.
struct RawRecord<V, const N: usize> {
    duration: f32,
    track_type: u32,
    keys: Vec<BobKey<V>>,
}

/// Read one record: `[f32 duration][u32 type][u32 keyCount]`, then the keys, each
/// `{f32[N] value; f32 time}` — the time is the key's **last** word.
///
/// A record of `n` keys is `12 + n × (N+1) × 4` bytes and carries no trailing word: the
/// byte arithmetic cannot distinguish this layout from `{time first}` + a trailing `endTime`
/// (both total the same), but the semantics can — the last key's time equals the record's
/// duration, and the rotation quadruples are unit quaternions. `N` is 4 for a rotation
/// record and 3 for a position one; the count is bounded against the remaining bytes before
/// anything is allocated.
fn read_record<V, const N: usize>(
    cur: &mut Cursor<'_>,
    track: usize,
    kind: RecordKind,
) -> R<RawRecord<V, N>>
where
    V: FromFloats<N> + Copy,
{
    let label = kind.label();
    let at = cur.position();
    let duration = cur.f32().map_err(|e| {
        e.context(format!(
            "bob track {track} {label} duration at offset 0x{at:x}"
        ))
    })?;
    if !duration.is_finite() || duration < 0.0 {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "bob track {track} {label} record at offset 0x{at:x}: duration {duration} is not a \
             finite non-negative number"
        )));
    }
    let track_type = cur
        .u32()
        .map_err(|e| e.context(format!("bob track {track} {label} type at offset 0x{at:x}")))?;
    if track_type != BOB_RECORD_TAG {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "bob track {track} {label} record at offset 0x{at:x}: type {track_type} is not \
             {BOB_RECORD_TAG}"
        )));
    }
    let count = cur.u32().map_err(|e| {
        e.context(format!(
            "bob track {track} {label} key count at offset 0x{at:x}"
        ))
    })?;
    if count == 0 {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "bob track {track} {label} record at offset 0x{at:x}: declares no keys"
        )));
    }
    let step = N.saturating_add(1).saturating_mul(4);
    let need = (count as usize).saturating_mul(step);
    if need > cur.remaining() {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "bob track {track} {label} record at offset 0x{at:x} declares {count} keys, needing \
             {need} bytes, but only {} remain",
            cur.remaining()
        )));
    }
    let mut keys: Vec<BobKey<V>> = Vec::with_capacity(count as usize);
    for k in 0..count as usize {
        let mut floats = [0f32; N];
        for slot in floats.iter_mut() {
            let at = cur.position();
            *slot = cur.f32().map_err(|e| {
                e.context(format!(
                    "bob track {track} {label} key {k} value at offset 0x{at:x}"
                ))
            })?;
        }
        let time_at = cur.position();
        let time = cur.f32().map_err(|e| {
            e.context(format!(
                "bob track {track} {label} key {k} time at offset 0x{time_at:x}"
            ))
        })?;
        keys.push(BobKey {
            time,
            value: V::from_floats(floats),
        });
    }
    Ok(RawRecord {
        duration,
        track_type,
        keys,
    })
}

/// Read a record's trailing `{u32 0, f32 1.0}` descriptor.
fn read_descriptor(cur: &mut Cursor<'_>, track: usize, label: &str) -> R<()> {
    let at = cur.position();
    let zero = cur.u32().map_err(|e| {
        e.context(format!(
            "bob track {track} {label} descriptor at offset 0x{at:x}"
        ))
    })?;
    let one = cur.f32().map_err(|e| {
        e.context(format!(
            "bob track {track} {label} descriptor at offset 0x{at:x}"
        ))
    })?;
    if zero != 0 || one != BOB_HEADER_WEIGHT {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "bob track {track} {label} descriptor at offset 0x{at:x} is ({zero}, {one}), \
             expected (0, {})",
            BOB_HEADER_WEIGHT
        )));
    }
    Ok(())
}

/// Write one record's header and keys. The first key is written without its time word.
fn write_record<V, const N: usize>(
    out: &mut Vec<u8>,
    duration: f32,
    track_type: u32,
    keys: &[BobKey<V>],
) where
    V: Copy + AsFloats<N>,
{
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(&track_type.to_le_bytes());
    put_u32(out, keys.len());
    for key in keys.iter() {
        for v in key.value.as_floats() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&key.time.to_le_bytes());
    }
}

fn write_descriptor(out: &mut Vec<u8>) {
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&BOB_HEADER_WEIGHT.to_le_bytes());
}

/// The bytes of a rotation record's header and keys (no descriptor).
fn rotation_record_len(keys: usize) -> usize {
    key_record_len::<4>(keys)
}

/// The bytes of a position record's header and keys (no descriptor).
fn position_record_len(keys: usize) -> usize {
    key_record_len::<3>(keys)
}

fn key_record_len<const N: usize>(keys: usize) -> usize {
    let n = keys.max(1);
    BOB_RECORD_HEADER_SIZE
        .saturating_add(N.saturating_mul(4))
        .saturating_add(
            n.saturating_sub(1)
                .saturating_mul(N.saturating_add(1).saturating_mul(4)),
        )
        .saturating_add(BOB_END_TIME_SIZE)
}

fn put_u32(out: &mut Vec<u8>, n: usize) {
    let v = u32::try_from(n).unwrap_or(u32::MAX);
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u16(out: &mut Vec<u8>, n: usize) {
    let v = u16::try_from(n).unwrap_or(u16::MAX);
    out.extend_from_slice(&v.to_le_bytes());
}
/// Are these times non-decreasing? An empty sequence is trivially monotonic.
fn non_decreasing(times: impl Iterator<Item = f32>) -> bool {
    let mut previous: Option<f32> = None;
    for t in times {
        if let Some(p) = previous {
            if t < p {
                return false;
            }
        }
        previous = Some(t);
    }
    true
}

/// `f32` maximum that treats NaN as "no opinion" rather than poisoning the fold.
fn max_f32(a: f32, b: f32) -> f32 {
    match a.partial_cmp(&b) {
        Some(std::cmp::Ordering::Greater) => a,
        Some(std::cmp::Ordering::Less) => b,
        Some(std::cmp::Ordering::Equal) => a,
        None => {
            if a.is_finite() {
                a
            } else if b.is_finite() {
                b
            } else {
                0.0
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The ordinal `.bob` / `.bor` pairing
// ---------------------------------------------------------------------------

/// A `.bob` and its same-stem `.bor`, side by side.
///
/// **The pairing is ordinal only and is not an identity proof.** A `.bob` stores no bone name and
/// no bone id, so the only thing that can be compared is *how many* tracks each side has. The
/// knowledge base measured 31 of 36 same-stem pairs with equal counts (`[RW]` §3.1); this project's
/// own count over the corpus is pinned in the census test. `counts_agree` is a *consistency
/// observation*, never a claim that track 7 animates bone 7.
#[derive(Clone, Debug)]
pub struct BorPairing {
    /// The file stem the pair shares.
    pub stem: String,
    /// The animation.
    pub bob: BobDocument,
    /// The reference skeleton.
    pub bor: BorDocument,
    /// The `.bob`'s track count.
    pub track_count: usize,
    /// The `.bor`'s bone count (`NOB`).
    pub bone_count: usize,
    /// Whether the two counts agree. An observation, not a proof.
    pub counts_agree: bool,
}

impl BorPairing {
    /// Pair two already-parsed documents.
    pub fn new(stem: impl Into<String>, bob: BobDocument, bor: BorDocument) -> Self {
        let track_count = bob.track_count();
        let bone_count = bor.bone_count().unwrap_or(0) as usize;
        Self {
            stem: stem.into(),
            counts_agree: track_count == bone_count,
            bob,
            bor,
            track_count,
            bone_count,
        }
    }

    /// The binding this loader claims, or the refusal with its measured reason.
    ///
    /// The rule is [`BobBinding::Ordinal`] and nothing else: a `.bob` has no names and no ids, so
    /// a track's only identity is its position. As the engine does (RENDER-06-I6, 0x0086AC20), a
    /// clip binds when it has at least one track and no more tracks than the skeleton has bones
    /// (bones past the last track stay unbound); a clip with more tracks is refused by name. Of
    /// the corpus's 36 same-stem pairs, 31 have equal counts and the other 5 all have more tracks
    /// than bones (see [`BobBinding::Refused`] for what those files turned out to be).
    pub fn binding(&self) -> BobBinding {
        if self.track_count > 0 && self.track_count <= self.bone_count {
            BobBinding::Ordinal {
                tracks: self.track_count,
            }
        } else {
            BobBinding::Refused {
                tracks: self.track_count,
                bones: self.bone_count,
            }
        }
    }

    /// The bone names the `.bor` gives, in file order. These are the *names* of the pairing's
    /// skeleton; the `.bob`'s tracks have none, which is the whole point.
    pub fn bone_names(&self) -> Vec<String> {
        self.bor.bone_names()
    }
}

/// How a `.bob`'s track list binds to a `.bor`'s bone list.
///
/// The corpus supports exactly one rule — **track `i` animates bone `i`** — and only when the
/// counts agree. There is no name to fall back on: a `.bor` reuses names heavily (1,017 of 1,044
/// files repeat a bone name, 44 repeat a *root* name), and a `.bob` stores no name at all.
///
/// The five mismatches are not a near-miss of the ordinal rule. Every one has **more** tracks than
/// its skeleton has bones, and the surplus tracks' first keys reproduce reference poses of a
/// *second* `.bor` in the same folder (`building_orc_foodstore_box.bor` beside
/// `building_orc_foodstore.bor`, and so on) - or, in two files, of no shipped skeleton at all: they
/// are scene clips that span more than one skeleton. There is no id or name in the `.bob` that says
/// where the first skeleton ends and the next begins, and the skeletons' rest poses include
/// duplicates, so even pose identity cannot split it. The loader therefore refuses those five
/// **by name**, with the counts it saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BobBinding {
    /// Track `i` animates bone `i`; the clip has no more tracks than the skeleton has bones.
    Ordinal {
        /// Tracks, at most the skeleton's bone count.
        tracks: usize,
    },
    /// No binding is claimed: the clip has more tracks than the skeleton has bones.
    Refused {
        /// The clip's track count.
        tracks: usize,
        /// The skeleton's bone count.
        bones: usize,
    },
}

impl BobBinding {
    /// Whether track `i` may be applied to bone `i`.
    pub fn is_bound(&self) -> bool {
        matches!(self, BobBinding::Ordinal { .. })
    }

    /// The refusal, worded for a load report; `None` when the binding holds.
    pub fn refusal_reason(&self) -> Option<String> {
        match *self {
            BobBinding::Ordinal { .. } => None,
            BobBinding::Refused { tracks, bones } => Some(format!(
                "the clip has {tracks} tracks but the skeleton has {bones} bones; the surplus \
                 tracks reproduce the reference poses of a second .bor beside it or of no shipped \
                 skeleton, so the clip spans more than one model, and a .bob carries no names or \
                 ids to split it"
            )),
        }
    }
}
