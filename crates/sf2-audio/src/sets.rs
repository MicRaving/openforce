// SPDX-License-Identifier: GPL-3.0-or-later
//! The XML sound sets: `fxSoundSet`, `characterSoundSet`, `weaponSoundSet`, `atmoSet`,
//! `acknowledgements` and `trackSkipInPoints`.
//!
//! The reader is a small tolerant scanner plus a tree, not a strict XML parser, because two of the
//! shipped documents are not well-formed and the engine reads both (SF2-AUDIO-XFADE,
//! SF2-AUDIO-SKIP): `base/sound/crossfadedurationtable.xml` carries two `<targetTrack="…">`
//! pseudo-tags, and `base/sound/trackskipinpoints.xml` opens its root element twice. Anywhere the
//! engine's vocabulary is not what the data spells - an unknown element, an unknown attribute, a
//! stray tag, a second root - the reader keeps going and **reports** the text in the set's
//! `unknown` list, so a census can see it. Only a document it cannot make sense of at all (no
//! root, the wrong root, a required attribute missing, a number that is not a number, or a count
//! above the bound) is refused with an [`Error`].
//!
//! Defaults come from the readers the executable runs, not from taste:
//! `src: 0x007807F0 [decomp]` reads `volume` (1.0), `pitch` (1.0), `minFalloff` (2.0) and
//! `maxFalloff` (80.0) and inserts them when the animation sets them; `src: 0x0077DBA0 [decomp]`
//! reads a variant's `volume` (1.0), `falloffMin` (2.0), `falloffMax` (80.0) and `weight` (0) and
//! multiplies the variant's volume by the set's own `volume`; `src: 0x00741180 [decomp]` reads a
//! weapon record's `action` as exactly `hit` or anything else = missed; `src: 0x00495DE0 [decomp]`
//! drops a `<value>` below 1.

use crate::SoundPath;

/// Deepest element nesting accepted (the corpus' deepest is `characterSoundSet > animation >
/// keyframe > variant`).
pub const MAX_DEPTH: usize = 32;
/// Most elements accepted in one document (the corpus' largest is the 169 KB acknowledgement
/// table, 1,514 elements).
pub const MAX_NODES: usize = 1 << 16;
/// Most lexical tokens accepted in one document.
pub const MAX_TOKENS: usize = 1 << 20;

/// The `minFalloff` an `animation` or an `atmoSet` variant gets when the data omits it
/// (`src: 0x007807F0`, `src: 0x0077DBA0`).
pub const DEFAULT_MIN_FALLOFF: f32 = 2.0;
/// The `maxFalloff` the same readers default to.
pub const DEFAULT_MAX_FALLOFF: f32 = 80.0;
/// The `volume` an `animation` gets when the data omits it (`src: 0x007807F0`).
pub const DEFAULT_VOLUME: f32 = 1.0;
/// The `pitch` an `animation` gets when the data omits it (`src: 0x007807F0`).
pub const DEFAULT_PITCH: f32 = 1.0;

/// Everything that refuses a sound document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The root element is not the one the reader types.
    NotASet {
        /// The root the reader needs.
        expected: &'static str,
        /// The root the document carries (or `<none>`).
        found: String,
    },
    /// A required attribute or a required text is absent.
    Missing {
        /// The element.
        element: String,
        /// What it must carry (`fn`, `time`, a text path, …).
        what: &'static str,
    },
    /// A numeric attribute does not parse.
    BadNumber {
        /// The element.
        element: String,
        /// The attribute.
        attribute: String,
        /// The value as written.
        value: String,
    },
    /// A count is above the reader's bound.
    TooMany {
        /// What was counted.
        what: &'static str,
        /// The count reached.
        count: usize,
        /// The bound.
        limit: usize,
    },
    /// The tree nests deeper than [`MAX_DEPTH`].
    TooDeep {
        /// The depth reached.
        depth: usize,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotASet { expected, found } => {
                write!(f, "root <{found}>, not <{expected}>")
            }
            Self::Missing { element, what } => write!(f, "<{element}> without {what}"),
            Self::BadNumber {
                element,
                attribute,
                value,
            } => write!(f, "<{element}> {attribute}=\"{value}\" is not a number"),
            Self::TooMany { what, count, limit } => {
                write!(f, "{what}: {count} above the bound {limit}")
            }
            Self::TooDeep { depth } => write!(f, "nested {depth} levels deep"),
        }
    }
}

impl std::error::Error for Error {}

// ---------------------------------------------------------------------------------------------
// The tolerant scanner
// ---------------------------------------------------------------------------------------------

/// One tag the scanner read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The element name.
    pub name: String,
    /// Attributes in file order.
    pub attrs: Vec<(String, String)>,
    /// Whether this is a closing tag.
    pub close: bool,
    /// Whether the tag closed itself (`<x/>`).
    pub empty: bool,
}

/// What the scanner yields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// An opening, self-closing or closing tag.
    Tag(Tag),
    /// Text between tags, trimmed; empty runs are not yielded.
    Text(String),
    /// Markup that is not a tag: the shipped `targetTrack="…"` pseudo-tags, an unterminated
    /// comment or tag. Kept verbatim for the report.
    Unknown(String),
}

/// A tolerant XML scanner: tags, trimmed text, and the malformed runs kept as [`Token::Unknown`].
pub struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    tokens: usize,
}

