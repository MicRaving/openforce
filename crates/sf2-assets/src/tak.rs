// SPDX-License-Identifier: GPL-3.0-or-later
//! `.tak` cutscene camera takes: one `<Take>` of a source (camera) track and a target (look-at)
//! track, each a list of keyframes.
//!
//! A `.tak` is XML, not a binary container, and the Gold install ships 1,253 of them: 45 in
//! `base\script\dialogcameratakes\` (the dialog cameras a speaker/listener pair uses) and the rest
//! in `<map>\camera\` folders of the campaign maps. The shape is fixed in the whole retail corpus:
//!
//! ```xml
//! <Takes>
//!     <Take Name="CS_04_Take03">
//!         <SourceTrack Type="1" Resolution="10" Acceleration="0">
//!             <KeyFrame>
//!                 <Position x="558.03320" y="56.80369" z="421.10028" />
//!                 <Time Value="0.00000" />
//!                 <FoV Value="0.80000" />
//!                 <UpVector Value="0.00000000" />
//!             </KeyFrame>
//!         </SourceTrack>
//!         <TargetTrack Type="3" ScriptTag="SQStalker_Stalker1NoShadow" RelRotation="0" />
//!     </Take>
//! </Takes>
//! ```
//!
//! # The engine's reader
//!
//! `src: 0x00786800 [decomp]` builds a take from the `<Take>` element: it reads the name, then a
//! source and a target track. Per track it reads `Type`, `Resolution`, `Acceleration`, `ScriptTag`
//! and `RelRotation` through the element's attribute map (`src: 0x00786800 [decomp]`; the words
//! are at `0x00B72F9C`–`0x00B73008`). `Type` selects the track class
//! (`src: 0x00785F10 [decomp]`, one virtual constructor per value):
//!
//! | `Type` | class | vtable | constructor |
//! |---|---|---|---|
//! | 0 | `CVisCameraTrackFixedPosition` | `0x00B73694` | `0x0078DEE0` |
//! | 1 | `CVisCameraTrackInterpolated` | `0x00B73634` | `0x0078D3D0` |
//! | 2 | `CVisCameraTrackJumpCut` | `0x00B735DC` | `0x0078CAE0` |
//! | 3 | `CVisCameraTrackScriptTag` | `0x00B73584` | `0x0078C880` |
//!
//! (The classes are the ones the vtable's RTTI names: `src: 0x00BAFA84` → `0x00CABC90` for the
//! type-3 vtable, and so on; `src: 0x0078D420 [decomp]` is the `Acceleration` setter, which stores
//! the integer unchanged.)
//!
//! The keyframes are read **positionally, not by name** (`src: 0x007860F0 [decomp]`): every
//! `<KeyFrame>` is walked as `Position` (attributes `x`, `y`, `z`) → next sibling's `Value` (the
//! time) → next sibling's `Value` (the field of view) → an optional next sibling's `Value` (the up
//! angle). That is why the words `Position`, `Time`, `FoV` and `UpVector` never appear as strings
//! in the executable. The `Value` read for the up angle is multiplied by `0.01745329238474369`
//! (`src: 0x007860F0 [decomp]`), i.e. the file stores **degrees** and the track keeps radians; the
//! sound (field-of-view) values are radians already (the corpus' non-default values run
//! 0.55–1.20).
//!
//! # The interpolation the engine uses, and what this module samples
//!
//! A type-1 track is a uniform cubic **B-spline** over four consecutive keys: the evaluator
//! (`src: 0x00914DB0 [decomp]`) builds `t³/6`, `t²/6`, `t/6` and combines them with the coefficient
//! table at `0x00CB7780`–`0x00CB77BC`, which is exactly the B-spline basis
//! (`(-1,3,-3,1)`, `(3,-6,3,0)`, `(-3,0,3,0)`, `(1,4,1,0)` over 6). `Resolution` (10 in every file
//! that carries it) and `Acceleration` (`0`, or a raw integer in two Faith in Destiny maps) precompute
//! that spline (`src: 0x0078D600 [decomp]` reads the acceleration field and the key spacing).
//!
//! **This module samples linearly**, at the authored times, because the engine's end-point
//! handling (the phantom control points a uniform B-spline needs) is not read; the linear sampler
//! passes through every authored key, which is what a cutscene author sees. The B-spline is an
//! open item of `SF2-ASSETS-TAK`; the parsed `Resolution`/`Acceleration` are kept for it.
//!
//! A type-0 track keeps its position at the latest key and ramps only the field of view and the
//! up angle to the next key (`src: 0x0078CCC0 [decomp]`, whose two ramps call the linear
//! `0x0078E530`); its keys are offsets from the script entity it names. A type-2 track is a
//! **jump cut** with the same evaluator. A type-3 track has no keys at all: its position is the
//! script entity's own position. `Take::camera_at` therefore answers from the file alone only
//! when both tracks carry keys; a script-tag-only track is the caller's to resolve against the
//! world (`SF2-ASSETS-TAK`).
//!
//! Every number keeps the file's own spelling ([`Num`]), so [`Takes::write`] reproduces every
//! parsed file byte for byte, including the two spellings in the corpus (five decimals in the
//! `cs_` takes, eight elsewhere). Attributes are kept in file order, including ones this reader
//! does not name; an element it does not know is a [`Error::UnknownElement`], never a silent drop.

use std::fmt;

/// The largest number of takes one file may hold. The corpus' maximum is one.
pub const MAX_TAKES: usize = 64;
/// The largest number of keyframes one track may hold. The corpus' maximum is 31 per track.
pub const MAX_KEYS: usize = 4096;
/// The largest number of attributes one element may hold. The corpus' maximum is five.
pub const MAX_ATTRIBUTES: usize = 32;
/// The longest take name, script tag or attribute value accepted, in bytes.
pub const MAX_TEXT: usize = 1024;

