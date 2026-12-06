// SPDX-License-Identifier: GPL-3.0-or-later
//! The day and night atmosphere set of one zone, changed by a script
//! (`SF2-WORLD-ATMOZONE`): `AtmoZoneChange{Tag, AtmoDay, AtmoNight}`
//! (`CScriptActionAtmoZoneChangeType`) gives the zone carrying that tag two new set files.
//!
//! `src: 0x00A212F0 [decomp]` (the execute) hands the tag, the day string and the night string to
//! `0x00862340 [decomp]`, which resolves the tag and requires a category-`17` entity (the
//! `CGdEntityAtmoZone` records of chunk `1010`, `SF2-MAP-ATMO`) before writing both strings to the
//! zone (`0x0083F920 [decomp]`). A tag that is not a zone changes nothing. The definitions pass
//! the two sets as file names the parameter layer completes with `sModifyPath`
//! `base/sound/00_atmoset_` (`gdsactionsfx.lua`, `gdsparamsmisc.lua`), so the world stores what
//! reaches it: the layer-qualified `base/sound/00_atmoset_<name>.xml` path.
//!
//! The zones themselves are the map's (`sf2_map::AtmoZones`, chunk `1010`); the world keeps only
//! the tags it carries (to refuse an unknown tag) and the overrides a script wrote.

use std::collections::{BTreeMap, BTreeSet};

use sf2_map::AtmoZones;

/// The atmosphere zones chunk of a map (`SF2-MAP-ATMO`).
pub const ATMO_ZONES_CHUNK: u16 = 1010;

/// The day and night set files of one zone, as a script set them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtmoZoneSets {
    /// The day set (`ktAtmoDayParam`, `base/sound/00_atmoset_<name>.xml`).
    pub day: String,
    /// The night set (`ktAtmoNightParam`).
    pub night: String,
}

/// The map's atmosphere zone tags and the sets a script changed, by zone tag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtmoOverrides {
    /// Every zone tag the map carries (rebuilt by every load, not saved).
    zones: BTreeSet<String>,
    /// The zones whose sets a script changed, in tag order.
    changed: BTreeMap<String, AtmoZoneSets>,
}

impl AtmoOverrides {
    /// The zone tags of a parsed map: an unparsed or absent `1010` payload leaves none, and a
    /// record without a tag is not addressable by a script.
    #[must_use]
    pub fn from_map(map: &sf2_map::Map) -> Self {
        let zones = map
            .chunk(ATMO_ZONES_CHUNK)
            .and_then(|chunk| AtmoZones::parse(chunk.raw()).ok())
            .map(|table| {
                table
                    .zones()
                    .iter()
                    .filter_map(|zone| Some(zone.entity().tag()?.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            zones,
            changed: BTreeMap::new(),
        }
    }

    /// Does the map carry that zone tag?
    #[must_use]
    pub fn has_zone(&self, tag: &str) -> bool {
        self.zones.contains(tag)
    }

    /// Every atmosphere zone tag the map carries, in tag order.
    pub fn tags(&self) -> impl Iterator<Item = &str> + '_ {
        self.zones.iter().map(String::as_str)
    }

    /// The sets a script gave that zone, if any.
    #[must_use]
    pub fn get(&self, tag: &str) -> Option<&AtmoZoneSets> {
        self.changed.get(tag)
    }

    /// Give a zone its new sets. `false` for a tag the map does not carry as a zone.
    pub fn set(&mut self, tag: &str, day: &str, night: &str) -> bool {
        if !self.has_zone(tag) {
            return false;
        }
        self.changed.insert(
            tag.to_string(),
            AtmoZoneSets {
                day: day.to_string(),
                night: night.to_string(),
            },
        );
        true
    }

    /// Every changed zone, tag first, in tag order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &AtmoZoneSets)> + '_ {
        self.changed.iter().map(|(tag, sets)| (tag.as_str(), sets))
    }

    /// How many zones a script changed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.changed.len()
    }

    /// Put a saved override set onto a world built from the map: the map's own zone tags stay
    /// (`SF2-SAVE-REBUILD`).
    pub(crate) fn adopt(&mut self, saved: Self) {
        self.changed = saved.changed;
    }

    /// Did no script change a zone?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }
}

impl crate::world::World {
    /// `AtmoZoneChange`: the zone's day and night sets are replaced (`src: 0x00862340 [decomp]`).
    /// `false` for a tag the map's chunk `1010` does not carry.
    pub fn set_atmo_zone(&mut self, tag: &str, day: &str, night: &str) -> bool {
        self.atmo.set(tag, day, night)
    }

    /// The sets a script gave that zone.
    #[must_use]
    pub fn atmo_zone(&self, tag: &str) -> Option<&AtmoZoneSets> {
        self.atmo.get(tag)
    }

    /// The map's zone tags and the script's overrides.
    #[must_use]
    pub fn atmo_zones(&self) -> &AtmoOverrides {
        &self.atmo
    }
}

// The save format's encodings (`SF2-SAVE-WORLD`): the map's zone tags are rebuilt at load.
crate::codec::codec_struct!(AtmoZoneSets { day, night });

impl crate::codec::Codec for AtmoOverrides {
    fn put(&self, w: &mut crate::codec::Writer) {
        crate::codec::Codec::put(&self.changed, w);
    }
    fn get(r: &mut crate::codec::Reader<'_>) -> Result<Self, crate::codec::CodecError> {
        Ok(Self {
            zones: BTreeSet::new(),
            changed: crate::codec::Codec::get(r)?,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::codec::{Reader, Writer};

    use super::*;

    #[test]
    fn only_a_zone_the_map_carries_takes_new_sets_and_the_overrides_round_trip() {
        let mut zones = AtmoOverrides {
            zones: ["AtmoZone1".to_string()].into_iter().collect(),
            changed: BTreeMap::new(),
        };
        assert!(zones.has_zone("AtmoZone1"));
        assert!(!zones.set("Nope", "base/sound/00_atmoset_a.xml", "b"));
        assert!(zones.is_empty());
        assert!(zones.set(
            "AtmoZone1",
            "base/sound/00_atmoset_lake.xml",
            "base/sound/00_atmoset_lake_night.xml",
        ));
        assert_eq!(
            zones.get("AtmoZone1").map(|sets| sets.night.as_str()),
            Some("base/sound/00_atmoset_lake_night.xml")
        );
        let mut writer = Writer::new();
        writer.put(&zones);
        let bytes = writer.finish();
        let mut reader = Reader::new(&bytes);
        let back = <AtmoOverrides as crate::codec::Codec>::get(&mut reader)
            .expect("the overrides read back");
        // The zone tags are not saved: the loader rebuilds them from the map.
        assert!(!back.has_zone("AtmoZone1"));
        assert_eq!(back.changed, zones.changed);
        assert_eq!(reader.remaining(), 0);
    }
}