impl<'a> Scanner<'a> {
    /// Scan one document.
    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            tokens: 0,
        }
    }

    /// Whether the document went past [`MAX_TOKENS`] (the readers turn this into an error).
    #[must_use]
    pub fn over_limit(&self) -> bool {
        self.tokens > MAX_TOKENS
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    fn at(&self) -> Option<u8> {
        self.byte(self.pos)
    }

    /// Skip ASCII whitespace; returns whether any was skipped.
    fn skip_space(&mut self) -> bool {
        let start = self.pos;
        while self
            .at()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        {
            self.pos += 1;
        }
        self.pos > start
    }

    /// Advance past the first occurrence of `needle` (inclusive), or to the end.
    fn skip_past(&mut self, needle: &[u8]) -> bool {
        let rest = self.bytes.get(self.pos..).unwrap_or_default();
        let Some(offset) = rest
            .windows(needle.len())
            .position(|window| window == needle)
        else {
            self.pos = self.bytes.len();
            return false;
        };
        self.pos += offset + needle.len();
        true
    }

    /// Consume to and including the next `>` and return the run from `start`, as [`Token::Unknown`].
    fn unknown_to_gt(&mut self, start: usize) -> Token {
        while let Some(b) = self.at() {
            self.pos += 1;
            if b == b'>' {
                break;
            }
        }
        Token::Unknown(text(self.bytes.get(start..self.pos).unwrap_or_default()))
    }

    /// The next token, or `None` at the end of the document.
    pub fn next_token(&mut self) -> Option<Token> {
        loop {
            self.skip_space();
            self.at()?;
            self.tokens += 1;
            if self.tokens > MAX_TOKENS {
                return None;
            }
            if self.at() != Some(b'<') {
                let start = self.pos;
                while self.at().is_some_and(|b| b != b'<') {
                    self.pos += 1;
                }
                let run = text(self.bytes.get(start..self.pos).unwrap_or_default());
                if run.is_empty() {
                    continue;
                }
                return Some(Token::Text(run));
            }
            let rest = self.bytes.get(self.pos..).unwrap_or_default();
            if rest.starts_with(b"<?") {
                self.skip_past(b"?>");
                continue;
            }
            if rest.starts_with(b"<!--") {
                self.skip_past(b"-->");
                continue;
            }
            if rest.starts_with(b"<![CDATA[") {
                self.pos += 9;
                let start = self.pos;
                let closed = self.skip_past(b"]]>");
                let run = text(
                    self.bytes
                        .get(start..self.pos.saturating_sub(3))
                        .unwrap_or_default(),
                );
                if closed {
                    return Some(Token::Text(run));
                }
                return Some(Token::Unknown(run));
            }
            if rest.starts_with(b"<!") {
                self.skip_past(b">");
                continue;
            }
            if rest.starts_with(b"</") {
                return Some(self.close_tag());
            }
            match rest.get(1).copied() {
                Some(b) if b.is_ascii_alphabetic() || b == b'_' => return Some(self.open_tag()),
                _ => {
                    let start = self.pos;
                    return Some(self.unknown_to_gt(start));
                }
            }
        }
    }

    fn close_tag(&mut self) -> Token {
        let start = self.pos;
        self.pos += 2;
        let name_start = self.pos;
        while self.at().is_some_and(name_byte) {
            self.pos += 1;
        }
        let name = text(self.bytes.get(name_start..self.pos).unwrap_or_default());
        self.skip_space();
        if self.at() != Some(b'>') {
            return self.unknown_to_gt(start);
        }
        self.pos += 1;
        Token::Tag(Tag {
            name,
            attrs: Vec::new(),
            close: true,
            empty: false,
        })
    }

    fn open_tag(&mut self) -> Token {
        let start = self.pos;
        self.pos += 1;
        let name_start = self.pos;
        while self.at().is_some_and(name_byte) {
            self.pos += 1;
        }
        let name = text(self.bytes.get(name_start..self.pos).unwrap_or_default());
        let mut attrs = Vec::new();
        loop {
            let space = self.skip_space();
            match self.at() {
                None => return self.unknown_to_gt(start),
                Some(b'>') => {
                    self.pos += 1;
                    return Token::Tag(Tag {
                        name,
                        attrs,
                        close: false,
                        empty: false,
                    });
                }
                Some(b'/') => {
                    if self.byte(self.pos + 1) != Some(b'>') {
                        return self.unknown_to_gt(start);
                    }
                    self.pos += 2;
                    return Token::Tag(Tag {
                        name,
                        attrs,
                        close: false,
                        empty: true,
                    });
                }
                Some(_) => {
                    // An attribute must be separated from the name by whitespace: the shipped
                    // `<targetTrack="…">` has none, and is not a tag.
                    if !space {
                        return self.unknown_to_gt(start);
                    }
                    let attribute_start = self.pos;
                    while self.at().is_some_and(attribute_byte) {
                        self.pos += 1;
                    }
                    let attribute = text(
                        self.bytes
                            .get(attribute_start..self.pos)
                            .unwrap_or_default(),
                    );
                    self.skip_space();
                    if attribute.is_empty() || self.at() != Some(b'=') {
                        return self.unknown_to_gt(start);
                    }
                    self.pos += 1;
                    self.skip_space();
                    let value = match self.at() {
                        Some(quote @ (b'"' | b'\'')) => {
                            self.pos += 1;
                            let value_start = self.pos;
                            while self.at().is_some_and(|b| b != quote) {
                                self.pos += 1;
                            }
                            if self.at().is_none() {
                                return self.unknown_to_gt(start);
                            }
                            let run =
                                text(self.bytes.get(value_start..self.pos).unwrap_or_default());
                            self.pos += 1;
                            run
                        }
                        Some(_) => {
                            let value_start = self.pos;
                            while self
                                .at()
                                .is_some_and(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'>'))
                            {
                                self.pos += 1;
                            }
                            text(self.bytes.get(value_start..self.pos).unwrap_or_default())
                        }
                        None => return self.unknown_to_gt(start),
                    };
                    attrs.push((attribute, value));
                }
            }
        }
    }
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':')
}

fn attribute_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':')
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// The tree
// ---------------------------------------------------------------------------------------------

/// One element of a document: name, attributes, text and children, in file order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// The element name.
    pub name: String,
    /// Attributes in file order.
    pub attrs: Vec<(String, String)>,
    /// The element's own text (trimmed, runs concatenated).
    pub text: String,
    /// Child elements in file order.
    pub children: Vec<Node>,
}

impl Node {
    /// The value of an attribute.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// A float attribute; `Err` when it is present but not a number.
    pub(crate) fn f32(&self, name: &str) -> Result<Option<f32>, Error> {
        match self.attr(name) {
            None => Ok(None),
            Some(raw) => parse_f32(raw).map(Some).ok_or_else(|| Error::BadNumber {
                element: self.name.clone(),
                attribute: name.to_string(),
                value: raw.to_string(),
            }),
        }
    }

    /// An integer attribute; `Err` when it is present but not a number.
    pub(crate) fn u32(&self, name: &str) -> Result<Option<u32>, Error> {
        match self.attr(name) {
            None => Ok(None),
            Some(raw) => raw.trim().parse().map(Some).map_err(|_| Error::BadNumber {
                element: self.name.clone(),
                attribute: name.to_string(),
                value: raw.to_string(),
            }),
        }
    }
}

/// A float as the game writes one: trimmed, and with a trailing C literal `f` the shipped
/// acknowledgement table carries (`volume="1.0f"`, `[data]`).
#[must_use]
pub fn parse_f32(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let without_suffix = trimmed
        .strip_suffix(['f', 'F'])
        .unwrap_or(trimmed)
        .trim_end();
    without_suffix.parse().ok()
}