/// Everything that can go wrong while reading a `.tak`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A fixed word of the format is missing.
    Expected {
        /// Byte offset where the word was expected.
        at: usize,
        /// The word the format requires there.
        expected: &'static str,
    },
    /// An element is missing an attribute the format requires.
    Missing {
        /// Byte offset of the element's tag.
        at: usize,
        /// The attribute.
        attribute: &'static str,
    },
    /// An element this reader does not know. Refused rather than dropped.
    UnknownElement {
        /// Byte offset of the tag.
        at: usize,
        /// The tag's name.
        tag: String,
    },
    /// A count is above what this reader allows.
    TooMany {
        /// Byte offset of the count.
        at: usize,
        /// What was being counted.
        what: &'static str,
        /// The count it reached.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// A number attribute does not parse.
    BadNumber {
        /// Byte offset of the attribute value.
        at: usize,
        /// The value as written.
        text: String,
    },
    /// A name is not UTF-8 in a file this reader must hand out as text.
    NotUtf8 {
        /// Byte offset of the bytes.
        at: usize,
    },
    /// Bytes after `</Takes>` that are not whitespace.
    Trailing {
        /// Byte offset of the first one.
        at: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Expected { at, expected } => write!(f, "at {at}: expected {expected}"),
            Self::Missing { at, attribute } => write!(f, "at {at}: missing {attribute}"),
            Self::UnknownElement { at, tag } => write!(f, "at {at}: unknown element <{tag}>"),
            Self::TooMany {
                at,
                what,
                count,
                limit,
            } => write!(f, "at {at}: {count} {what} above the limit {limit}"),
            Self::BadNumber { at, text } => write!(f, "at {at}: bad number {text:?}"),
            Self::NotUtf8 { at } => write!(f, "at {at}: text is not UTF-8"),
            Self::Trailing { at } => write!(f, "at {at}: bytes after </Takes>"),
        }
    }
}

impl std::error::Error for Error {}

/// Result of a `.tak` parse step.
pub type Result<T> = std::result::Result<T, Error>;

/// One number exactly as the file spells it, with its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Num {
    /// The value, parsed from [`Num::text`].
    pub value: f64,
    /// The spelling the file used (`"0.80000001"`, `"0.80000"`), reproduced by the writer.
    pub text: String,
}

impl Num {
    /// A number with the canonical eight-decimal spelling, for a take built in code.
    #[must_use]
    pub fn new(value: f64) -> Self {
        Self {
            value,
            text: format!("{value:.8}"),
        }
    }

    /// Parse one number attribute, keeping its spelling.
    fn parse(text: &str, at: usize) -> Result<Self> {
        let value = text.trim().parse::<f64>().map_err(|_| Error::BadNumber {
            at,
            text: text.to_string(),
        })?;
        Ok(Self {
            value,
            text: text.to_string(),
        })
    }
}

impl From<f64> for Num {
    fn from(value: f64) -> Self {
        Self::new(value)
    }
}

/// One element's attributes, in file order, known and unknown alike.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attrs {
    pairs: Vec<(String, String)>,
}

impl Attrs {
    /// Every pair, in file order.
    #[must_use]
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// The value of an attribute.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Add one pair (the parser, the builders and the tests).
    fn push(&mut self, name: String, value: String) {
        self.pairs.push((name, value));
    }
}

/// The leading whitespace of the lines one element writes, kept exactly as it was read.
///
/// The corpus is almost all four spaces per level, but 15 Faith in Destiny files were hand-edited
/// with tabs on some lines and three files end with other whitespace, so the writer cannot compute
/// the indentation and produce the same bytes. Each element therefore carries its own prefixes;
/// a take built in code uses [`TakeLayout::default`] and [`TrackLayout::default`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeLayout {
    /// Before `<Take`.
    pub open: String,
    /// Before `</Take>`.
    pub close: String,
    /// Before `<SourceTrack`.
    pub source: String,
    /// Before `<TargetTrack`.
    pub target: String,
}

impl Default for TakeLayout {
    fn default() -> Self {
        Self {
            open: "    ".to_string(),
            close: "    ".to_string(),
            source: "        ".to_string(),
            target: "        ".to_string(),
        }
    }
}

/// A keyframe's line prefixes (see [`TakeLayout`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLayout {
    /// Before `<KeyFrame`.
    pub open: String,
    /// Before `<Position`.
    pub position: String,
    /// Before `<Time`.
    pub time: String,
    /// Before `<FoV`.
    pub fov: String,
    /// Before `<UpVector`.
    pub up: String,
    /// Before `</KeyFrame>`.
    pub close: String,
}

impl Default for KeyLayout {
    fn default() -> Self {
        Self {
            open: "            ".to_string(),
            position: "                ".to_string(),
            time: "                ".to_string(),
            fov: "                ".to_string(),
            up: "                ".to_string(),
            close: "            ".to_string(),
        }
    }
}

/// What a track's `Type` names (the class constructors of `src: 0x00785F10 [decomp]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    /// `0`: `CVisCameraTrackFixedPosition` — the position is held at the latest key and the
    /// field of view/up angle ramp to the next one (`src: 0x0078CCC0 [decomp]`).
    FixedPosition,
    /// `1`: a B-spline through the keys (sampled linearly here, see the module docs).
    Interpolated,
    /// `2`: `CVisCameraTrackJumpCut` — the same held evaluator as type 0, a hard cut per key.
    JumpCut,
    /// `3`: the script entity's own position; no keys.
    ScriptTag,
    /// A `Type` this reader has not seen in the corpus; kept as written.
    Other(u32),
}

impl TrackKind {
    fn number(self) -> u32 {
        match self {
            Self::FixedPosition => 0,
            Self::Interpolated => 1,
            Self::JumpCut => 2,
            Self::ScriptTag => 3,
            Self::Other(value) => value,
        }
    }

    fn from_number(value: u32) -> Self {
        match value {
            0 => Self::FixedPosition,
            1 => Self::Interpolated,
            2 => Self::JumpCut,
            3 => Self::ScriptTag,
            other => Self::Other(other),
        }
    }
}

/// One `<KeyFrame>` of a track.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyFrame {
    /// The camera/target position, already in the file's coordinate space (world units, or an
    /// offset from the track's script tag when `RelRotation`/`ScriptTag` say so).
    pub position: [Num; 3],
    /// The key's time, in seconds from the start of the take.
    pub time: Num,
    /// The field of view, in radians.
    pub fov: Num,
    /// The up angle, in **degrees as authored**; `None` when the element omits it.
    pub up: Option<Num>,
    /// The whitespace of this keyframe's lines, exactly as read.
    pub layout: KeyLayout,
}

impl KeyFrame {
    /// A key with no up angle and the canonical spellings.
    #[must_use]
    pub fn new(position: [f64; 3], time: f64, fov: f64) -> Self {
        Self {
            position: position.map(Num::new),
            time: Num::new(time),
            fov: Num::new(fov),
            up: None,
            layout: KeyLayout::default(),
        }
    }

