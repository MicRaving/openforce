// SPDX-License-Identifier: GPL-3.0-or-later
//! The XML reader: quick-xml events into [`Effect`]s.
//!
//! The vocabulary is the executable's own: `src: 0x00930170 [decomp]` is the function that builds
//! the track-type name table (it references every `Translate`, `Rotate`, … string at
//! `0x00B8E874`–`0x00B8EB1C`), and `src: 0x0092CEB0 [decomp]` is `CFxNodeEmitter`'s constructor,
//! which registers exactly the track indices the emitter reads (`Translate` 0, `Rotate` 1,
//! `Scale` 2, `Force` 25, `Force Direction` 26, `Force Variance` 27, `Force Gravity` 28, …) — the
//! numbering of the BattleForge `TrackType` enum `[BF editor]`.
//!
//! Every rule here is about the *shape*, never about meaning: an element kind, a track name or a
//! `dim` this reader does not know is kept verbatim, and every attribute is kept in file order.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::attrs::Attrs;
use crate::model::{Dim, Effect, Element, ElementKind, Entry, Link, Mode, Static, Track};

/// The largest nesting depth accepted (the corpus' deepest file is `Effect > Element > Track >
/// Entry`, four levels).
pub const MAX_DEPTH: usize = 16;
/// The largest number of elements accepted in one file (the corpus' largest has 128).
pub const MAX_ELEMENTS: usize = 4096;
/// The largest number of keys accepted in one track (the corpus' largest has 145).
pub const MAX_ENTRIES: usize = 1 << 16;

/// Everything that can go wrong while reading an effect file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The XML itself is malformed.
    Xml {
        /// Byte offset of the error.
        at: usize,
        /// What quick-xml said.
        message: String,
    },
    /// The root element is not `<Effect>`.
    NotAnEffect {
        /// The root's tag.
        tag: String,
    },
    /// A structure is nested deeper than [`MAX_DEPTH`].
    TooDeep {
        /// The depth reached.
        depth: usize,
    },
    /// An element, a track or a key count is larger than this reader allows.
    TooMany {
        /// What was being counted.
        what: &'static str,
        /// The count it reached.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// A tag that must carry an attribute does not.
    Missing {
        /// The tag.
        tag: &'static str,
        /// The attribute.
        attribute: &'static str,
    },
    /// The file ends while a container is still open (a truncated file).
    Unclosed {
        /// The tag still open at the end.
        tag: &'static str,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Xml { at, message } => write!(f, "xml at {at}: {message}"),
            Self::NotAnEffect { tag } => write!(f, "root element is <{tag}>, not <Effect>"),
            Self::TooDeep { depth } => write!(f, "nested deeper than {depth} levels"),
            Self::TooMany { what, count, limit } => {
                write!(f, "{what}: {count} above the limit {limit}")
            }
            Self::Missing { tag, attribute } => write!(f, "<{tag}> without a {attribute}"),
            Self::Unclosed { tag } => write!(f, "the file ends inside <{tag}>"),
        }
    }
}

impl std::error::Error for Error {}

/// What a tag's attributes become.
fn attrs_of(start: &BytesStart<'_>) -> Result<Attrs, Error> {
    let mut attrs = Attrs::default();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| Error::Xml {
            at: 0,
            message: error.to_string(),
        })?;
        let name = String::from_utf8_lossy(attribute.key.as_ref()).to_string();
        // `normalized_value` follows the XML rules (entities resolved, whitespace normalised) and
        // is the 0.41 spelling of the deprecated `unescape_value`. 23 Gold files carry bytes that
        // are not UTF-8 (double-encoded umlauts, `Steine Groß`); those fall back to a lossy decode
        // so the file still reads instead of being rejected over a name in a comment-free value.
        let value = match attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
            Ok(value) => value.to_string(),
            Err(_) => String::from_utf8_lossy(&attribute.value).to_string(),
        };
        attrs.push(name, value);
    }
    Ok(attrs)
}

/// The parser's state: the effect so far, the element stack and the track being filled.
#[derive(Default)]
struct State {
    effect: Option<Effect>,
    stack: Vec<Element>,
    track: Option<Track>,
    elements: usize,
    source: Option<String>,
}

