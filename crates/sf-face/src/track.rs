// SPDX-License-Identifier: GPL-3.0-or-later
//! The lipsync track: the viseme segments speech was cut into, the prosody channels that scale
//! them, and its binary file format (`.lip`, FACE-01-03, FACE-02-04).
//!
//! ```text
//! header   "SFLIP\0\0\0"  u16 version  u16 frame_rate_hz  u32 frame_count
//!          u8 channel_count  u8 channel_id[channel_count]
//!          u16 analyzer_version  u64 source_hash  u32 segment_count
//! segments segment_count x { u32 start_frame  u32 frames  u8 class  u8 stress }   (version 3)
//!          segment_count x { u32 start_frame  u32 frames  u8 viseme }             (versions 1, 2)
//! frames   frame_count x channel_count u8 (frame-major, value / 255)
//! ```
//! Little-endian throughout. Unknown channel ids are kept (and ignored when sampling), so a newer
//! analyser's file still loads. Version 3 stores the eighteen [`Class`]es and a per-segment stress;
//! versions 1 and 2 (FACE-01) are read and mapped onto it: their eleven visemes become the coarse
//! class they name and their stress is none.
//!
//! Version 3 stores **prosody** only - jaw, emphasis and loudness. The mouth's shape curves are not
//! in the file: [`crate::synth`] makes them from the segments at load time, so tuning the pose
//! library never re-runs a conversion.

use sf_core::error::{Error, ErrorKind, R};

/// File magic.
pub const MAGIC: &[u8; 8] = b"SFLIP\0\0\0";
/// The format version this crate writes (3, FACE-02-04).
pub const VERSION: u16 = 3;
/// The most frames a track may declare: one hour at 100 Hz (the longest shipped clip is minutes).
pub const MAX_FRAMES: u32 = 360_000;
/// The most segments a track may declare.
pub const MAX_SEGMENTS: u32 = 100_000;
/// Channel id of the loudness prosody channel (ours, FACE-02-04). The other two prosody channels
/// reuse [`Channel::JawOpen`] (jaw from F1 and loudness) and [`Channel::Emphasis`].
pub const LOUDNESS_ID: u8 = 6;

/// One articulation control. The ids are the file's; never renumber.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Channel {
    /// Jaw drop (0 closed .. 1 widest).
    JawOpen = 0,
    /// Mouth corners pulled apart (EE, S).
    LipWide = 1,
    /// Lips rounded and pushed forward (OO, W, SH).
    LipRound = 2,
    /// Lips pressed together (M, B, P).
    LipClose = 3,
    /// Lower lip tucked under the upper teeth (F, V).
    LipTuck = 4,
    /// Vocal emphasis (normalised loudness peaks) for brows and head accents.
    Emphasis = 5,
}

impl Channel {
    pub const ALL: [Channel; 6] = [
        Channel::JawOpen,
        Channel::LipWide,
        Channel::LipRound,
        Channel::LipClose,
        Channel::LipTuck,
        Channel::Emphasis,
    ];

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|c| *c as u8 == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Channel::JawOpen => "jaw_open",
            Channel::LipWide => "lip_wide",
            Channel::LipRound => "lip_round",
            Channel::LipClose => "lip_close",
            Channel::LipTuck => "lip_tuck",
            Channel::Emphasis => "emphasis",
        }
    }
}

/// The mouth classes the analyser segments speech into (FACE-02-04: eighteen, against the eleven
/// FACE-01 knew). The ids are the file's; never renumber.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Class {
    /// Silence, mouth at rest.
    Rest = 0,
    /// M, B, P: lips closed.
    Mbp = 1,
    /// F, V: lower lip to the upper teeth.
    Fv = 2,
    /// TH: tongue tip between the teeth, lips relaxed.
    Th = 3,
    /// D, T, N: tongue tip at the ridge, lips relaxed.
    Tdn = 4,
    /// L: tongue tip up and forward.
    L = 5,
    /// S, Z: teeth near, lips spread a little.
    Sz = 6,
    /// SH, CH, J: teeth near, lips rounded forward.
    Sh = 7,
    /// K, G: tongue back up, jaw slightly open.
    Kg = 8,
    /// R: lips a little rounded, tongue bunched.
    R = 9,
    /// W: tightly rounded glide.
    W = 10,
    /// AA, AH: open.
    Aa = 11,
    /// AE (ash): open and spread.
    Ae = 12,
    /// EH, IH: mid open, spread.
    Eh = 13,
    /// IY: nearly closed, wide.
    Iy = 14,
    /// AO, OW: open, rounded.
    Oh = 15,
    /// UW: closed, tightly rounded.
    Uw = 16,
    /// ER, IR, UR: mid, slightly rounded, tongue bunched.
    Er = 17,
}