/// Read one document into a tree, collecting the markup it could not use in `unknown`.
pub(crate) fn read_tree(bytes: &[u8]) -> Result<(Node, Vec<String>), Error> {
    let mut scanner = Scanner::new(bytes);
    let mut unknown = Vec::new();
    let mut stack: Vec<Node> = Vec::new();
    let mut roots: Vec<Node> = Vec::new();
    let mut nodes = 0usize;

    while let Some(token) = scanner.next_token() {
        match token {
            Token::Tag(tag) if tag.close => {
                let matches_top = stack.last().is_some_and(|node| node.name == tag.name);
                if matches_top {
                    if let Some(node) = stack.pop() {
                        attach(&mut stack, &mut roots, node);
                    }
                } else if stack.iter().any(|node| node.name == tag.name) {
                    // A stray close for a name that is open further down: pop down to it.
                    unknown.push(format!("</{}> skipped open elements", tag.name));
                    while let Some(node) = stack.pop() {
                        let done = node.name == tag.name;
                        attach(&mut stack, &mut roots, node);
                        if done {
                            break;
                        }
                    }
                } else {
                    unknown.push(format!("</{}> closes nothing", tag.name));
                }
            }
            Token::Tag(tag) => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return Err(Error::TooMany {
                        what: "elements",
                        count: nodes,
                        limit: MAX_NODES,
                    });
                }
                if stack.len() + 1 > MAX_DEPTH {
                    return Err(Error::TooDeep {
                        depth: stack.len() + 1,
                    });
                }
                let node = Node {
                    name: tag.name.clone(),
                    attrs: tag.attrs,
                    text: String::new(),
                    children: Vec::new(),
                };
                if tag.empty {
                    attach(&mut stack, &mut roots, node);
                } else {
                    stack.push(node);
                }
            }
            Token::Text(run) => match stack.last_mut() {
                Some(node) => {
                    node.text.push_str(&run);
                }
                None => unknown.push(format!("text outside the root: {run}")),
            },
            Token::Unknown(raw) => unknown.push(raw),
        }
    }
    if scanner.over_limit() {
        return Err(Error::TooMany {
            what: "tokens",
            count: scanner.tokens,
            limit: MAX_TOKENS,
        });
    }
    if !stack.is_empty() {
        let names: Vec<&str> = stack.iter().map(|node| node.name.as_str()).collect();
        unknown.push(format!("unclosed at end: {}", names.join(" > ")));
        // The shipped `trackskipinpoints.xml` opens its root a second time and closes only one of
        // the two, so the document ends inside an element; the tree keeps what it read.
        while let Some(node) = stack.pop() {
            attach(&mut stack, &mut roots, node);
        }
    }
    for extra in roots.iter().skip(1) {
        unknown.push(format!("second root <{}>", extra.name));
    }
    let Some(root) = roots.into_iter().next() else {
        return Err(Error::NotASet {
            expected: "<a sound set>",
            found: "<none>".to_string(),
        });
    };
    Ok((root, unknown))
}

fn attach(stack: &mut [Node], roots: &mut Vec<Node>, node: Node) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None => roots.push(node),
    }
}

fn expect_root(tree: &Node, expected: &'static str) -> Result<(), Error> {
    if tree.name == expected {
        Ok(())
    } else {
        Err(Error::NotASet {
            expected,
            found: tree.name.clone(),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The sets
// ---------------------------------------------------------------------------------------------

/// One weighted audio file a set names (`<variant weight="…">path</variant>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The `weight` attribute; `None` when the file does not write one.
    pub weight: Option<u32>,
    /// The audio file.
    pub path: SoundPath,
}

fn variants_of(node: &Node, unknown: &mut Vec<String>) -> Result<Vec<Variant>, Error> {
    let mut variants = Vec::new();
    for child in &node.children {
        if child.name != "variant" {
            unknown.push(format!("<{}> inside <{}>", child.name, node.name));
            continue;
        }
        if child.text.is_empty() {
            return Err(Error::Missing {
                element: "variant".to_string(),
                what: "a file path in its text",
            });
        }
        variants.push(Variant {
            weight: child.u32("weight")?,
            path: SoundPath::new(child.text.clone()),
        });
    }
    Ok(variants)
}

/// `<layer>/sound/**/fxSoundSet`: the weighted bank of one effect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FxSoundSet {
    /// The variants, in file order.
    pub variants: Vec<Variant>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

/// Read an `fxSoundSet`.
pub fn read_fx(bytes: &[u8]) -> Result<FxSoundSet, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "fxSoundSet")?;
    let variants = variants_of(&tree, &mut unknown)?;
    Ok(FxSoundSet { variants, unknown })
}

/// One `animation`: the figure animation the sounds belong to and its 3-D parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    /// The `fn` attribute: the gfx `.ska` this set is keyed by.
    pub file: SoundPath,
    /// The `minFalloff` (default [`DEFAULT_MIN_FALLOFF`]).
    pub min_falloff: f32,
    /// The `maxFalloff` (default [`DEFAULT_MAX_FALLOFF`]).
    pub max_falloff: f32,
    /// The `volume` (default [`DEFAULT_VOLUME`]).
    pub volume: f32,
    /// The `pitch` (default [`DEFAULT_PITCH`]).
    pub pitch: f32,
    /// The keyframes, in file order.
    pub keyframes: Vec<Keyframe>,
}

/// One `keyframe`: a fraction of the animation's length and the variants to play there.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// The `time` attribute, as the file writes it (a fraction of the animation's length).
    pub time: f32,
    /// The variants.
    pub variants: Vec<Variant>,
}