impl State {
    fn open(&mut self, tag: &str, attrs: Attrs, empty: bool) -> Result<(), Error> {
        match tag {
            "Effect" => {
                if self.effect.is_some() {
                    // A nested <Effect> is not part of Gold's vocabulary; it is ignored rather
                    // than guessed at.
                    return Ok(());
                }
                self.effect = Some(Effect {
                    attrs,
                    source: self.source.clone(),
                    statics: Vec::new(),
                    tracks: Vec::new(),
                    elements: Vec::new(),
                });
            }
            "Element" => {
                self.elements += 1;
                if self.elements > MAX_ELEMENTS {
                    return Err(Error::TooMany {
                        what: "elements",
                        count: self.elements,
                        limit: MAX_ELEMENTS,
                    });
                }
                if self.stack.len() + 1 >= MAX_DEPTH {
                    return Err(Error::TooDeep {
                        depth: self.stack.len(),
                    });
                }
                let kind_name = attrs.get("type").ok_or(Error::Missing {
                    tag: "Element",
                    attribute: "type",
                })?;
                let element = Element {
                    kind: ElementKind::of(kind_name),
                    attrs,
                    link: None,
                    statics: Vec::new(),
                    tracks: Vec::new(),
                    elements: Vec::new(),
                };
                if empty {
                    self.close_element(element);
                } else {
                    self.stack.push(element);
                }
            }
            "Track" => {
                let kind_name = attrs
                    .get("type")
                    .ok_or(Error::Missing {
                        tag: "Track",
                        attribute: "type",
                    })?
                    .to_string();
                let track = Track {
                    kind_name,
                    length: attrs.f32("length"),
                    dim: Dim::of(attrs.get("dim").unwrap_or("TimeAbsolute")),
                    mode: Mode::of(attrs.get("mode").unwrap_or("Clamp")),
                    attrs,
                    entries: Vec::new(),
                };
                if empty {
                    self.close_track(track);
                } else {
                    self.track = Some(track);
                }
            }
            "Entry" => {
                let Some(index) = attrs.f32("index") else {
                    return Ok(());
                };
                let values = match (
                    attrs.f32("value1"),
                    attrs.f32("value2"),
                    attrs.f32("value3"),
                ) {
                    (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                    _ => None,
                };
                let entry = Entry {
                    index,
                    value: attrs.f32("value"),
                    values,
                    attrs,
                };
                let Some(track) = self.track.as_mut() else {
                    return Ok(());
                };
                if track.entries.len() >= MAX_ENTRIES {
                    return Err(Error::TooMany {
                        what: "keys",
                        count: track.entries.len(),
                        limit: MAX_ENTRIES,
                    });
                }
                track.entries.push(entry);
            }
            "Static" => {
                let kind = attrs.get("type").unwrap_or_default().to_string();
                let value = attrs.get("value").unwrap_or_default().to_string();
                let statik = Static { attrs, kind, value };
                if let Some(element) = self.stack.last_mut() {
                    element.statics.push(statik);
                } else if let Some(effect) = self.effect.as_mut() {
                    effect.statics.push(statik);
                }
            }
            "Link" => {
                let link = Link {
                    parent: attrs.get("parent").unwrap_or_default().to_string(),
                    slot: attrs.get("slot").unwrap_or_default().to_string(),
                    destination_slot: attrs
                        .get("destinationslot")
                        .filter(|slot| !slot.is_empty() && *slot != "None")
                        .map(str::to_string),
                    world: attrs.flag("world"),
                    floor: attrs.flag("floor"),
                    node: attrs.flag("node"),
                    aim: attrs.flag("aim"),
                    span: attrs.flag("span"),
                    impact: attrs.flag("impact"),
                    attrs,
                };
                if let Some(element) = self.stack.last_mut() {
                    element.link = Some(link);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn close(&mut self, tag: &str) {
        match tag {
            "Track" => {
                if let Some(track) = self.track.take() {
                    self.close_track(track);
                }
            }
            "Element" => {
                if let Some(element) = self.stack.pop() {
                    self.close_element(element);
                }
            }
            _ => {}
        }
    }

    fn close_track(&mut self, track: Track) {
        if let Some(element) = self.stack.last_mut() {
            element.tracks.push(track);
        } else if let Some(effect) = self.effect.as_mut() {
            effect.tracks.push(track);
        }
    }

    fn close_element(&mut self, element: Element) {
        if let Some(parent) = self.stack.last_mut() {
            parent.elements.push(element);
        } else if let Some(effect) = self.effect.as_mut() {
            effect.elements.push(element);
        }
    }

    fn finish(mut self) -> Result<Effect, Error> {
        let Some(effect) = self.effect.take() else {
            return Err(Error::NotAnEffect {
                tag: "none".to_string(),
            });
        };
        // The corpus' 740 files all close every tag; a file that ends inside a container is
        // truncated and its tree would be wrong, so it is an error rather than a partial effect.
        match self.stack.len() {
            0 => {}
            1 => return Err(Error::Unclosed { tag: "Element" }),
            _ => {
                return Err(Error::TooDeep {
                    depth: self.stack.len(),
                })
            }
        }
        if self.track.is_some() {
            return Err(Error::Unclosed { tag: "Track" });
        }
        Ok(effect)
    }
}

/// Read one effect file. `source` is stored on the result for reports (a mount path or a file
/// name); nothing is read from disk here.
pub fn parse(bytes: &[u8], source: Option<String>) -> Result<Effect, Error> {
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut state = State {
        source,
        ..State::default()
    };

    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|error| Error::Xml {
                at: reader.buffer_position() as usize,
                message: error.to_string(),
            })?;
        match &event {
            Event::Start(start) => {
                let tag = String::from_utf8_lossy(start.name().as_ref()).to_string();
                let attrs = attrs_of(start)?;
                state.open(&tag, attrs, false)?;
            }
            Event::Empty(start) => {
                let tag = String::from_utf8_lossy(start.name().as_ref()).to_string();
                let attrs = attrs_of(start)?;
                state.open(&tag, attrs, true)?;
            }
            Event::End(end) => {
                let tag = String::from_utf8_lossy(end.name().as_ref()).to_string();
                state.close(&tag);
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    state.finish()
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

    const SAMPLE: &str = r#"<Effect length="1.0" setupfilename="Character_Guard.xml" name="hit">
  <Static type="SoundVolume" value="1" />
  <Track type="Translate" length="1.0" dim="TimeAbsolute" mode="Clamp">
    <Entry index="0.0" value1="0.0" value2="1.0" value3="0.0" />
    <Entry index="0.5" value1="0.0" value2="2.0" value3="0.0" />
  </Track>
  <Element type="Emitter" resource="std_particles.dds" particles="30" name="stars">
    <Link parent="Source" slot="SpellHit" destinationslot="None" world="0" floor="0" node="0" aim="0" span="0" />
    <Track type="Start Alpha " length="1.0" dim="TimeScaled" mode="Loop">
      <Entry index="0.0" value="1.0" />
    </Track>
    <Element type="Light" range="4.0" name="glow">
      <Link parent="" slot="" destinationslot="None" world="1" floor="0" node="0" aim="0" span="0" impact="0" />
    </Element>
  </Element>
</Effect>"#;

    #[test]
    fn a_file_becomes_the_model() {
        let effect = parse(SAMPLE.as_bytes(), Some("x.xml".to_string())).expect("parsed");
        assert_eq!(effect.name(), Some("hit"));
        assert_eq!(effect.length(), Some(1.0));
        assert_eq!(effect.setup(), Some("Character_Guard.xml"));
        assert_eq!(effect.static_value("SoundVolume"), Some("1"));
        assert_eq!(effect.tracks.len(), 1);
        let root = effect.tracks.first().expect("root track");
        assert_eq!(root.kind_name, "Translate");
        assert_eq!(root.entries.len(), 2);
        assert_eq!(
            root.entries.get(1).and_then(Entry::as_vec3),
            Some([0.0, 2.0, 0.0])
        );
        assert!(root.is_vec3());

        assert_eq!(effect.elements.len(), 1);
        let emitter = effect.elements.first().expect("emitter");
        assert_eq!(emitter.kind, ElementKind::Emitter);
        assert_eq!(emitter.resource(), Some("std_particles.dds"));
        assert_eq!(emitter.particles(), Some(30));
        let link = emitter.link.as_ref().expect("link");
        assert_eq!(link.parent, "Source");
        assert_eq!(link.slot, "SpellHit");
        assert_eq!(link.destination_slot, None);
        assert!(!link.world);
        assert_eq!(emitter.elements.len(), 1, "the nested light");
        let light = emitter.elements.first().expect("light");
        assert_eq!(light.kind, ElementKind::Light);
        assert_eq!(light.range(), Some(4.0));
        assert!(light.link.as_ref().is_some_and(|link| link.world));
        assert_eq!(effect.elements().len(), 2, "depth-first over both");
        assert_eq!(effect.tracks().len(), 2, "root + emitter");
    }

    #[test]
    fn a_malformed_file_is_an_error_not_a_panic() {
        assert!(parse(b"<Effect><Element", None).is_err());
        assert!(parse(b"<Nope/>", None).is_err());
        assert!(parse(b"", None).is_err());
        assert!(parse(b"<Effect><Element type=\"Emitter\">", None).is_err());
    }

    #[test]
    fn unknown_attributes_and_kinds_are_kept() {
        let text =
            r#"<Effect name="x"><Element type="Trail" resource="t.dds" mystery="7" /></Effect>"#;
        let effect = parse(text.as_bytes(), None).expect("parsed");
        let element = effect.elements.first().expect("one element");
        assert_eq!(element.kind, ElementKind::Unknown("Trail".to_string()));
        assert_eq!(element.attrs.get("mystery"), Some("7"));
    }

    #[test]
    fn an_unregistered_track_name_and_its_keys_are_preserved() {
        // `Texture Division` is written by the shipped files and named by no loader entry
        // (SF2-FX-TRACK). The reader must keep it whole, with its keys, so a census can count it.
        let text = r#"<Effect name="x"><Element type="Billboard" resource="t.dds">
  <Track type="Texture Division" length="1.0" dim="TimeAbsolute" mode="Clamp">
    <Entry index="0.0" value="2.0" />
    <Entry index="1.0" value="4.0" />
  </Track>
</Element></Effect>"#;
        let effect = parse(text.as_bytes(), None).expect("parsed");
        let track = effect
            .elements
            .first()
            .and_then(|element| element.tracks.first())
            .expect("the track");
        assert_eq!(track.kind_name, "Texture Division");
        assert_eq!(crate::tracks::track_index(&track.kind_name), None);
        assert_eq!(track.entries.len(), 2);
        assert_eq!(
            track.entries.first().and_then(|entry| entry.value),
            Some(2.0)
        );
    }
}