    /// The same key with an up angle in degrees.
    #[must_use]
    pub fn with_up(mut self, degrees: f64) -> Self {
        self.up = Some(Num::new(degrees));
        self
    }

    /// The up angle in radians, as the track keeps it.
    #[must_use]
    pub fn up_radians(&self) -> Option<f64> {
        self.up
            .as_ref()
            .map(|up| up.value.to_radians())
            .filter(|radians| radians.is_finite())
    }
}

/// One track: the camera's source or the look-at target.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// Every attribute in file order (`Type`, `Resolution`, `Acceleration`, `ScriptTag`,
    /// `RelRotation` and anything else the file carries).
    pub attrs: Attrs,
    /// The keyframes, in file order (times are non-decreasing in the whole corpus).
    pub keys: Vec<KeyFrame>,
    /// The element closed as `<TargetTrack … />` with no body.
    pub empty: bool,
    /// The whitespace before this track's closing tag, exactly as read.
    pub close_indent: String,
}

impl Track {
    /// A track of the given kind with no keys.
    #[must_use]
    pub fn new(kind: TrackKind) -> Self {
        let mut attrs = Attrs::default();
        attrs.push("Type".to_string(), kind.number().to_string());
        Self {
            attrs,
            keys: Vec::new(),
            empty: false,
            close_indent: "        ".to_string(),
        }
    }

    /// Add one attribute, in order.
    #[must_use]
    pub fn with_attr(mut self, name: &str, value: &str) -> Self {
        self.attrs.push(name.to_string(), value.to_string());
        self
    }

    /// Add one key.
    #[must_use]
    pub fn with_key(mut self, key: KeyFrame) -> Self {
        self.keys.push(key);
        self
    }

    /// The kind `Type` names, `None` when the track has no `Type`.
    #[must_use]
    pub fn kind(&self) -> Option<TrackKind> {
        self.attrs
            .get("Type")
            .and_then(|text| text.trim().parse::<u32>().ok())
            .map(TrackKind::from_number)
    }

    /// The script entity this track hangs on, when it names one.
    #[must_use]
    pub fn script_tag(&self) -> Option<&str> {
        self.attrs.get("ScriptTag")
    }

    /// Whether the key positions are relative to the script entity's rotation.
    #[must_use]
    pub fn relative_rotation(&self) -> bool {
        self.attrs
            .get("RelRotation")
            .is_some_and(|text| text.trim().parse::<u32>().is_ok_and(|value| value != 0))
    }

    /// The `Resolution` attribute (10 in every corpus track that carries it).
    #[must_use]
    pub fn resolution(&self) -> Option<u32> {
        self.attrs
            .get("Resolution")
            .and_then(|text| text.trim().parse().ok())
    }

    /// The `Acceleration` attribute as the file spells it (an integer).
    #[must_use]
    pub fn acceleration(&self) -> Option<u32> {
        self.attrs
            .get("Acceleration")
            .and_then(|text| text.trim().parse().ok())
    }

    /// The last key's time, or 0 for a track without keys.
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.keys.last().map_or(0.0, |key| key.time.value).max(0.0)
    }

    /// The track's value at `seconds`.
    ///
    /// * fixed position and jump cut: the position of the latest key at or before `seconds`,
    ///   held; the field of view and the up angle ramp linearly to the next key
    ///   (`src: 0x0078CCC0 [decomp]`, whose two ramps call the linear `0x0078E530`);
    /// * interpolated: linear between the neighbouring keys (the engine's B-spline is not
    ///   sampled yet, see the module docs), clamped at both ends;
    /// * script tag, unknown type, or no keys: `None` — there is nothing in the file to sample.
    #[must_use]
    pub fn sample(&self, seconds: f64) -> Option<Sample> {
        match self.kind()? {
            TrackKind::FixedPosition | TrackKind::JumpCut => self.held(seconds),
            TrackKind::Interpolated => self.interpolated(seconds),
            TrackKind::ScriptTag | TrackKind::Other(_) => None,
        }
    }

    /// A key as a plain sample.
    fn value(key: &KeyFrame) -> Sample {
        let [x, y, z] = &key.position;
        Sample {
            position: [x.value, y.value, z.value],
            fov: key.fov.value,
            up: key.up_radians().unwrap_or(0.0),
        }
    }

    /// The held sampler of the fixed-position and jump-cut classes (`src: 0x0078CCC0 [decomp]`).
    fn held(&self, seconds: f64) -> Option<Sample> {
        let first = self.keys.first()?;
        if first.time.value >= seconds {
            return Some(Self::value(first));
        }
        let mut current = first;
        let mut next = None;
        for key in self.keys.iter().skip(1) {
            if key.time.value <= seconds {
                current = key;
            } else {
                next = Some(key);
                break;
            }
        }
        let mut sample = Self::value(current);
        if let Some(next) = next {
            let from = current.time.value;
            let span = next.time.value - from;
            let fraction = if span > 0.0 {
                (seconds - from) / span
            } else {
                1.0
            };
            sample.fov = lerp(current.fov.value, next.fov.value, fraction);
            sample.up = lerp(
                current.up_radians().unwrap_or(0.0),
                next.up_radians().unwrap_or(0.0),
                fraction,
            );
        }
        Some(sample)
    }

    /// This crate's linear sampler for the interpolated class.
    fn interpolated(&self, seconds: f64) -> Option<Sample> {
        let first = self.keys.first()?;
        if first.time.value >= seconds {
            return Some(Self::value(first));
        }
        let mut previous = first;
        for key in self.keys.iter().skip(1) {
            let to = key.time.value;
            if seconds < to {
                let from = previous.time.value;
                let span = to - from;
                let fraction = if span > 0.0 {
                    (seconds - from) / span
                } else {
                    1.0
                };
                let a = Self::value(previous);
                let b = Self::value(key);
                let [ax, ay, az] = a.position;
                let [bx, by, bz] = b.position;
                return Some(Sample {
                    position: [
                        lerp(ax, bx, fraction),
                        lerp(ay, by, fraction),
                        lerp(az, bz, fraction),
                    ],
                    fov: lerp(a.fov, b.fov, fraction),
                    up: lerp(a.up, b.up, fraction),
                });
            }
            previous = key;
        }
        Some(Self::value(previous))
    }
}

fn lerp(from: f64, to: f64, fraction: f64) -> f64 {
    from + (to - from) * fraction
}

/// One track's value at a time: position, field of view in radians, up angle in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// The position in the track's own space.
    pub position: [f64; 3],
    /// The field of view in radians.
    pub fov: f64,
    /// The up angle in radians.
    pub up: f64,
}

