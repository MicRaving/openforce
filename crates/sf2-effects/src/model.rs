// SPDX-License-Identifier: GPL-3.0-or-later
//! The effect model: an `Effect` with statics, tracks and elements, each element with a link.
//!
//! The shape is the shipped XML's (`SF2\docs\spec\SF2-EFFECTS.md`, SF2-FX-XML):
//!
//! ```text
//! <Effect length setupfilename setupsourceid setuptargetid name>
//!   <Static type value/>                       the effect's constants
//!   <Track type length dim mode> <Entry .../> </Track>
//!   <Element type resource/particles/... name>
//!     <Link parent slot destinationslot world floor node aim span [impact]/>
//!     <Static .../> <Track .../> <Element .../>    an embedded sub-effect body
//!   </Element>
//! </Effect>
//! ```
//!
//! The class names in the Gold executable are the same model: `CFxNodeMaster`, `CFxNode` and one
//! `CFxNode*` per element type, `CFxTrack` with `CFxTrackFloat`/`CFxTrackVector3` (the scalar
//! `value` and the three-value `value1..3` entries), `CFxTableInterpolate*` (the key table) and
//! `CFxNodeLink` (the `<Link>`), all in the RTTI index
//! (`Rust/target/decomp/sf2/index/rtti.tsv`, `0x00CAB0B4` … `0x00CB7500`).

use crate::attrs::Attrs;

/// The attribute names this crate reads; everything else an attribute list carries is preserved.
///
/// `anim` and `skeleton` belong here although nothing uses them: exactly one shipped effect
/// (`effect_misc_dwarfhammer.xml`) carries them, both empty, left behind by the editor that wrote
/// the file. Reading them keeps them out of the "unread" report without pretending they mean
/// anything.
pub const KNOWN_EFFECT_ATTRS: &[&str] = &[
    "length",
    "setupfilename",
    "setupsourceid",
    "setuptargetid",
    "name",
    "anim",
    "skeleton",
];
/// The element attributes this crate reads.
pub const KNOWN_ELEMENT_ATTRS: &[&str] = &[
    "type",
    "resource",
    "particles",
    "name",
    "file",
    "embedded",
    "length",
    "anim",
    "range",
];
/// The track attributes this crate reads.
pub const KNOWN_TRACK_ATTRS: &[&str] = &["type", "length", "dim", "mode"];
/// The entry attributes this crate reads.
pub const KNOWN_ENTRY_ATTRS: &[&str] = &["index", "value", "value1", "value2", "value3"];
/// The link attributes this crate reads.
pub const KNOWN_LINK_ATTRS: &[&str] = &[
    "parent",
    "slot",
    "destinationslot",
    "world",
    "floor",
    "node",
    "aim",
    "span",
    "impact",
];

/// What kind of element an `<Element>` is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ElementKind {
    /// A particle emitter: `resource` is its texture, `particles` its live count.
    Emitter,
    /// A spherical light: `range` is its reach.
    Light,
    /// A camera-facing quad: `resource` is its texture.
    Billboard,
    /// A mesh drawn in the element's frame: `resource` is its model.
    Mesh,
    /// A mesh laid on the ground.
    Decal,
    /// A satellite particle around the parent.
    Satellite,
    /// An embedded sub-effect (`embedded="1"`: its body is inline; `file` names the source).
    Effect,
    /// An animated mesh with `resource` and `anim`.
    AnimatedMesh,
    /// A kind this crate does not know (the successor format has more).
    Unknown(String),
}

impl ElementKind {
    /// The kind an element's `type` attribute names.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "Emitter" => Self::Emitter,
            "Light" => Self::Light,
            "Billboard" => Self::Billboard,
            "Mesh" => Self::Mesh,
            "Decal" => Self::Decal,
            "Satellite" => Self::Satellite,
            "Effect" => Self::Effect,
            "AnimatedMesh" => Self::AnimatedMesh,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// The `type` the kind was written with.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Emitter => "Emitter",
            Self::Light => "Light",
            Self::Billboard => "Billboard",
            Self::Mesh => "Mesh",
            Self::Decal => "Decal",
            Self::Satellite => "Satellite",
            Self::Effect => "Effect",
            Self::AnimatedMesh => "AnimatedMesh",
            Self::Unknown(name) => name,
        }
    }
}

/// One `<Static type value>`: an effect- or element-level constant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Static {
    /// Every attribute, in file order.
    pub attrs: Attrs,
    /// The `type` (`SoundFilename`, `FXVersion`, …).
    pub kind: String,
    /// The `value` exactly as written (a number or a path).
    pub value: String,
}