impl Class {
    pub const ALL: [Class; 18] = [
        Class::Rest,
        Class::Mbp,
        Class::Fv,
        Class::Th,
        Class::Tdn,
        Class::L,
        Class::Sz,
        Class::Sh,
        Class::Kg,
        Class::R,
        Class::W,
        Class::Aa,
        Class::Ae,
        Class::Eh,
        Class::Iy,
        Class::Oh,
        Class::Uw,
        Class::Er,
    ];

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|c| *c as u8 == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Class::Rest => "rest",
            Class::Mbp => "MBP",
            Class::Fv => "FV",
            Class::Th => "TH",
            Class::Tdn => "TDN",
            Class::L => "L",
            Class::Sz => "SZ",
            Class::Sh => "SH",
            Class::Kg => "KG",
            Class::R => "R",
            Class::W => "W",
            Class::Aa => "AA",
            Class::Ae => "AE",
            Class::Eh => "EH",
            Class::Iy => "IY",
            Class::Oh => "OH",
            Class::Uw => "UW",
            Class::Er => "ER",
        }
    }

    /// The class by its file label: the reverse of [`Class::label`].
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.label() == label)
    }

    /// The coarse class FACE-01's renderer and the audio-only analyser know. The tongue classes
    /// collapse onto the mouth shape they look like from outside (TH onto FV: open lips, tongue
    /// forward; TDN, L, KG and R onto DN: a relaxed, slightly open mouth).
    pub fn coarse(self) -> Viseme {
        match self {
            Class::Rest => Viseme::Rest,
            Class::Mbp => Viseme::Mbp,
            Class::Fv | Class::Th => Viseme::Fv,
            Class::Sz => Viseme::Sz,
            Class::Sh => Viseme::Sh,
            Class::Aa => Viseme::Aa,
            Class::Ae | Class::Eh | Class::Er => Viseme::Eh,
            Class::Iy => Viseme::Iy,
            Class::Oh => Viseme::Oh,
            Class::Uw | Class::W => Viseme::Uw,
            Class::Tdn | Class::L | Class::Kg | Class::R => Viseme::Dn,
        }
    }

    /// Does the mouth close for this sound (P, B, M)?
    pub fn is_closure(self) -> bool {
        self == Class::Mbp
    }

    /// Is it a sound that rounds the lips (OO, W, O, SH)?
    pub fn is_rounded(self) -> bool {
        matches!(
            self,
            Class::Oh | Class::Uw | Class::W | Class::Sh | Class::R
        )
    }
}

impl From<Viseme> for Class {
    /// The fine class an audio-only frame belongs to. Acoustics cannot tell DN apart, so the
    /// (most common) tongue-tip class stands in for it (ours, FACE-02-11).
    fn from(v: Viseme) -> Self {
        match v {
            Viseme::Rest => Class::Rest,
            Viseme::Mbp => Class::Mbp,
            Viseme::Fv => Class::Fv,
            Viseme::Sz => Class::Sz,
            Viseme::Sh => Class::Sh,
            Viseme::Aa => Class::Aa,
            Viseme::Eh => Class::Eh,
            Viseme::Iy => Class::Iy,
            Viseme::Oh => Class::Oh,
            Viseme::Uw => Class::Uw,
            Viseme::Dn => Class::Tdn,
        }
    }
}

impl From<Class> for Viseme {
    fn from(c: Class) -> Self {
        c.coarse()
    }
}

/// The mouth classes of FACE-01 (a Preston-Blair-style set), kept for the coarse path: the
/// renderer's six shapes, the audio-only analyser and version 1 and 2 tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Viseme {
    /// Silence, mouth at rest.
    Rest = 0,
    /// M, B, P: lips closed.
    Mbp = 1,
    /// F, V: lower lip to upper teeth.
    Fv = 2,
    /// S, Z, T-burst, TH: teeth near, lips spread a little.
    Sz = 3,
    /// SH, CH, J: teeth near, lips rounded forward.
    Sh = 4,
    /// AA, AH: open.
    Aa = 5,
    /// EH, AE: mid open, spread.
    Eh = 6,
    /// IY, IH: nearly closed, wide.
    Iy = 7,
    /// AO, OW: open, rounded.
    Oh = 8,
    /// UW, W: closed, tightly rounded.
    Uw = 9,
    /// D, N, L, K, G and other voiced consonant murmur: slightly open.
    Dn = 10,
}