/// One `<Take>`: a source track (the camera) and a target track (what it looks at).
#[derive(Debug, Clone, PartialEq)]
pub struct Take {
    /// The name from the `Name` attribute.
    pub name: String,
    /// Every `Take` attribute in file order (the corpus has only `Name`).
    pub attrs: Attrs,
    /// The camera's track.
    pub source: Track,
    /// The look-at track.
    pub target: Track,
    /// The whitespace of this take's lines, exactly as read.
    pub layout: TakeLayout,
}

impl Take {
    /// A take named `name` with no attributes besides `Name`.
    #[must_use]
    pub fn new(name: impl Into<String>, source: Track, target: Track) -> Self {
        let name = name.into();
        let mut attrs = Attrs::default();
        attrs.push("Name".to_string(), name.clone());
        Self {
            name,
            attrs,
            source,
            target,
            layout: TakeLayout::default(),
        }
    }

    /// How long the take lasts: **the source track's** last key time, the target's only as the
    /// fallback for a source without one (`SF2-CUT-TAKEDUR`).
    ///
    /// The step that advances the camera track reads the source track's own duration word and
    /// falls back to the target's only when the source's is 0 (`src: 0x007477D0 [decomp]`). The
    /// target can carry a far larger last time: `p300_westguard\camera\cs_01_take02.tak` has a
    /// source ending at 20 s and a target at 32,712.99 s (`[data]`), so the maximum of the two
    /// would hold that shot for nine hours.
    #[must_use]
    pub fn duration(&self) -> f64 {
        let source = self.source.duration();
        if source > 0.0 {
            source
        } else {
            self.target.duration()
        }
    }

    /// The camera at `seconds`: position from the source track, look-at point from the target
    /// track, field of view and up angle from the source track.
    ///
    /// `None` when either track cannot answer from the file (a script-tag-only track, an unknown
    /// `Type`, or no keys): those positions come from the world, not from the take.
    #[must_use]
    pub fn camera_at(&self, seconds: f64) -> Option<Camera> {
        let source = self.source.sample(seconds)?;
        let target = self.target.sample(seconds)?;
        Some(Camera {
            position: source.position,
            look_at: target.position,
            fov: source.fov,
            up: source.up,
        })
    }
}

/// A camera placement read from a take.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Where the camera stands, in the take's own space.
    pub position: [f64; 3],
    /// The point it looks at.
    pub look_at: [f64; 3],
    /// The field of view in radians.
    pub fov: f64,
    /// The up (roll) angle in radians.
    pub up: f64,
}

/// A whole `.tak` file.
#[derive(Debug, Clone, PartialEq)]
pub struct Takes {
    /// Every `<Take>`, in file order (one in every corpus file).
    pub takes: Vec<Take>,
    /// Any attribute the root `<Takes>` carries (none in the corpus).
    pub attrs: Attrs,
    /// The whitespace after `</Takes>`: `"\r\n"` in almost every file, empty or a run of blank
    /// lines in three, and the writer reproduces it as read.
    pub trailer: Vec<u8>,
}

impl Takes {
    /// Parse one `.tak`. Tolerant about whitespace, strict about structure: a malformed file is
    /// an error with its byte offset, never a panic and never a silent drop.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut scanner = Scanner::new(bytes);
        scanner.skip_space();
        scanner.expect("<Takes")?;
        let (attrs, empty) = scanner.attrs()?;
        let mut takes = Vec::new();
        if empty {
            scanner.skip_space();
        } else {
            loop {
                let open = scanner.indent();
                if scanner.eat("</Takes>") {
                    break;
                }
                if !scanner.starts_with("<Take") {
                    return Err(Error::Expected {
                        at: scanner.at,
                        expected: "</Takes> or <Take",
                    });
                }
                if takes.len() >= MAX_TAKES {
                    return Err(Error::TooMany {
                        at: scanner.at,
                        what: "takes",
                        count: takes.len() + 1,
                        limit: MAX_TAKES,
                    });
                }
                let take = scanner.take(open)?;
                takes.push(take);
            }
        }
        let trailer = scanner.rest().to_vec();
        if let Some(at) = trailer
            .iter()
            .position(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        {
            return Err(Error::Trailing {
                at: scanner.at + at,
            });
        }
        Ok(Self {
            takes,
            attrs,
            trailer,
        })
    }

    /// Write the file back: the canonical layout of the corpus (CRLF, four spaces per level), every
    /// number in the spelling it was read with, and the file's own trailing whitespace.
    #[must_use]
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"<Takes");
        write_attrs(&mut out, &self.attrs);
        out.extend_from_slice(b">\r\n");
        for take in &self.takes {
            write_take(&mut out, take);
        }
        out.extend_from_slice(b"</Takes>");
        out.extend_from_slice(&self.trailer);
        out
    }

    /// The take with this name.
    #[must_use]
    pub fn take(&self, name: &str) -> Option<&Take> {
        self.takes.iter().find(|take| take.name == name)
    }

    /// How many takes the file holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.takes.len()
    }

    /// Whether the file holds no take.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.takes.is_empty()
    }
}

fn write_attrs(out: &mut Vec<u8>, attrs: &Attrs) {
    for (name, value) in attrs.pairs() {
        out.push(b' ');
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b"=\"");
        out.extend_from_slice(value.as_bytes());
        out.push(b'"');
    }
}

fn write_take(out: &mut Vec<u8>, take: &Take) {
    out.extend_from_slice(take.layout.open.as_bytes());
    out.extend_from_slice(b"<Take");
    write_attrs(out, &take.attrs);
    out.extend_from_slice(b">\r\n");
    write_track(out, "SourceTrack", &take.source, &take.layout.source);
    write_track(out, "TargetTrack", &take.target, &take.layout.target);
    out.extend_from_slice(take.layout.close.as_bytes());
    out.extend_from_slice(b"</Take>\r\n");
}

fn write_track(out: &mut Vec<u8>, tag: &str, track: &Track, prefix: &str) {
    out.extend_from_slice(prefix.as_bytes());
    out.push(b'<');
    out.extend_from_slice(tag.as_bytes());
    write_attrs(out, &track.attrs);
    if track.empty {
        out.extend_from_slice(b" />\r\n");
        return;
    }
    out.extend_from_slice(b">\r\n");
    for key in &track.keys {
        write_key(out, key);
    }
    out.extend_from_slice(track.close_indent.as_bytes());
    out.extend_from_slice(b"</");
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(b">\r\n");
}