/// The time base a track is read in (`dim`), from `TrackDim` `[BF editor]`; Gold uses the first
/// four, `Size` and `Random`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Dim {
    /// Seconds since the element began (`TrackDim.TimeElapsed`).
    TimeElapsed,
    /// The effect's progress from begin to end, `0..=1` (`TimeScaled`).
    TimeScaled,
    /// Seconds to the effect's end (`TimeRemaining`).
    TimeRemaining,
    /// Seconds since the effect began (`TimeAbsolute`).
    TimeAbsolute,
    /// The particle's own size parameter (`Size`).
    Size,
    /// The effect's power (`Power`).
    Power,
    /// A value hashed from the clock (`Random`).
    Random,
    /// A name this crate does not know.
    Unknown(String),
}

impl Dim {
    /// Parse a `dim` attribute.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "TimeElapsed" => Self::TimeElapsed,
            "TimeScaled" => Self::TimeScaled,
            "TimeRemaining" => Self::TimeRemaining,
            "TimeAbsolute" => Self::TimeAbsolute,
            "Size" => Self::Size,
            "Power" => Self::Power,
            "Random" => Self::Random,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// The name it was written with.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::TimeElapsed => "TimeElapsed",
            Self::TimeScaled => "TimeScaled",
            Self::TimeRemaining => "TimeRemaining",
            Self::TimeAbsolute => "TimeAbsolute",
            Self::Size => "Size",
            Self::Power => "Power",
            Self::Random => "Random",
            Self::Unknown(name) => name,
        }
    }
}

/// What a track does outside its own span (`mode`), the `TrackMode` enum `[BF editor]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Wraps to the start.
    Loop,
    /// Runs back and forth.
    Bounce,
    /// Holds at the ends.
    Clamp,
    /// A name this crate does not know.
    Unknown(String),
}

impl Mode {
    /// Parse a `mode` attribute.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "Loop" => Self::Loop,
            "Bounce" => Self::Bounce,
            "Clamp" => Self::Clamp,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// The name it was written with.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Loop => "Loop",
            Self::Bounce => "Bounce",
            Self::Clamp => "Clamp",
            Self::Unknown(name) => name,
        }
    }
}

/// One key of a track: `index` (in the track's `dim` unit) and one scalar or three values.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Every attribute, in file order.
    pub attrs: Attrs,
    /// The key's time or parameter value.
    pub index: f32,
    /// The scalar form: an `Entry` has `value` or `value1..3`, never both.
    pub value: Option<f32>,
    /// The three-value form.
    pub values: Option<[f32; 3]>,
}

impl Entry {
    /// The key as three values (the scalar broadcasts).
    #[must_use]
    pub fn as_vec3(&self) -> Option<[f32; 3]> {
        if let Some(values) = self.values {
            return Some(values);
        }
        self.value.map(|value| [value; 3])
    }
}

/// One curve: `type` names what it controls, `dim`/`mode` how it is read, `entries` its keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// Every attribute, in file order.
    pub attrs: Attrs,
    /// The `type` **verbatim**: Gold has names with a trailing space (`Start Size `,
    /// `Start Alpha `, `Hardness Modifier `), so a reader must not normalise them.
    pub kind_name: String,
    /// The `length` attribute: the track's span in its own dim's units.
    pub length: Option<f32>,
    /// The time base.
    pub dim: Dim,
    /// What happens outside the span.
    pub mode: Mode,
    /// The keys, in file order (not necessarily sorted: a report can check).
    pub entries: Vec<Entry>,
}

impl Track {
    /// Whether the track is a three-value track (a colour or a vector) rather than a scalar.
    #[must_use]
    pub fn is_vec3(&self) -> bool {
        self.entries.iter().any(|entry| entry.values.is_some())
    }

    /// The first and last key indices.
    #[must_use]
    pub fn span(&self) -> Option<(f32, f32)> {
        let first = self.entries.first()?.index;
        let last = self.entries.last()?.index;
        Some((first, last))
    }
}

/// One `<Link>`: where the element hangs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Every attribute, in file order.
    pub attrs: Attrs,
    /// `Source`, `Destination`, or empty (the effect's own frame).
    pub parent: String,
    /// The bone or attachment-slot name the element is drawn at, empty for the parent's origin.
    pub slot: String,
    /// The slot the element travels to, `None` when it is `"None"` or empty.
    pub destination_slot: Option<String>,
    /// `world="1"`: what the element emits stays where it was emitted.
    pub world: bool,
    /// `floor="1"`: the element is laid on the ground.
    pub floor: bool,
    /// `node="1"`.
    pub node: bool,
    /// `aim="1"`: the element points at the destination.
    pub aim: bool,
    /// `span="1"`: the element spans source and destination.
    pub span: bool,
    /// `impact="1"` (the successor format adds it; Gold has 23 of them as `0`).
    pub impact: bool,
}

/// One `<Element>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Every attribute, in file order.
    pub attrs: Attrs,
    /// What kind of element it is.
    pub kind: ElementKind,
    /// Where it hangs.
    pub link: Option<Link>,
    /// Its constants (an embedded effect carries its own, like the root effect).
    pub statics: Vec<Static>,
    /// Its tracks.
    pub tracks: Vec<Track>,
    /// Its children: the elements of an embedded sub-effect, and nested elements generally.
    pub elements: Vec<Element>,
}