/// `<layer>/sound/figure_<model>.xml`: a figure's sounds, keyed by animation and keyframe.
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterSoundSet {
    /// The `version` attribute (Gold writes 2; `src: 0x007807F0` only types 2).
    pub version: Option<u32>,
    /// The animations, in file order.
    pub animations: Vec<Animation>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

impl CharacterSoundSet {
    /// The animation whose `fn` matches a path (compared as a mount key, so `./` and case do not
    /// matter).
    #[must_use]
    pub fn animation(&self, path: &str) -> Option<&Animation> {
        let key = SoundPath::new(path).key();
        self.animations
            .iter()
            .find(|animation| animation.file.key() == key)
    }

    /// The animation whose `fn` ends with a file name stem, e.g. `figure_human_worker_walk.ska`.
    #[must_use]
    pub fn animation_ending(&self, suffix: &str) -> Option<&Animation> {
        let needle = suffix.to_ascii_lowercase();
        self.animations
            .iter()
            .find(|animation| animation.file.key().ends_with(&needle))
    }
}

/// Read a `characterSoundSet`.
pub fn read_character(bytes: &[u8]) -> Result<CharacterSoundSet, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "characterSoundSet")?;
    let version = tree.u32("version")?;
    let mut animations = Vec::new();
    for child in &tree.children {
        if child.name != "animation" {
            unknown.push(format!("<{}> inside <characterSoundSet>", child.name));
            continue;
        }
        let file = child.attr("fn").ok_or_else(|| Error::Missing {
            element: "animation".to_string(),
            what: "an fn attribute",
        })?;
        let min_falloff = child.f32("minFalloff")?.unwrap_or(DEFAULT_MIN_FALLOFF);
        let max_falloff = child.f32("maxFalloff")?.unwrap_or(DEFAULT_MAX_FALLOFF);
        let volume = child.f32("volume")?.unwrap_or(DEFAULT_VOLUME);
        let pitch = child.f32("pitch")?.unwrap_or(DEFAULT_PITCH);
        let mut keyframes = Vec::new();
        for frame in &child.children {
            if frame.name != "keyframe" {
                unknown.push(format!("<{}> inside <animation>", frame.name));
                continue;
            }
            let time = frame.f32("time")?.ok_or_else(|| Error::Missing {
                element: "keyframe".to_string(),
                what: "a time attribute",
            })?;
            keyframes.push(Keyframe {
                time,
                variants: variants_of(frame, &mut unknown)?,
            });
        }
        animations.push(Animation {
            file: SoundPath::new(file),
            min_falloff,
            max_falloff,
            volume,
            pitch,
            keyframes,
        });
    }
    Ok(CharacterSoundSet {
        version,
        animations,
        unknown,
    })
}

/// The weapon material of one record. The executable's name table
/// (`src: 0x00741180 [decomp]`, 18 entries at `0x00CAB8A0`) is the order, and the index is the
/// material the combat code passes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeaponMaterial {
    /// `kWeaponMaterialTypeNone`.
    None,
    /// `kWeaponMaterialTypeSmallProjectileImpact`.
    SmallProjectileImpact,
    /// `kWeaponMaterialTypeLargeProjectileImpact`.
    LargeProjectileImpact,
    /// `kWeaponMaterialTypeSmallFireProjectileImpact`.
    SmallFireProjectileImpact,
    /// `kWeaponMaterialTypeLargeFireProjectileImpact`.
    LargeFireProjectileImpact,
    /// `kWeaponMaterialTypeSpearLance`.
    SpearLance,
    /// `kWeaponMaterialTypeSpearHalberd`.
    SpearHalberd,
    /// `kWeaponMaterialTypeSpearDagger`.
    SpearDagger,
    /// `kWeaponMaterialTypeSpearClaw`.
    SpearClaw,
    /// `kWeaponMaterialTypeHand`.
    Hand,
    /// `kWeaponMaterialTypeSpearStaff`.
    SpearStaff,
    /// `kWeaponMaterialTypeSpearClub`.
    SpearClub,
    /// `kWeaponMaterialTypeSpearHammer`.
    SpearHammer,
    /// `kWeaponMaterialTypeSpearMace`.
    SpearMace,
    /// `kWeaponMaterialTypeSpearAxe`.
    SpearAxe,
    /// `kWeaponMaterialTypeSpearSmallSword`.
    SpearSmallSword,
    /// `kWeaponMaterialTypeSpearLargeSword`.
    SpearLargeSword,
    /// `kWeaponMaterialTypeSpearJaw`.
    SpearJaw,
    /// A name outside the executable's table; kept so a mod is never silently reinterpreted.
    Unknown(String),
}

/// The executable's material table, in index order (`src: 0x00741180 [decomp]`).
pub const WEAPON_MATERIALS: [WeaponMaterial; 18] = [
    WeaponMaterial::None,
    WeaponMaterial::SmallProjectileImpact,
    WeaponMaterial::LargeProjectileImpact,
    WeaponMaterial::SmallFireProjectileImpact,
    WeaponMaterial::LargeFireProjectileImpact,
    WeaponMaterial::SpearLance,
    WeaponMaterial::SpearHalberd,
    WeaponMaterial::SpearDagger,
    WeaponMaterial::SpearClaw,
    WeaponMaterial::Hand,
    WeaponMaterial::SpearStaff,
    WeaponMaterial::SpearClub,
    WeaponMaterial::SpearHammer,
    WeaponMaterial::SpearMace,
    WeaponMaterial::SpearAxe,
    WeaponMaterial::SpearSmallSword,
    WeaponMaterial::SpearLargeSword,
    WeaponMaterial::SpearJaw,
];

impl WeaponMaterial {
    /// Read a `<kWeaponMaterialType…>` element name.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "kWeaponMaterialTypeNone" => Self::None,
            "kWeaponMaterialTypeSmallProjectileImpact" => Self::SmallProjectileImpact,
            "kWeaponMaterialTypeLargeProjectileImpact" => Self::LargeProjectileImpact,
            "kWeaponMaterialTypeSmallFireProjectileImpact" => Self::SmallFireProjectileImpact,
            "kWeaponMaterialTypeLargeFireProjectileImpact" => Self::LargeFireProjectileImpact,
            "kWeaponMaterialTypeSpearLance" => Self::SpearLance,
            "kWeaponMaterialTypeSpearHalberd" => Self::SpearHalberd,
            "kWeaponMaterialTypeSpearDagger" => Self::SpearDagger,
            "kWeaponMaterialTypeSpearClaw" => Self::SpearClaw,
            "kWeaponMaterialTypeHand" => Self::Hand,
            "kWeaponMaterialTypeSpearStaff" => Self::SpearStaff,
            "kWeaponMaterialTypeSpearClub" => Self::SpearClub,
            "kWeaponMaterialTypeSpearHammer" => Self::SpearHammer,
            "kWeaponMaterialTypeSpearMace" => Self::SpearMace,
            "kWeaponMaterialTypeSpearAxe" => Self::SpearAxe,
            "kWeaponMaterialTypeSpearSmallSword" => Self::SpearSmallSword,
            "kWeaponMaterialTypeSpearLargeSword" => Self::SpearLargeSword,
            "kWeaponMaterialTypeSpearJaw" => Self::SpearJaw,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// The element name, or the name a mod wrote.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::None => "kWeaponMaterialTypeNone",
            Self::SmallProjectileImpact => "kWeaponMaterialTypeSmallProjectileImpact",
            Self::LargeProjectileImpact => "kWeaponMaterialTypeLargeProjectileImpact",
            Self::SmallFireProjectileImpact => "kWeaponMaterialTypeSmallFireProjectileImpact",
            Self::LargeFireProjectileImpact => "kWeaponMaterialTypeLargeFireProjectileImpact",
            Self::SpearLance => "kWeaponMaterialTypeSpearLance",
            Self::SpearHalberd => "kWeaponMaterialTypeSpearHalberd",
            Self::SpearDagger => "kWeaponMaterialTypeSpearDagger",
            Self::SpearClaw => "kWeaponMaterialTypeSpearClaw",
            Self::Hand => "kWeaponMaterialTypeHand",
            Self::SpearStaff => "kWeaponMaterialTypeSpearStaff",
            Self::SpearClub => "kWeaponMaterialTypeSpearClub",
            Self::SpearHammer => "kWeaponMaterialTypeSpearHammer",
            Self::SpearMace => "kWeaponMaterialTypeSpearMace",
            Self::SpearAxe => "kWeaponMaterialTypeSpearAxe",
            Self::SpearSmallSword => "kWeaponMaterialTypeSpearSmallSword",
            Self::SpearLargeSword => "kWeaponMaterialTypeSpearLargeSword",
            Self::SpearJaw => "kWeaponMaterialTypeSpearJaw",
            Self::Unknown(name) => name,
        }
    }
}