impl Viseme {
    pub const ALL: [Viseme; 11] = [
        Viseme::Rest,
        Viseme::Mbp,
        Viseme::Fv,
        Viseme::Sz,
        Viseme::Sh,
        Viseme::Aa,
        Viseme::Eh,
        Viseme::Iy,
        Viseme::Oh,
        Viseme::Uw,
        Viseme::Dn,
    ];

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|v| *v as u8 == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Viseme::Rest => "rest",
            Viseme::Mbp => "MBP",
            Viseme::Fv => "FV",
            Viseme::Sz => "SZ",
            Viseme::Sh => "SH",
            Viseme::Aa => "AA",
            Viseme::Eh => "EH",
            Viseme::Iy => "IY",
            Viseme::Oh => "OH",
            Viseme::Uw => "UW",
            Viseme::Dn => "DN",
        }
    }
}

/// A run of frames with one mouth class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start: u32,
    pub frames: u32,
    /// The fine class (version 3).
    pub class: Class,
    /// The coarse view of [`Segment::class`], which FACE-01's readers show.
    pub viseme: Viseme,
    /// How stressed the syllable is: 0 none, 1 secondary, 2 primary (ours, from its loudness).
    pub stress: u8,
}

impl Segment {
    /// A segment of `class`; `stress` is clamped to 0..2 and `viseme` follows from the class.
    pub fn new(start: u32, frames: u32, class: Class, stress: u8) -> Self {
        Self {
            start,
            frames,
            class,
            viseme: class.coarse(),
            stress: stress.min(2),
        }
    }

    /// The frames `[start, start + frames)`.
    pub fn range(&self) -> std::ops::Range<u32> {
        self.start..self.start.saturating_add(self.frames)
    }

    /// Does the segment cover frame `f`?
    pub fn contains(&self, f: u32) -> bool {
        f >= self.start && f < self.start.saturating_add(self.frames)
    }
}

/// A lipsync track.
#[derive(Clone, Debug, PartialEq)]
pub struct LipTrack {
    pub frame_rate: u16,
    pub analyzer_version: u16,
    /// FNV-1a 64 of the clip bytes the track was made from (0 = unknown).
    pub source_hash: u64,
    /// Channel ids in file order; unknown ids are carried as raw bytes.
    pub channel_ids: Vec<u8>,
    /// `frames x channel_ids.len()` values, frame-major.
    pub values: Vec<u8>,
    pub segments: Vec<Segment>,
}

impl LipTrack {
    /// Number of frames.
    pub fn frame_count(&self) -> usize {
        if self.channel_ids.is_empty() {
            0
        } else {
            self.values.len() / self.channel_ids.len()
        }
    }

    /// Duration in seconds.
    pub fn seconds(&self) -> f32 {
        if self.frame_rate == 0 {
            0.0
        } else {
            self.frame_count() as f32 / f32::from(self.frame_rate)
        }
    }

    /// Is this a version 3 track (prosody only, shape curves made at load)? A version 1 or 2 track
    /// still carries FACE-01's six articulation channels.
    pub fn is_v3(&self) -> bool {
        self.channel_ids.contains(&LOUDNESS_ID)
    }

    /// One channel's value at frame `f` (0..1), 0 when absent.
    pub fn value(&self, channel: Channel, f: usize) -> f32 {
        self.value_id(channel as u8, f)
    }

    /// A raw channel id's value at frame `f` (0..1), 0 when absent.
    pub fn value_id(&self, id: u8, f: usize) -> f32 {
        let Some(slot) = self.channel_ids.iter().position(|&c| c == id) else {
            return 0.0;
        };
        self.values
            .get(f * self.channel_ids.len() + slot)
            .map_or(0.0, |&v| f32::from(v) / 255.0)
    }

    /// One channel at time `t` seconds, linearly interpolated; 0 outside the track.
    pub fn sample(&self, channel: Channel, t: f32) -> f32 {
        self.sample_id(channel as u8, t)
    }

    /// A raw channel id at time `t` seconds, linearly interpolated; 0 outside the track.
    pub fn sample_id(&self, id: u8, t: f32) -> f32 {
        let n = self.frame_count();
        if n == 0 || t < 0.0 || self.frame_rate == 0 {
            return 0.0;
        }
        let x = t * f32::from(self.frame_rate);
        let i = x.floor() as usize;
        if i + 1 >= n {
            return if i < n { self.value_id(id, i) } else { 0.0 };
        }
        let f = x - i as f32;
        let a = self.value_id(id, i);
        a + (self.value_id(id, i + 1) - a) * f
    }

    /// The loudness prosody channel at time `t` (v3; 0 on a version 1 or 2 track).
    pub fn loudness(&self, t: f32) -> f32 {
        self.sample_id(LOUDNESS_ID, t)
    }

    /// The fine class at time `t`, `Rest` outside every segment.
    pub fn class_at(&self, t: f32) -> Class {
        let f = (t.max(0.0) * f32::from(self.frame_rate)) as u32;
        self.segments
            .iter()
            .find(|s| s.contains(f))
            .map_or(Class::Rest, |s| s.class)
    }