fn write_key(out: &mut Vec<u8>, key: &KeyFrame) {
    out.extend_from_slice(key.layout.open.as_bytes());
    out.extend_from_slice(b"<KeyFrame>\r\n");
    out.extend_from_slice(key.layout.position.as_bytes());
    out.extend_from_slice(b"<Position");
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        out.push(b' ');
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b"=\"");
        if let Some(num) = key.position.get(axis) {
            out.extend_from_slice(num.text.as_bytes());
        }
        out.push(b'"');
    }
    out.extend_from_slice(b" />\r\n");
    let fields: [(&str, &Num, &str); 2] = [
        ("Time", &key.time, &key.layout.time),
        ("FoV", &key.fov, &key.layout.fov),
    ];
    for (tag, num, prefix) in fields {
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(b"<");
        out.extend_from_slice(tag.as_bytes());
        out.extend_from_slice(b" Value=\"");
        out.extend_from_slice(num.text.as_bytes());
        out.extend_from_slice(b"\" />\r\n");
    }
    if let Some(up) = &key.up {
        out.extend_from_slice(key.layout.up.as_bytes());
        out.extend_from_slice(b"<UpVector Value=\"");
        out.extend_from_slice(up.text.as_bytes());
        out.extend_from_slice(b"\" />\r\n");
    }
    out.extend_from_slice(key.layout.close.as_bytes());
    out.extend_from_slice(b"</KeyFrame>\r\n");
}

/// A byte scanner over one file.
struct Scanner<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.bytes.get(self.at) {
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// The bytes from the cursor to the end.
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    /// Skip whitespace and return the part of it after the last newline — the current line's
    /// indentation, which the writer reproduces.
    fn indent(&mut self) -> String {
        let start = self.at;
        self.skip_space();
        let whitespace = self.bytes.get(start..self.at).unwrap_or_default();
        let from = whitespace
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        String::from_utf8_lossy(whitespace.get(from..).unwrap_or_default()).to_string()
    }