/// What a weapon record plays for: `action="hit"`, or anything else (missed)
/// (`src: 0x00741180 [decomp]`: only an exact `hit` is the hit case).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeaponAction {
    /// `action="hit"`.
    Hit,
    /// Every other action, including a missing attribute.
    Missed,
}

impl WeaponAction {
    /// Read the `action` attribute.
    #[must_use]
    pub fn of(action: Option<&str>) -> Self {
        if action == Some("hit") {
            Self::Hit
        } else {
            Self::Missed
        }
    }
}

/// One `<kWeaponMaterialType…>` element: a material and an action with its variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeaponRecord {
    /// The material.
    pub material: WeaponMaterial,
    /// Hit or missed.
    pub action: WeaponAction,
    /// The variants.
    pub variants: Vec<Variant>,
}

/// `<layer>/sound/weapons.xml`: material × action impact sounds.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponSoundSet {
    /// The `volume` (the weapon object's own 4.0 when absent, `src: 0x00741C40 [decomp]`).
    pub volume: Option<f32>,
    /// The `min` falloff (2.0 when absent).
    pub min_falloff: Option<f32>,
    /// The `max` falloff (80.0 when absent).
    pub max_falloff: Option<f32>,
    /// The `pitchRandom` (1.0 when absent).
    pub pitch_random: Option<f32>,
    /// The records, in file order.
    pub records: Vec<WeaponRecord>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

impl WeaponSoundSet {
    /// The record for a material and an action.
    #[must_use]
    pub fn record(&self, material: &WeaponMaterial, action: WeaponAction) -> Option<&WeaponRecord> {
        self.records
            .iter()
            .find(|record| record.material == *material && record.action == action)
    }
}

/// Read a `weaponSoundSet`.
pub fn read_weapon(bytes: &[u8]) -> Result<WeaponSoundSet, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "weaponSoundSet")?;
    let volume = tree.f32("volume")?;
    let min_falloff = tree.f32("min")?;
    let max_falloff = tree.f32("max")?;
    let pitch_random = tree.f32("pitchRandom")?;
    let mut records = Vec::new();
    for child in &tree.children {
        let material = WeaponMaterial::of(&child.name);
        if let WeaponMaterial::Unknown(name) = &material {
            // The engine's table has 18 names; anything else is not a material record.
            unknown.push(format!("<{name}> inside <weaponSoundSet>"));
            continue;
        }
        let action = WeaponAction::of(child.attr("action"));
        records.push(WeaponRecord {
            material,
            action,
            variants: variants_of(child, &mut unknown)?,
        });
    }
    Ok(WeaponSoundSet {
        volume,
        min_falloff,
        max_falloff,
        pitch_random,
        records,
        unknown,
    })
}

/// One `atmoSet` variant: a positioned sound with its own parameters
/// (`<variant volume weight falloffMin falloffMax>`).
#[derive(Debug, Clone, PartialEq)]
pub struct AtmoVariant {
    /// The variant's `volume` times the set's `volume` (`src: 0x0077DBA0 [decomp]` scales it at
    /// load).
    pub volume: f32,
    /// The `weight` (0 when absent).
    pub weight: u32,
    /// The `falloffMin` (2.0 when absent).
    pub falloff_min: f32,
    /// The `falloffMax` (80.0 when absent).
    pub falloff_max: f32,
    /// The audio file.
    pub path: SoundPath,
}

/// `<layer>/sound/00_atmoset_*.xml`: a region's ambience, mono variants plus an optional stereo bed.
#[derive(Debug, Clone, PartialEq)]
pub struct AtmoSet {
    /// The set's `volume` (1.0 when absent).
    pub volume: f32,
    /// The `stereo` bed path, when the file writes one.
    pub stereo: Option<SoundPath>,
    /// The `stereoVolume` (1.0 when absent).
    pub stereo_volume: f32,
    /// The mono variants.
    pub variants: Vec<AtmoVariant>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

/// Read an `atmoSet`.
pub fn read_atmo(bytes: &[u8]) -> Result<AtmoSet, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "atmoSet")?;
    let volume = tree.f32("volume")?.unwrap_or(DEFAULT_VOLUME);
    let stereo_volume = tree.f32("stereoVolume")?.unwrap_or(DEFAULT_VOLUME);
    let stereo = tree
        .attr("stereo")
        .filter(|path| !path.trim().is_empty())
        .map(|path| SoundPath::new(path.trim().to_string()));
    let mut variants = Vec::new();
    for child in &tree.children {
        if child.name != "variant" {
            unknown.push(format!("<{}> inside <atmoSet>", child.name));
            continue;
        }
        if child.text.is_empty() {
            return Err(Error::Missing {
                element: "variant".to_string(),
                what: "a file path in its text",
            });
        }
        // The set's volume scales every variant at load.
        let variant_volume = child.f32("volume")?.unwrap_or(DEFAULT_VOLUME) * volume;
        variants.push(AtmoVariant {
            volume: variant_volume,
            weight: child.u32("weight")?.unwrap_or(0),
            falloff_min: child.f32("falloffMin")?.unwrap_or(DEFAULT_MIN_FALLOFF),
            falloff_max: child.f32("falloffMax")?.unwrap_or(DEFAULT_MAX_FALLOFF),
            path: SoundPath::new(child.text.clone()),
        });
    }
    Ok(AtmoSet {
        volume,
        stereo,
        stereo_volume,
        variants,
        unknown,
    })
}

/// The four kinds of acknowledgement set (`src: 0x00782460 [decomp]` stores 0..3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AckSetKind {
    /// `<attackSet>`: the line when the player orders an attack.
    Attack,
    /// `<gotoWarSet>`: the line when the player orders a move into danger.
    GotoWar,
    /// `<attackedSet>`: the line when the unit is attacked.
    Attacked,
    /// `<acknowledgementSet>`: the line when the player orders a move.
    Acknowledgement,
    /// A name outside the executable's four; kept so a mod is never reinterpreted.
    Unknown(String),
}