impl Element {
    /// The `resource` attribute: a texture or a model, depending on the kind.
    #[must_use]
    pub fn resource(&self) -> Option<&str> {
        self.attrs.get("resource")
    }

    /// The `particles` attribute of an emitter or satellite.
    #[must_use]
    pub fn particles(&self) -> Option<u32> {
        self.attrs.u32("particles")
    }

    /// The `anim` attribute of an animated mesh.
    #[must_use]
    pub fn anim(&self) -> Option<&str> {
        self.attrs.get("anim")
    }

    /// The `range` attribute of a light.
    #[must_use]
    pub fn range(&self) -> Option<f32> {
        self.attrs.f32("range")
    }

    /// The `file` attribute of an embedded effect.
    #[must_use]
    pub fn file(&self) -> Option<&str> {
        self.attrs.get("file")
    }

    /// The `embedded` flag of an effect element: when set, its body is inline and `file` is only a
    /// note of where it came from.
    #[must_use]
    pub fn embedded(&self) -> bool {
        self.attrs.flag("embedded")
    }

    /// The named attribute, verbatim.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.attrs.get("name")
    }

    /// The element's and its children's tracks.
    pub fn walk_tracks<'a>(&'a self, out: &mut Vec<&'a Track>) {
        out.extend(self.tracks.iter());
        for child in &self.elements {
            child.walk_tracks(out);
        }
    }
}

/// One effect file.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// Every attribute of the root, in file order.
    pub attrs: Attrs,
    /// The mount path or file name the effect came from, when the caller knows it.
    pub source: Option<String>,
    /// The root's constants.
    pub statics: Vec<Static>,
    /// The root's tracks (Gold's root tracks are `Translate`/`Rotate`/`Scale`/`Anim` of the whole
    /// effect in its setup's frame).
    pub tracks: Vec<Track>,
    /// The elements.
    pub elements: Vec<Element>,
}

impl Effect {
    /// The effect's `name` attribute.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.attrs.get("name")
    }

    /// The effect's `length` attribute, in seconds.
    #[must_use]
    pub fn length(&self) -> Option<f32> {
        self.attrs.f32("length")
    }

    /// The `setupfilename`: the figure setup the effect was authored against. The shipped install
    /// does not carry these files (`SF2-EFFECTS.md`, SF2-FX-REFS), so it is a name, not a path.
    #[must_use]
    pub fn setup(&self) -> Option<&str> {
        self.attrs.get("setupfilename")
    }

    /// Every track of the effect, the root's first and then the elements' depth-first.
    #[must_use]
    pub fn tracks(&self) -> Vec<&Track> {
        let mut out: Vec<&Track> = self.tracks.iter().collect();
        for element in &self.elements {
            element.walk_tracks(&mut out);
        }
        out
    }

    /// Every element, depth-first.
    #[must_use]
    pub fn elements(&self) -> Vec<&Element> {
        fn walk<'a>(element: &'a Element, out: &mut Vec<&'a Element>) {
            out.push(element);
            for child in &element.elements {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        for element in &self.elements {
            walk(element, &mut out);
        }
        out
    }

    /// Every static, the root's first.
    #[must_use]
    pub fn statics(&self) -> Vec<&Static> {
        let mut out: Vec<&Static> = self.statics.iter().collect();
        fn walk<'a>(element: &'a Element, out: &mut Vec<&'a Static>) {
            out.extend(element.statics.iter());
            for child in &element.elements {
                walk(child, out);
            }
        }
        for element in &self.elements {
            walk(element, &mut out);
        }
        out
    }

    /// The value of a root static, by its type.
    #[must_use]
    pub fn static_value(&self, kind: &str) -> Option<&str> {
        self.statics
            .iter()
            .find(|statik| statik.kind == kind)
            .map(|statik| statik.value.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_kinds_round_trip_and_keep_unknown_names() {
        for name in [
            "Emitter",
            "Light",
            "Billboard",
            "Mesh",
            "Decal",
            "Satellite",
            "Effect",
            "AnimatedMesh",
        ] {
            assert_eq!(ElementKind::of(name).as_str(), name);
        }
        assert_eq!(
            ElementKind::of("Trail"),
            ElementKind::Unknown("Trail".to_string())
        );
    }

    #[test]
    fn dims_and_modes_are_parsed_and_named_back() {
        assert_eq!(Dim::of("TimeAbsolute"), Dim::TimeAbsolute);
        assert_eq!(Dim::of("Size").as_str(), "Size");
        assert_eq!(Mode::of("Clamp"), Mode::Clamp);
        assert_eq!(Mode::of("Loop").as_str(), "Loop");
        assert_eq!(Dim::of("Nope"), Dim::Unknown("Nope".to_string()));
    }
}