    fn starts_with(&self, token: &str) -> bool {
        self.bytes
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(token.as_bytes()))
    }

    /// The tag name right at the cursor (`<Name` → `Name`), for error reporting.
    fn tag_name(&self) -> String {
        let rest = self.bytes.get(self.at..).unwrap_or_default();
        let rest = rest.strip_prefix(b"<").unwrap_or(rest);
        let end = rest
            .iter()
            .position(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
            .unwrap_or(rest.len());
        String::from_utf8_lossy(rest.get(..end).unwrap_or_default()).to_string()
    }

    fn eat(&mut self, token: &str) -> bool {
        if self.starts_with(token) {
            self.at += token.len();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, token: &'static str) -> Result<()> {
        if self.eat(token) {
            Ok(())
        } else {
            Err(Error::Expected {
                at: self.at,
                expected: token,
            })
        }
    }

    /// Read attributes up to and including the tag's `>`, returning them and whether the tag was
    /// self-closing (`/>`).
    fn attrs(&mut self) -> Result<(Attrs, bool)> {
        let tag_at = self.at;
        let mut attrs = Attrs::default();
        loop {
            self.skip_space();
            if self.eat("/>") {
                return Ok((attrs, true));
            }
            if self.eat(">") {
                return Ok((attrs, false));
            }
            if attrs.pairs().len() >= MAX_ATTRIBUTES {
                return Err(Error::TooMany {
                    at: self.at,
                    what: "attributes",
                    count: attrs.pairs().len() + 1,
                    limit: MAX_ATTRIBUTES,
                });
            }
            let name_at = self.at;
            let name = self.until(b'=', "an attribute name")?;
            let name = text(name, name_at)?.trim().to_string();
            if name.is_empty() {
                return Err(Error::Expected {
                    at: tag_at,
                    expected: "an attribute name",
                });
            }
            self.skip_space();
            self.expect("\"")?;
            let value_at = self.at;
            let value = self.until(b'"', "a closing quote")?;
            let value = text(value, value_at)?.to_string();
            if value.len() > MAX_TEXT {
                return Err(Error::TooMany {
                    at: value_at,
                    what: "attribute bytes",
                    count: value.len(),
                    limit: MAX_TEXT,
                });
            }
            attrs.push(name, value);
        }
    }

    /// The bytes up to (not including) `end`, cursor moved past it.
    fn until(&mut self, end: u8, expected: &'static str) -> Result<&'a [u8]> {
        let start = self.at;
        while let Some(byte) = self.bytes.get(self.at) {
            if *byte == end {
                let slice = self.bytes.get(start..self.at).unwrap_or_default();
                self.at += 1;
                return Ok(slice);
            }
            self.at += 1;
        }
        Err(Error::Expected {
            at: start,
            expected,
        })
    }

    /// `<Take …>` … `</Take>`.
    fn take(&mut self, open: String) -> Result<Take> {
        self.expect("<Take")?;
        let (attrs, empty) = self.attrs()?;
        let name = attrs
            .get("Name")
            .ok_or(Error::Missing {
                at: self.at,
                attribute: "Name",
            })?
            .to_string();
        let mut source = None;
        let mut target = None;
        let mut source_prefix = None;
        let mut target_prefix = None;
        let close;
        if empty {
            close = TakeLayout::default().close;
        } else {
            loop {
                let prefix = self.indent();
                if self.eat("</Take>") {
                    close = prefix;
                    break;
                }
                if self.starts_with("<SourceTrack") {
                    if source.is_some() {
                        return Err(Error::Expected {
                            at: self.at,
                            expected: "one <SourceTrack> per <Take>",
                        });
                    }
                    source_prefix = Some(prefix);
                    source = Some(self.track("SourceTrack")?);
                } else if self.starts_with("<TargetTrack") {
                    if target.is_some() {
                        return Err(Error::Expected {
                            at: self.at,
                            expected: "one <TargetTrack> per <Take>",
                        });
                    }
                    target_prefix = Some(prefix);
                    target = Some(self.track("TargetTrack")?);
                } else {
                    return Err(Error::UnknownElement {
                        at: self.at,
                        tag: self.tag_name(),
                    });
                }
            }
        }
        let missing = |at: usize, attribute: &'static str| Error::Missing { at, attribute };
        let defaults = TakeLayout::default();
        Ok(Take {
            name,
            attrs,
            source: source.ok_or(missing(self.at, "SourceTrack"))?,
            target: target.ok_or(missing(self.at, "TargetTrack"))?,
            layout: TakeLayout {
                open,
                close,
                source: source_prefix.unwrap_or(defaults.source),
                target: target_prefix.unwrap_or(defaults.target),
            },
        })
    }

    /// `<SourceTrack …>` … `</SourceTrack>` (or the self-closing form).
    fn track(&mut self, tag: &'static str) -> Result<Track> {
        self.expect("<")?;
        self.expect(tag)?;
        let (attrs, empty) = self.attrs()?;
        let mut keys = Vec::new();
        let mut close_indent = String::new();
        if !empty {
            loop {
                let prefix = self.indent();
                let closing = format!("</{tag}>");
                if self.eat(&closing) {
                    close_indent = prefix;
                    break;
                }
                if !self.starts_with("<KeyFrame") {
                    return Err(Error::UnknownElement {
                        at: self.at,
                        tag: self.tag_name(),
                    });
                }
                if keys.len() >= MAX_KEYS {
                    return Err(Error::TooMany {
                        at: self.at,
                        what: "keyframes",
                        count: keys.len() + 1,
                        limit: MAX_KEYS,
                    });
                }
                keys.push(self.key_frame(prefix)?);
            }
        }
        Ok(Track {
            attrs,
            keys,
            empty,
            close_indent,
        })
    }

    /// The kind `Type` names, checked at parse time so a bad one is reported with its offset.
    fn key_frame(&mut self, open: String) -> Result<KeyFrame> {
        self.expect("<KeyFrame")?;
        let (attrs, empty) = self.attrs()?;
        if !attrs.pairs().is_empty() {
            let Some((name, _)) = attrs.pairs().first() else {
                return Err(Error::Expected {
                    at: self.at,
                    expected: "a <KeyFrame> attribute",
                });
            };
            return Err(Error::UnknownElement {
                at: self.at,
                tag: name.clone(),
            });
        }
        let mut position = None;
        let mut time = None;
        let mut fov = None;
        let mut up = None;
        let mut position_indent = String::new();
        let mut time_indent = String::new();
        let mut fov_indent = String::new();
        let mut up_indent = String::new();
        let mut close_indent = String::new();
        if !empty {
            loop {
                let prefix = self.indent();
                if self.eat("</KeyFrame>") {
                    close_indent = prefix;
                    break;
                }
                let at = self.at;
                if self.starts_with("<Position") {
                    if position.is_some() {
                        return Err(Error::Expected {
                            at,
                            expected: "one <Position> per <KeyFrame>",
                        });
                    }
                    position_indent = prefix;
                    position = Some(self.position()?);
                } else if self.starts_with("<Time") {
                    if time.is_some() {
                        return Err(Error::Expected {
                            at,
                            expected: "one <Time> per <KeyFrame>",
                        });
                    }
                    time_indent = prefix;
                    time = Some(self.value("Time")?);
                } else if self.starts_with("<FoV") {
                    if fov.is_some() {
                        return Err(Error::Expected {
                            at,
                            expected: "one <FoV> per <KeyFrame>",
                        });
                    }
                    fov_indent = prefix;
                    fov = Some(self.value("FoV")?);
                } else if self.starts_with("<UpVector") {
                    if up.is_some() {
                        return Err(Error::Expected {
                            at,
                            expected: "one <UpVector> per <KeyFrame>",
                        });
                    }
                    up_indent = prefix;
                    up = Some(self.value("UpVector")?);
                } else {
                    return Err(Error::UnknownElement {
                        at,
                        tag: self.tag_name(),
                    });
                }
            }
        }
        let missing = |at: usize, attribute: &'static str| Error::Missing { at, attribute };
        let defaults = KeyLayout::default();
        let or_default = |value: String, default: String| {
            if value.is_empty() {
                default
            } else {
                value
            }
        };
        Ok(KeyFrame {
            position: position.ok_or(missing(self.at, "Position"))?,
            time: time.ok_or(missing(self.at, "Time"))?,
            fov: fov.ok_or(missing(self.at, "FoV"))?,
            up,
            layout: KeyLayout {
                open,
                position: or_default(position_indent, defaults.position),
                time: or_default(time_indent, defaults.time),
                fov: or_default(fov_indent, defaults.fov),
                up: or_default(up_indent, defaults.up),
                close: or_default(close_indent, defaults.close),
            },
        })
    }

    /// `<Position x="…" y="…" z="…" />`.
    fn position(&mut self) -> Result<[Num; 3]> {
        self.expect("<Position")?;
        let at = self.at;
        let (attrs, empty) = self.attrs()?;
        if !empty {
            return Err(Error::Expected {
                at,
                expected: "a self-closing <Position … />",
            });
        }
        let get = |name: &'static str| -> Result<Num> {
            let value = attrs.get(name).ok_or(Error::Missing {
                at,
                attribute: name,
            })?;
            Num::parse(value, at)
        };
        Ok([get("x")?, get("y")?, get("z")?])
    }

    /// `<Time Value="…" />` and its siblings.
    fn value(&mut self, tag: &'static str) -> Result<Num> {
        self.expect("<")?;
        self.expect(tag)?;
        let at = self.at;
        let (attrs, empty) = self.attrs()?;
        if !empty {
            return Err(Error::Expected {
                at,
                expected: "a self-closing value element",
            });
        }
        let value = attrs.get("Value").ok_or(Error::Missing {
            at,
            attribute: "Value",
        })?;
        Num::parse(value, at)
    }
}

/// Bytes as text, refusing what is not UTF-8.
fn text(bytes: &[u8], at: usize) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| Error::NotUtf8 { at })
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

    /// The `cs_` spelling (five decimals) with an interpolated source and a script-tag target.
    const SAMPLE: &str = "<Takes>\r\n    <Take Name=\"CS_04_Take03\">\r\n        <SourceTrack Type=\"1\" Resolution=\"10\" Acceleration=\"0\">\r\n            <KeyFrame>\r\n                <Position x=\"558.03320\" y=\"56.80369\" z=\"421.10028\" />\r\n                <Time Value=\"0.00000\" />\r\n                <FoV Value=\"0.80000\" />\r\n            </KeyFrame>\r\n            <KeyFrame>\r\n                <Position x=\"566.00000\" y=\"60.00000\" z=\"430.00000\" />\r\n                <Time Value=\"4.00000\" />\r\n                <FoV Value=\"1.00000\" />\r\n            </KeyFrame>\r\n        </SourceTrack>\r\n        <TargetTrack Type=\"3\" ScriptTag=\"speaker\" RelRotation=\"0\" />\r\n    </Take>\r\n</Takes>\r\n";

    fn parsed() -> Takes {
        Takes::parse(SAMPLE.as_bytes()).expect("sample parses")
    }

    #[test]
    fn a_take_parses_and_writes_back_byte_for_byte() {
        let takes = parsed();
        assert_eq!(takes.len(), 1);
        let take = &takes.takes[0];
        assert_eq!(take.name, "CS_04_Take03");
        assert_eq!(take.attrs.get("Name"), Some("CS_04_Take03"));
        assert_eq!(take.source.kind(), Some(TrackKind::Interpolated));
        assert_eq!(take.source.keys.len(), 2);
        assert_eq!(take.target.kind(), Some(TrackKind::ScriptTag));
        assert!(take.target.empty);
        assert_eq!(take.target.script_tag(), Some("speaker"));
        assert!(!take.target.relative_rotation());
        assert_eq!(takes.write(), SAMPLE.as_bytes());
    }

    #[test]
    fn the_engine_spellings_and_order_survive() {
        let takes = parsed();
        let key = &takes.takes[0].source.keys[0];
        assert_eq!(key.position[0].text, "558.03320");
        assert_eq!(key.time.text, "0.00000");
        assert_eq!(key.fov.text, "0.80000");
        assert!(key.up.is_none());
        // Attributes are kept in file order, the unknown ones included.
        let mut source = takes.takes[0].source.clone();
        source.attrs.push("Future".to_string(), "1".to_string());
        let take = Take::new("X", source.clone(), takes.takes[0].target.clone());
        let built = Takes {
            takes: vec![take],
            attrs: Attrs::default(),
            trailer: b"\r\n".to_vec(),
        };
        let bytes = built.write();
        let again = Takes::parse(&bytes).expect("written take parses");
        assert_eq!(again.takes[0].source.attrs.get("Future"), Some("1"));
        assert_eq!(again.write(), bytes);
        let text = String::from_utf8(bytes).expect("utf8");
        assert!(
            text.contains(
                "<SourceTrack Type=\"1\" Resolution=\"10\" Acceleration=\"0\" Future=\"1\">"
            ),
            "{text}"
        );
    }

    #[test]
    fn an_interpolated_track_is_linear_between_its_keys_and_clamped() {
        let source = &parsed().takes[0].source;
        let at = |t: f64| source.sample(t).expect("sampled").position;
        assert_eq!(at(-5.0), [558.03320, 56.80369, 421.10028]);
        assert_eq!(at(0.0), [558.03320, 56.80369, 421.10028]);
        let middle = at(2.0);
        assert!((middle[0] - 562.0166).abs() < 1e-4, "{middle:?}");
        assert!((middle[1] - 58.401_845).abs() < 1e-4, "{middle:?}");
        assert!((middle[2] - 425.550_14).abs() < 1e-4, "{middle:?}");
        assert_eq!(at(99.0), [566.0, 60.0, 430.0]);
        let fov = source.sample(2.0).expect("sampled").fov;
        assert!((fov - 0.9).abs() < 1e-9, "{fov}");
    }

    #[test]
    fn a_jump_cut_holds_and_a_fixed_position_ramps_only_the_view() {
        let keys = [
            KeyFrame::new([0.0, 0.0, 0.0], 0.0, 0.8),
            KeyFrame::new([10.0, 0.0, 0.0], 2.0, 1.2),
        ];
        let mut jump = Track::new(TrackKind::JumpCut);
        jump.keys.extend(keys.clone());
        let at = |t: f64| jump.sample(t).expect("sampled");
        assert_eq!(at(0.0).position, [0.0, 0.0, 0.0]);
        assert_eq!(at(1.999).position, [0.0, 0.0, 0.0]);
        assert_eq!(at(2.0).position, [10.0, 0.0, 0.0]);
        assert_eq!(at(50.0).position, [10.0, 0.0, 0.0]);
        // The field of view ramps linearly to the next key (`src: 0x0078E530`).
        let fov = at(1.0).fov;
        assert!((fov - 1.0).abs() < 1e-9, "{fov}");

        let mut fixed = Track::new(TrackKind::FixedPosition);
        fixed.keys.extend(keys);
        assert_eq!(
            fixed.sample(1.0).expect("sampled").position,
            [0.0, 0.0, 0.0]
        );
        assert_eq!(
            fixed.sample(400.0).expect("sampled").position,
            [10.0, 0.0, 0.0]
        );
    }

    #[test]
    fn a_script_tag_track_gives_the_take_no_camera() {
        let take = &parsed().takes[0];
        assert!(take.camera_at(0.0).is_none());
        // Two interpolated tracks answer with the source position and the target's look-at point.
        let source = take.source.clone();
        let mut target = Track::new(TrackKind::Interpolated);
        target.keys.push(KeyFrame::new([1.0, 1.0, 1.0], 0.0, 0.8));
        let built = Take::new("X", source, target);
        let camera = built.camera_at(2.0).expect("both tracks sample");
        assert_eq!(camera.position, camera.position);
        assert_eq!(camera.look_at, [1.0, 1.0, 1.0]);
        assert!((camera.fov - 0.9).abs() < 1e-9);
    }

    #[test]
    fn the_up_angle_is_degrees_in_the_file_and_radians_in_the_track() {
        let doc = "<Takes>\r\n    <Take Name=\"U\">\r\n        <SourceTrack Type=\"1\">\r\n            <KeyFrame>\r\n                <Position x=\"0.00000000\" y=\"0.00000000\" z=\"0.00000000\" />\r\n                <Time Value=\"0.00000000\" />\r\n                <FoV Value=\"0.80000001\" />\r\n                <UpVector Value=\"30.00000000\" />\r\n            </KeyFrame>\r\n        </SourceTrack>\r\n        <TargetTrack Type=\"0\" />\r\n    </Take>\r\n</Takes>\r\n";
        let takes = Takes::parse(doc.as_bytes()).expect("parses");
        let key = &takes.takes[0].source.keys[0];
        assert_eq!(key.up.as_ref().expect("up").value, 30.0);
        let radians = key.up_radians().expect("radians");
        assert!(
            (radians - std::f64::consts::FRAC_PI_6).abs() < 1e-12,
            "{radians}"
        );
        assert_eq!(
            takes.takes[0].source.sample(0.0).expect("sampled").up,
            radians
        );
        assert_eq!(takes.write(), doc.as_bytes());
    }

    #[test]
    fn every_type_number_names_its_class_or_is_kept() {
        for (number, kind) in [
            (0, TrackKind::FixedPosition),
            (1, TrackKind::Interpolated),
            (2, TrackKind::JumpCut),
            (3, TrackKind::ScriptTag),
            (7, TrackKind::Other(7)),
        ] {
            let mut track = Track::new(kind);
            track.attrs.pairs[0].1 = number.to_string();
            assert_eq!(track.kind(), Some(kind));
        }
        let mut missing = Track::new(TrackKind::Interpolated);
        missing.attrs.pairs.clear();
        assert_eq!(missing.kind(), None);
        assert!(missing.sample(0.0).is_none());
    }

    #[test]
    fn an_unknown_element_is_refused_not_dropped() {
        let doc = "<Takes>\n  <Take Name=\"X\">\n    <SourceTrack Type=\"0\">\n      <KeyFrame>\n        <Position x=\"0\" y=\"0\" z=\"0\" />\n        <Time Value=\"0\" />\n        <FoV Value=\"0.8\" />\n        <Marker Value=\"1\" />\n      </KeyFrame>\n    </SourceTrack>\n    <TargetTrack Type=\"0\" />\n  </Take>\n</Takes>\n";
        match Takes::parse(doc.as_bytes()) {
            Err(Error::UnknownElement { tag, .. }) => assert_eq!(tag, "Marker"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_prefix_or_stray_byte_panics() {
        for end in 0..SAMPLE.len() {
            let _ = Takes::parse(&SAMPLE.as_bytes()[..end]);
        }
        for byte in [0u8, 0xFF, b'<', b'"', b'='] {
            let _ = Takes::parse(&[byte; 64]);
        }
        let mut broken = SAMPLE.as_bytes().to_vec();
        broken.truncate(SAMPLE.len() - 1);
        let _ = Takes::parse(&broken);
    }

    #[test]
    fn counts_and_trailing_bytes_are_bounded() {
        let mut doc =
            String::from("<Takes>\n  <Take Name=\"Big\">\n    <SourceTrack Type=\"1\">\n");
        for key in 0..=MAX_KEYS {
            doc.push_str(&format!(
                "      <KeyFrame>\n        <Position x=\"0\" y=\"0\" z=\"0\" />\n        <Time Value=\"{key}\" />\n        <FoV Value=\"0.8\" />\n      </KeyFrame>\n"
            ));
        }
        doc.push_str("    </SourceTrack>\n    <TargetTrack Type=\"0\" />\n  </Take>\n</Takes>\n");
        match Takes::parse(doc.as_bytes()) {
            Err(Error::TooMany { what, limit, .. }) => {
                assert_eq!((what, limit), ("keyframes", MAX_KEYS));
            }
            other => panic!("{other:?}"),
        }
        let mut trailing = SAMPLE.as_bytes().to_vec();
        trailing.extend_from_slice(b"junk");
        assert!(matches!(
            Takes::parse(&trailing),
            Err(Error::Trailing { .. })
        ));
    }

    #[test]
    fn a_built_take_writes_the_canonical_layout() {
        let source = Track::new(TrackKind::Interpolated)
            .with_attr("Resolution", "10")
            .with_attr("Acceleration", "0")
            .with_key(KeyFrame::new([1.0, 2.0, 3.0], 0.0, 0.8).with_up(0.0));
        let target =
            Track::new(TrackKind::FixedPosition).with_key(KeyFrame::new([4.0, 5.0, 6.0], 0.0, 0.8));
        let takes = Takes {
            takes: vec![Take::new("Built", source, target)],
            attrs: Attrs::default(),
            trailer: b"\r\n".to_vec(),
        };
        let bytes = String::from_utf8(takes.write()).expect("utf8");
        let expected = "<Takes>\r\n    <Take Name=\"Built\">\r\n        <SourceTrack Type=\"1\" Resolution=\"10\" Acceleration=\"0\">\r\n            <KeyFrame>\r\n                <Position x=\"1.00000000\" y=\"2.00000000\" z=\"3.00000000\" />\r\n                <Time Value=\"0.00000000\" />\r\n                <FoV Value=\"0.80000000\" />\r\n                <UpVector Value=\"0.00000000\" />\r\n            </KeyFrame>\r\n        </SourceTrack>\r\n        <TargetTrack Type=\"0\">\r\n            <KeyFrame>\r\n                <Position x=\"4.00000000\" y=\"5.00000000\" z=\"6.00000000\" />\r\n                <Time Value=\"0.00000000\" />\r\n                <FoV Value=\"0.80000000\" />\r\n            </KeyFrame>\r\n        </TargetTrack>\r\n    </Take>\r\n</Takes>\r\n";
        assert_eq!(bytes, expected);
        assert_eq!(
            Takes::parse(bytes.as_bytes()).expect("parses").write(),
            bytes.as_bytes()
        );
    }

    #[test]
    fn duration_is_the_source_tracks_last_key() {
        let take = &parsed().takes[0];
        assert_eq!(take.duration(), 4.0);
        assert_eq!(take.source.duration(), 4.0);
        assert_eq!(take.target.duration(), 0.0);
        // The target's longer last time is not the take's duration (`SF2-CUT-TAKEDUR`).
        let mut source = Track::new(TrackKind::FixedPosition)
            .with_key(KeyFrame::new([0.0; 3], 0.0, 0.8))
            .with_key(KeyFrame::new([0.0; 3], 20.0, 0.8));
        let target = Track::new(TrackKind::FixedPosition)
            .with_key(KeyFrame::new([0.0; 3], 0.0, 0.8))
            .with_key(KeyFrame::new([0.0; 3], 32_712.99, 0.8));
        let outlier = Take::new("CS_01_Take02", source.clone(), target);
        assert_eq!(outlier.duration(), 20.0);
        // A source with no key falls back to the target.
        source.keys.clear();
        assert_eq!(
            Take::new("Fallback", source, outlier.target.clone()).duration(),
            32_712.99
        );
    }

    #[test]
    fn a_file_without_a_final_newline_keeps_it_that_way() {
        let without = SAMPLE.trim_end_matches("\r\n");
        let takes = Takes::parse(without.as_bytes()).expect("parses");
        assert!(takes.trailer.is_empty());
        assert_eq!(takes.write(), without.as_bytes());
    }
}