impl AckSetKind {
    /// Read a set element name.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "attackSet" => Self::Attack,
            "gotoWarSet" => Self::GotoWar,
            "attackedSet" => Self::Attacked,
            "acknowledgementSet" => Self::Acknowledgement,
            other => Self::Unknown(other.to_string()),
        }
    }
}

/// The reaction a line answers, as the `type` attribute spells it (`src: 0x00782460 [decomp]`,
/// the two name tables at `0x00CABA14` and `0x00CABA20`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AckType {
    /// `attackSafeVictory` (attack and gotoWar sets).
    SafeVictory,
    /// `attackOptimistic` (attack and gotoWar sets).
    Optimistic,
    /// `attackRealistic` (attack and gotoWar sets).
    Realistic,
    /// `attackedOptimistic` (attacked sets).
    AttackedOptimistic,
    /// `attackedPanic` (attacked sets).
    AttackedPanic,
    /// A name outside the five; kept.
    Unknown(String),
}

impl AckType {
    /// Read a `type` attribute.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "attackSafeVictory" => Self::SafeVictory,
            "attackOptimistic" => Self::Optimistic,
            "attackRealistic" => Self::Realistic,
            "attackedOptimistic" => Self::AttackedOptimistic,
            "attackedPanic" => Self::AttackedPanic,
            other => Self::Unknown(other.to_string()),
        }
    }
}

/// One typed group of lines inside a set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckEntry {
    /// The `type` attribute; `None` for an `acknowledgementSet` child, which writes none.
    pub kind: Option<AckType>,
    /// The variants.
    pub variants: Vec<Variant>,
}

/// One `<…Set category="…" id="…">`: a category and the database ids it answers for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckSet {
    /// Which of the four sets.
    pub kind: AckSetKind,
    /// The `category`: 1 NPC, 2 RTS, 3 hero, 4 avatar (`[data]`, the file's own comment).
    pub category: u32,
    /// The `id` list: the database ids (avatar 0 male, 1 female), comma-separated in the file and
    /// split by the reader (`src: 0x00782460 [decomp]`).
    pub ids: Vec<u32>,
    /// The typed groups, in file order.
    pub entries: Vec<AckEntry>,
}

/// `<layer>/sound/acknowledgement.xml`: the selection, move, attack and help lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Acknowledgements {
    /// The `version`; the reader only types 0 and reports any other (`src: 0x00782460 [decomp]`).
    pub version: Option<u32>,
    /// The table's `volume` (`volume="1.0f"` in the shipped file).
    pub volume: Option<f32>,
    /// The sets, in file order.
    pub sets: Vec<AckSet>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

impl Acknowledgements {
    /// Whether the version is the one the reader types.
    #[must_use]
    pub fn version_ok(&self) -> bool {
        self.version == Some(0)
    }

    /// The set for a kind, a category and a database id.
    #[must_use]
    pub fn set(&self, kind: &AckSetKind, category: u32, id: u32) -> Option<&AckSet> {
        self.sets
            .iter()
            .find(|set| set.kind == *kind && set.category == category && set.ids.contains(&id))
    }
}

/// Read an `acknowledgements` table.
pub fn read_acknowledgements(bytes: &[u8]) -> Result<Acknowledgements, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "acknowledgements")?;
    let version = tree.u32("version")?;
    let volume = tree.f32("volume")?;
    if version != Some(0) {
        unknown.push(format!(
            "version {} (the reader types 0)",
            version.map_or_else(|| "<none>".to_string(), |value| value.to_string())
        ));
    }
    let mut sets = Vec::new();
    for child in &tree.children {
        let kind = AckSetKind::of(&child.name);
        if let AckSetKind::Unknown(name) = &kind {
            unknown.push(format!("<{name}> inside <acknowledgements>"));
            continue;
        }
        let category = child.u32("category")?.ok_or_else(|| Error::Missing {
            element: child.name.clone(),
            what: "a category attribute",
        })?;
        let ids = match child.attr("id") {
            Some(raw) => parse_ids(raw).map_err(|_| Error::BadNumber {
                element: child.name.clone(),
                attribute: "id".to_string(),
                value: raw.to_string(),
            })?,
            None => {
                return Err(Error::Missing {
                    element: child.name.clone(),
                    what: "an id attribute",
                })
            }
        };
        let mut entries = Vec::new();
        for group in &child.children {
            // The child element's own name repeats the set kind (`attack` in `attackSet`);
            // the type attribute is what selects the reaction.
            if group.name == child.name {
                unknown.push(format!("<{}> inside itself", group.name));
                continue;
            }
            let kind = group.attr("type").map(AckType::of);
            entries.push(AckEntry {
                kind,
                variants: variants_of(group, &mut unknown)?,
            });
        }
        sets.push(AckSet {
            kind,
            category,
            ids,
            entries,
        });
    }
    Ok(Acknowledgements {
        version,
        volume,
        sets,
        unknown,
    })
}

/// Split a comma-separated id list (`src: 0x00782460 [decomp]` splits on `,` and reads each part
/// as an integer).
fn parse_ids(raw: &str) -> Result<Vec<u32>, std::num::ParseIntError> {
    let mut ids = Vec::new();
    for part in raw.split(',') {
        ids.push(part.trim().parse()?);
    }
    Ok(ids)
}

/// One track's safe start points: `trackSkipInPoints.xml` (capital `I` in the shipped name) names a
/// music file and milliseconds it may start at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipTrack {
    /// The `fn` attribute: the music file.
    pub file: SoundPath,
    /// The `<value>`s, in file order, each at least 1 (`src: 0x00495DE0 [decomp]` drops 0).
    pub points_ms: Vec<u32>,
}

/// `<layer>/sound/trackskipinpoints.xml`: the per-track start points the music director uses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackSkipPoints {
    /// The tracks, in file order.
    pub tracks: Vec<SkipTrack>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

/// Read a `trackSkipInPoints` table.
pub fn read_track_skip(bytes: &[u8]) -> Result<TrackSkipPoints, Error> {
    let (tree, mut unknown) = read_tree(bytes)?;
    expect_root(&tree, "trackSkipInPoints")?;
    let mut tracks = Vec::new();
    // The shipped file opens its root a second time and every later `track` sits inside it; the
    // engine's reader walks the document in order and ignores any child that is not a `track`
    // (`src: 0x00495DE0 [decomp]`), so this reader descends into it as well.
    collect_skip_tracks(&tree, &mut tracks, &mut unknown, 0)?;
    Ok(TrackSkipPoints { tracks, unknown })
}