    /// The coarse viseme at time `t`, `Rest` outside every segment.
    pub fn viseme_at(&self, t: f32) -> Viseme {
        self.class_at(t).coarse()
    }

    /// The segment covering time `t`, if any.
    pub fn segment_at(&self, t: f32) -> Option<&Segment> {
        let f = (t.max(0.0) * f32::from(self.frame_rate)) as u32;
        self.segments.iter().find(|s| s.contains(f))
    }

    /// Encode as a `.lip` file (always the current format version).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.segments.len() * 10 + self.values.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.frame_rate.to_le_bytes());
        out.extend_from_slice(&(self.frame_count() as u32).to_le_bytes());
        out.push(self.channel_ids.len() as u8);
        out.extend_from_slice(&self.channel_ids);
        out.extend_from_slice(&self.analyzer_version.to_le_bytes());
        out.extend_from_slice(&self.source_hash.to_le_bytes());
        out.extend_from_slice(&(self.segments.len() as u32).to_le_bytes());
        for s in &self.segments {
            out.extend_from_slice(&s.start.to_le_bytes());
            out.extend_from_slice(&s.frames.to_le_bytes());
            out.push(s.class as u8);
            out.push(s.stress.min(2));
        }
        out.extend_from_slice(&self.values);
        out
    }

    /// Decode a `.lip` file, versions 1 to 3. Every count is bounded before anything is
    /// allocated, and a version 1 or 2 segment's viseme becomes the matching fine class.
    pub fn decode(bytes: &[u8]) -> R<Self> {
        let mut r = Reader { bytes, at: 0 };
        if r.take(8)? != MAGIC {
            return Err(Error::new(ErrorKind::Parse).context("lip: bad magic"));
        }
        let version = r.u16()?;
        if !(1..=VERSION).contains(&version) {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "lip: version {version}, this build reads 1 to {VERSION}"
            )));
        }
        let frame_rate = r.u16()?;
        let frames = r.u32()?;
        if frames > MAX_FRAMES {
            return Err(Error::new(ErrorKind::Limit).context(format!("lip: {frames} frames")));
        }
        let nch = r.u8()?;
        let channel_ids = r.take(usize::from(nch))?.to_vec();
        let analyzer_version = r.u16()?;
        let source_hash = r.u64()?;
        let nseg = r.u32()?;
        if nseg > MAX_SEGMENTS {
            return Err(Error::new(ErrorKind::Limit).context(format!("lip: {nseg} segments")));
        }
        let seg_bytes = if version >= 3 { 10 } else { 9 };
        let total = (nseg as usize).checked_mul(seg_bytes);
        let Some(total) = total else {
            return Err(Error::new(ErrorKind::Limit).context("lip: segment bytes"));
        };
        if r.remaining() < total {
            return Err(Error::new(ErrorKind::Parse).context("lip: truncated segments"));
        }
        let mut segments = Vec::with_capacity(nseg as usize);
        for _ in 0..nseg {
            let start = r.u32()?;
            let len = r.u32()?;
            let id = r.u8()?;
            let (class, stress) = if version >= 3 {
                let class = Class::from_id(id).ok_or_else(|| {
                    Error::new(ErrorKind::Parse).context(format!("lip: class id {id}"))
                })?;
                (class, r.u8()?)
            } else {
                let viseme = Viseme::from_id(id).ok_or_else(|| {
                    Error::new(ErrorKind::Parse).context(format!("lip: viseme id {id}"))
                })?;
                (Class::from(viseme), 0)
            };
            // A segment must lie inside the track: bounded lengths, no overflow.
            if start > frames || len > frames || start.saturating_add(len) > frames {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "lip: segment {start}+{len} outside {frames} frames"
                )));
            }
            segments.push(Segment::new(start, len, class, stress));
        }
        let values = r.take(frames as usize * usize::from(nch))?.to_vec();
        if r.remaining() != 0 {
            return Err(Error::new(ErrorKind::Parse).context("lip: trailing bytes"));
        }
        Ok(Self {
            frame_rate,
            analyzer_version,
            source_hash,
            channel_ids,
            values,
            segments,
        })
    }
}

/// FNV-1a 64 of a byte string: the source fingerprint of a track.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let Some(end) = end else {
            return Err(Error::new(ErrorKind::Parse).context("lip: truncated"));
        };
        let s = self.bytes.get(self.at..end).unwrap_or_default();
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?.first().copied().unwrap_or(0))
    }
    fn u16(&mut self) -> R<u16> {
        let mut a = [0u8; 2];
        a.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(a))
    }
    fn u32(&mut self) -> R<u32> {
        let mut a = [0u8; 4];
        a.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(a))
    }
    fn u64(&mut self) -> R<u64> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(a))
    }
}