fn collect_skip_tracks(
    node: &Node,
    tracks: &mut Vec<SkipTrack>,
    unknown: &mut Vec<String>,
    depth: usize,
) -> Result<(), Error> {
    if depth > 4 {
        return Ok(());
    }
    for child in &node.children {
        if child.name != "track" {
            unknown.push(format!("<{}> inside <{}>", child.name, node.name));
            collect_skip_tracks(child, tracks, unknown, depth + 1)?;
            continue;
        }
        let file = child.attr("fn").ok_or_else(|| Error::Missing {
            element: "track".to_string(),
            what: "an fn attribute",
        })?;
        let mut points_ms = Vec::new();
        for value in &child.children {
            if value.name != "value" {
                unknown.push(format!("<{}> inside <track>", value.name));
                continue;
            }
            let point = value
                .text
                .trim()
                .parse::<u32>()
                .map_err(|_| Error::BadNumber {
                    element: "value".to_string(),
                    attribute: "text".to_string(),
                    value: value.text.clone(),
                })?;
            if point >= 1 {
                points_ms.push(point);
            }
        }
        tracks.push(SkipTrack {
            file: SoundPath::new(file),
            points_ms,
        });
    }
    Ok(())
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

    #[test]
    fn an_effect_set_is_weighted_variants() {
        let text = r#"<fxSoundSet>
            <variant weight="25">./base/sound/04_spells/fire1.wav</variant>
            <variant weight="75">base/sound/04_spells/fire2.wav</variant>
        </fxSoundSet>"#;
        let set = read_fx(text.as_bytes()).expect("read");
        assert_eq!(set.variants.len(), 2);
        assert_eq!(set.variants[0].weight, Some(25));
        assert_eq!(
            set.variants[1].path.key(),
            "base\\sound\\04_spells\\fire2.wav"
        );
        assert!(set.unknown.is_empty());
    }

    #[test]
    fn an_empty_effect_set_is_allowed() {
        // Gold ships one (`04_spells/effect_degeneration_inital.xml`): a set with no variant.
        let set = read_fx(b"<fxSoundSet></fxSoundSet>").expect("read");
        assert!(set.variants.is_empty());
    }

    #[test]
    fn a_character_set_carries_animation_defaults_and_keyframes() {
        let text = r#"<characterSoundSet version="2">
            <animation fn="./base/gfx/figures/a/figure_human_worker_walk.ska" minFalloff="2" maxFalloff="47" volume="0.57" pitch="1.2">
                <keyframe time="0.245"><variant weight="20">base/sound/step1.wav</variant></keyframe>
                <keyframe time="0.747"><variant weight="20">base/sound/step1.wav</variant></keyframe>
            </animation>
            <animation fn="figure_plain.ska"><keyframe time="0"/></animation>
        </characterSoundSet>"#;
        let set = read_character(text.as_bytes()).expect("read");
        assert_eq!(set.version, Some(2));
        assert_eq!(set.animations.len(), 2);
        let walk = set.animations[0].clone();
        assert_eq!(walk.min_falloff, 2.0);
        assert_eq!(walk.max_falloff, 47.0);
        assert_eq!(walk.volume, 0.57);
        assert_eq!(walk.pitch, 1.2);
        assert_eq!(walk.keyframes.len(), 2);
        assert_eq!(walk.keyframes[1].time, 0.747);
        assert_eq!(
            walk.keyframes[1].variants[0].path.key(),
            "base\\sound\\step1.wav"
        );
        assert_eq!(
            set.animation("./BASE/gfx/figures/a/figure_human_worker_walk.ska")
                .map(|a| a.volume),
            Some(0.57)
        );
        assert!(set
            .animation_ending("figure_human_worker_walk.ska")
            .is_some());
        let plain = &set.animations[1];
        assert_eq!(plain.min_falloff, DEFAULT_MIN_FALLOFF);
        assert_eq!(plain.max_falloff, DEFAULT_MAX_FALLOFF);
        assert_eq!(plain.volume, DEFAULT_VOLUME);
        assert_eq!(plain.pitch, DEFAULT_PITCH);
    }

    #[test]
    fn a_weapon_set_reads_material_and_action() {
        let text = r#"<weaponSoundSet volume="1.0" min="5" max="50">
            <kWeaponMaterialTypeHand action="hit"><variant weight="50">./base/a.wav</variant></kWeaponMaterialTypeHand>
            <kWeaponMaterialTypeHand action="missed"><variant weight="50">./base/s.wav</variant></kWeaponMaterialTypeHand>
            <kWeaponMaterialTypeSpearJaw action="parried"><variant weight="100">./base/j.wav</variant></kWeaponMaterialTypeSpearJaw>
        </weaponSoundSet>"#;
        let set = read_weapon(text.as_bytes()).expect("read");
        assert_eq!(set.volume, Some(1.0));
        assert_eq!(set.min_falloff, Some(5.0));
        assert_eq!(set.max_falloff, Some(50.0));
        assert_eq!(set.pitch_random, None);
        assert_eq!(set.records.len(), 3);
        assert_eq!(
            set.record(&WeaponMaterial::Hand, WeaponAction::Hit)
                .map(|r| r.variants.len()),
            Some(1)
        );
        // Any action other than exactly `hit` is the missed case.
        assert_eq!(set.records[2].action, WeaponAction::Missed);
        assert_eq!(set.records[2].material, WeaponMaterial::SpearJaw);
        assert_eq!(
            WeaponMaterial::of("kWeaponMaterialTypeSpearClub"),
            WeaponMaterial::SpearClub
        );
        assert_eq!(
            WeaponMaterial::of("kWeaponMaterialTypeNope"),
            WeaponMaterial::Unknown("kWeaponMaterialTypeNope".to_string())
        );
        assert_eq!(WEAPON_MATERIALS.len(), 18);
    }

    #[test]
    fn an_atmo_set_scales_variant_volume_and_keeps_the_stereo_bed() {
        let text = r#"<atmoSet volume="0.5" stereo="./addon1/sound/amb_bed.wav" stereoVolume="0.35">
            <variant volume="0.8" weight="3" falloffMin="7" falloffMax="77">./base/amb_bird1.wav</variant>
            <variant weight="1">./base/amb_bird2.wav</variant>
        </atmoSet>"#;
        let set = read_atmo(text.as_bytes()).expect("read");
        assert_eq!(set.volume, 0.5);
        assert_eq!(set.stereo_volume, 0.35);
        assert_eq!(
            set.stereo.as_ref().map(SoundPath::key).as_deref(),
            Some("addon1\\sound\\amb_bed.wav")
        );
        // 0.8 * 0.5: the set's volume scales every variant (src: 0x0077DBA0).
        assert!((set.variants[0].volume - 0.4).abs() < 1e-6);
        assert_eq!(set.variants[0].weight, 3);
        assert_eq!(set.variants[0].falloff_min, 7.0);
        assert_eq!(set.variants[1].weight, 1);
        assert_eq!(set.variants[1].volume, 0.5);
        assert_eq!(set.variants[1].falloff_min, DEFAULT_MIN_FALLOFF);
        assert_eq!(set.variants[1].falloff_max, DEFAULT_MAX_FALLOFF);
    }

    #[test]
    fn an_atmo_set_without_a_stereo_bed_has_none() {
        let set = read_atmo(br#"<atmoSet stereo=""><variant weight="1">a.wav</variant></atmoSet>"#)
            .expect("read");
        assert!(set.stereo.is_none());
        assert_eq!(set.stereo_volume, 1.0);
    }

    #[test]
    fn the_acknowledgement_table_splits_ids_and_reads_the_types() {
        let text = r#"<acknowledgements version="0" volume="1.0f">
            <attackSet category="2" id="10,27,40">
                <attack type="attackSafeVictory"><variant weight="50">./base/a1.mp3</variant></attack>
                <attack type="attackRealistic"><variant weight="50">./base/a2.mp3</variant></attack>
            </attackSet>
            <acknowledgementSet category="4" id="0">
                <acknowledgement><variant weight="100">./base/m1.mp3</variant></acknowledgement>
            </acknowledgementSet>
            <attackedSet category="3" id="7">
                <attacked type="attackedPanic"><variant weight="100">./base/p.mp3</variant></attacked>
            </attackedSet>
        </acknowledgements>"#;
        let table = read_acknowledgements(text.as_bytes()).expect("read");
        assert!(table.version_ok());
        assert_eq!(table.volume, Some(1.0));
        assert_eq!(table.sets.len(), 3);
        let attack = &table.sets[0];
        assert_eq!(attack.kind, AckSetKind::Attack);
        assert_eq!(attack.category, 2);
        assert_eq!(attack.ids, vec![10, 27, 40]);
        assert_eq!(attack.entries[0].kind, Some(AckType::SafeVictory));
        assert_eq!(attack.entries[1].kind, Some(AckType::Realistic));
        // The acknowledgement set's child has no type attribute.
        assert_eq!(table.sets[1].kind, AckSetKind::Acknowledgement);
        assert_eq!(table.sets[1].entries[0].kind, None);
        assert_eq!(table.sets[2].entries[0].kind, Some(AckType::AttackedPanic));
        assert!(table.set(&AckSetKind::Attack, 2, 40).is_some());
        assert!(table.set(&AckSetKind::Attack, 2, 41).is_none());
    }

    #[test]
    fn an_unknown_ack_version_is_reported_but_read() {
        let table = read_acknowledgements(
            br#"<acknowledgements version="3" volume="1"><acknowledgementSet category="1" id="2"><acknowledgement><variant weight="1">a.mp3</variant></acknowledgement></acknowledgementSet></acknowledgements>"#,
        )
        .expect("read");
        assert!(!table.version_ok());
        assert!(table.unknown.iter().any(|note| note.contains("version 3")));
        assert_eq!(table.sets.len(), 1);
    }

    #[test]
    fn track_skip_points_drop_zero_and_keep_the_rest() {
        let text = r#"<trackSkipInPoints>
            <track fn="base/sound/00_music/a.mp3"><value>0</value><value>1500</value></track>
            <trackSkipInPoints>
            <track fn="base/sound/00_music/b.mp3"><value>0</value></track>
        </trackSkipInPoints>"#;
        let table = read_track_skip(text.as_bytes()).expect("read");
        assert_eq!(table.tracks.len(), 2);
        assert_eq!(table.tracks[0].points_ms, vec![1500]);
        assert!(table.tracks[1].points_ms.is_empty());
        // The second root opening is a child that is not a track: reported, not dropped.
        assert!(table
            .unknown
            .iter()
            .any(|note| note.contains("trackSkipInPoints")));
    }

    #[test]
    fn a_malformed_document_is_refused() {
        // No root at all.
        assert!(read_fx(b"").is_err());
        // The wrong root.
        assert!(matches!(read_fx(b"<atmoSet/>"), Err(Error::NotASet { .. })));
        // A required attribute is missing.
        assert!(matches!(
            read_character(b"<characterSoundSet><animation/></characterSoundSet>"),
            Err(Error::Missing { .. })
        ));
        assert!(matches!(
            read_character(
                b"<characterSoundSet><animation fn=\"a.ska\"><keyframe/></animation></characterSoundSet>"
            ),
            Err(Error::Missing { .. })
        ));
        // A number that is not a number.
        assert!(matches!(
            read_character(
                b"<characterSoundSet><animation fn=\"a.ska\" volume=\"loud\"/></characterSoundSet>"
            ),
            Err(Error::BadNumber { .. })
        ));
        // A variant without a path.
        assert!(matches!(
            read_fx(b"<fxSoundSet><variant weight=\"1\"/></fxSoundSet>"),
            Err(Error::Missing { .. })
        ));
        // A bad id list.
        assert!(matches!(
            read_acknowledgements(
                b"<acknowledgements version=\"0\"><attackSet category=\"1\" id=\"x\"/></acknowledgements>"
            ),
            Err(Error::BadNumber { .. })
        ));
    }

    #[test]
    fn markup_that_is_not_a_tag_is_reported() {
        let text = r#"<fxSoundSet>
            <targetTrack="kSoundCategoryBattle">
            <variant weight="1">a.wav</variant>
        </fxSoundSet>"#;
        let set = read_fx(text.as_bytes()).expect("read");
        assert_eq!(set.variants.len(), 1);
        assert!(
            set.unknown.iter().any(|note| note.contains("targetTrack")),
            "{:?}",
            set.unknown
        );
    }

    #[test]
    fn an_unknown_element_is_reported_not_dropped() {
        let text =
            r#"<fxSoundSet><variant weight="1">a.wav</variant><reverb wet="1"/></fxSoundSet>"#;
        let set = read_fx(text.as_bytes()).expect("read");
        assert_eq!(set.variants.len(), 1);
        assert!(set.unknown.iter().any(|note| note.contains("reverb")));
    }

    #[test]
    fn a_float_with_a_c_literal_suffix_reads() {
        assert_eq!(parse_f32("1.0f"), Some(1.0));
        assert_eq!(parse_f32("0.5 "), Some(0.5));
        assert_eq!(parse_f32("-2"), Some(-2.0));
        assert_eq!(parse_f32("loud"), None);
    }
}
