// SPDX-License-Identifier: GPL-3.0-or-later
//! The ambient sound zones: chunk `1010` in the world, the world record's day/night pair, and the
//! pick that turns a listener position into one `atmoSet` (`SF2-AUDIO-ATMO-DEFAULT`,
//! `SF2-AUDIO-ATMO-ZONE`).
//!
//! **The data.** Chunk `1000`'s world record carries four atmosphere paths; `paths[0]` is a day set
//! and `paths[2]` a night set, `paths[1]`/`paths[3]` are empty on all 181 shipped map entries
//! (`[data]`, `SF2-MAP-WORLD`). Chunk `1010` then holds 1,209 zones over 102 maps
//! (`sf2_map::AtmoZones`, `SF2-MAP-ATMO`): each a box (mode 0) or a radius and a position (mode 1),
//! a primary set, an alternate set (`_night` on most records, the same path on some) and a
//! two-float span.
//!
//! **The rule** (`src: 0x0077E1C0 [decomp]`, `CVisSoundAtmospherePlugin`):
//!
//! * the listener is the camera/avatar; the hour is the day fraction times 24
//!   (`src: 0x0073D780 [decomp]`; the fraction is `sf2_game::daytime`'s, `src: 0x007EF530 [decomp]`);
//! * every zone is tested in the x/z plane only - the box in the zone's own yaw, or a distance
//!   below the radius - and the hits are collected with their distance to the zone's record
//!   position, the nearest one being remembered;
//! * **no hit**: the world's own pair, night below 7:00 and above 21:00, day between
//!   (inclusive; that direction is the reading of the function's two-signed compare, see the open
//!   question below);
//! * **one or more hits**: each hit takes the zone's primary set while the hour is inside its span
//!   and the alternate outside (both edges inclusive), and one hit is picked at random by
//!   accumulated `atmoSet` variant weights (`_rand() % total`, subtracting each hit's weight);
//! * the set then picks one variant by its own weight and plays it as a positioned mono sound with
//!   the variant's volume/falloff, the set's stereo bed at `stereoVolume` (`src: 0x0077B640 [decomp]`
//!   applies the set).
//!
//! **What is ours.** The attenuation curve between the data's endpoints (Miles' model is not
//! recovered, `SF2-AUDIO-3D`), the exact source point of a zone's mono variant (its record
//! position here; the engine's body also throws a random one-shot every ~100 updates, not read),
//! and the fade when a set changes (the engine fades the old channel out over 1000 ms, which the
//! mixer has no fade entry for yet).
//!
//! The rule is pure over data: [`Ambience::select`] takes the day fraction and the app's own random
//! draw, so a replay with the same seed hears the same sets. Nothing here owns a device or an RNG.

use sf2_map::{AtmoZone, AtmoZones, Map, WorldRecord};
use sf_audio::{CueSpatial, Vec3};
use sf_sound::{Bus, Clip, PlayRequest};

use crate::{AtmoSet, AtmoVariant, SoundLibrary};

/// Chunk `1000`: the world record with the day/night pair (`SF2-MAP-WORLD`).
pub const WORLD_CHUNK: u16 = 1000;

/// Chunk `1010`: the atmosphere zones (`SF2-MAP-ATMO`).
pub const ZONES_CHUNK: u16 = 1010;

/// The hour at and below which the world's own pair is the **night** set
/// (`src: 0x0077E1C0 [decomp]`: the compiled compare is `hour < 7.0 || hour > 21.0`, and the exact
/// direction of the two signed compares is the one open point, `SF2-AUDIO-ATMO-DEFAULT`).
pub const NIGHT_ENDS_HOUR: f32 = 7.0;

/// The hour from which the world's own pair is the night set (`src: 0x0077E1C0 [decomp]`, see
/// [`NIGHT_ENDS_HOUR`]).
pub const NIGHT_STARTS_HOUR: f32 = 21.0;

/// The box a mode-0 zone tests, or the disc a mode-1 zone tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoneShape {
    /// `mode` at the record's object `+0x2f`: 0 selects the box, 1 the radius.
    pub mode: u32,
    /// The record's own position (`+0x19`), in map units.
    pub position: [f32; 3],
    /// The yaw of the positioned block (`rotation[1]`, radians, `SF2-RENDER-ROTATION`).
    pub yaw: f32,
    /// The six floats at `+0x30`: the box's minimum and maximum corner.
    pub bounds: [[f32; 3]; 2],
    /// The first of the four floats at `+0x36`: the radius a mode-1 zone tests.
    pub radius: f32,
}

impl ZoneShape {
    /// The geometry of a parsed zone record.
    #[must_use]
    pub fn of(zone: &AtmoZone) -> Self {
        Self {
            mode: zone.mode(),
            position: zone.positioned().position(),
            yaw: zone.positioned().rotation().get(1).copied().unwrap_or(0.0),
            bounds: zone.bounds(),
            radius: zone.placement().first().copied().unwrap_or(0.0),
        }
    }

    /// Distance from the listener to the zone's record position, in the x/z plane, as the plugin
    /// computes it (the engine's ambience test ignores height).
    #[must_use]
    pub fn distance(&self, listener: [f32; 3]) -> f32 {
        let [x, _, z] = listener;
        let [px, _, pz] = self.position;
        (x - px).hypot(z - pz)
    }

    /// Whether the listener is inside the zone.
    ///
    /// A mode-0 zone turns the listener's offset by `-yaw` into the zone's own frame and compares
    /// both x/z bounds inclusively (`src: 0x0077E1C0 [decomp]`: four ordered float compares, edges
    /// included); a mode-1 zone compares the x/z distance strictly below its radius. Height is not
    /// tested (the bounds' y range, `0 … 5` on the mode-0 records, is not read by the plugin). Any
    /// other mode is no hit: the shipped records carry only 0 and 1.
    #[must_use]
    pub fn contains(&self, listener: [f32; 3]) -> bool {
        match self.mode {
            0 => {
                let (Some(&[min_x, _, min_z]), Some(&[max_x, _, max_z])) =
                    (self.bounds.first(), self.bounds.get(1))
                else {
                    return false;
                };
                let [x, _, z] = listener;
                let [px, _, pz] = self.position;
                let (sin, cos) = self.yaw.sin_cos();
                let dx = x - px;
                let dz = z - pz;
                let local_x = cos * dx + sin * dz;
                let local_z = -sin * dx + cos * dz;
                local_x >= min_x && local_x <= max_x && local_z >= min_z && local_z <= max_z
            }
            1 => self.distance(listener) < self.radius,
            _ => false,
        }
    }
}

/// Which of a zone's two sets a day fraction selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Inside the zone's span: the record's primary set (`00_atmoset_lake.xml`).
    Day,
    /// Outside it: the alternate set (`00_atmoset_lake_night.xml` on most records).
    Night,
}

/// Whether `hour` lies inside a zone's span window, both edges included
/// (`src: 0x0077E1C0 [decomp]`: the hit takes the primary set unless `span[0] > hour` or
/// `span[1] < hour`).
///
/// The record's two floats are **day fractions** (`0.2917` = 7/24 on the 482 lake records), so
/// the comparison is made in fractions too; both edges are inclusive to the stored f32's
/// resolution (about a second of the day).
#[must_use]
pub fn inside_span(span: [f32; 2], hour: f32) -> bool {
    let fraction = hour / 24.0;
    let [start, end] = span;
    !(start > fraction || end < fraction)
}

/// The world's own side at `hour`: night below 7:00 and above 21:00, day between, both edges day
/// (`src: 0x0077E1C0 [decomp]`; the compare's exact direction is open).
#[must_use]
pub fn world_side(hour: f32) -> Side {
    if hour < NIGHT_ENDS_HOUR || hour > NIGHT_STARTS_HOUR {
        Side::Night
    } else {
        Side::Day
    }
}

/// One hit zone's chosen set: what the weighted pick chooses between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate<'a> {
    /// The zone's index in [`Ambience::zones`].
    pub zone: usize,
    /// The `atmoSet` path the zone's span selects at this hour.
    pub set: &'a str,
    /// The set's accumulated variant weight (`0` when the library has no such set).
    pub weight: u32,
    /// The distance from the listener to the zone's record position.
    pub distance: f32,
}

/// The set the ambience plays, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selection<'a> {
    /// The zone whose set plays; `None` means the world's own day/night pair.
    pub zone: Option<usize>,
    /// The `atmoSet` path (`base/sound/00_atmoset_…xml`).
    pub set: &'a str,
    /// The chosen set's accumulated variant weight; 0 for the world pair.
    pub weight: u32,
    /// Where the mono variant is placed: the zone's record position, or the listener.
    pub position: [f32; 3],
    /// The nearest hit zone, whichever won the weighted pick: the engine restarts its channel when
    /// this changes (`src: 0x0077E1C0 [decomp]`).
    pub nearest: Option<usize>,
}

/// The sound side of one map: its atmosphere zones and the world record's own pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Ambience {
    zones: Vec<AtmoZone>,
    world_day: String,
    world_night: String,
    /// Run-time set changes by zone tag (`AtmoZoneChange`), which override a record's two paths.
    overrides: std::collections::BTreeMap<String, (String, String)>,
}

impl Ambience {
    /// Read chunk `1010` and chunk `1000` of `map`.
    ///
    /// # Errors
    ///
    /// A zone payload that does not parse ([`AmbienceError::Zones`]), or a map without a world
    /// record ([`AmbienceError::NoWorld`]). A map without a `1010` chunk is one with no zones.
    pub fn read(map: &Map) -> Result<Self, AmbienceError> {
        let world_chunk = map.chunk(WORLD_CHUNK).ok_or(AmbienceError::NoWorld)?;
        let world = WorldRecord::parse(world_chunk.raw())
            .map_err(|e| AmbienceError::World(e.to_string()))?;
        let paths = world.paths();
        let zones = match map.chunk(ZONES_CHUNK) {
            Some(chunk) => AtmoZones::parse(chunk.raw())
                .map_err(|e| AmbienceError::Zones(e.to_string()))?
                .zones()
                .to_vec(),
            None => Vec::new(),
        };
        Ok(Self {
            zones,
            world_day: paths.first().copied().unwrap_or_default().to_string(),
            world_night: paths.get(2).copied().unwrap_or_default().to_string(),
            overrides: std::collections::BTreeMap::new(),
        })
    }

    /// The zones, in record order.
    #[must_use]
    pub fn zones(&self) -> &[AtmoZone] {
        &self.zones
    }

    /// The world record's day set (`paths[0]`).
    #[must_use]
    pub fn world_day(&self) -> &str {
        &self.world_day
    }

    /// The world record's night set (`paths[2]`).
    #[must_use]
    pub fn world_night(&self) -> &str {
        &self.world_night
    }

    /// The world's own set at `hour`, for a listener in no zone (`SF2-AUDIO-ATMO-DEFAULT`).
    #[must_use]
    pub fn world_set(&self, hour: f32) -> &str {
        match world_side(hour) {
            Side::Day => &self.world_day,
            Side::Night => &self.world_night,
        }
    }

    /// The set a zone gives at `hour`: its primary inside the span, its alternate outside
    /// (`SF2-AUDIO-ATMO-ZONE`). A script's `AtmoZoneChange` on the zone's tag overrides both.
    #[must_use]
    pub fn zone_set<'z>(&'z self, zone: &'z AtmoZone, hour: f32) -> &'z str {
        let changed = zone.entity().tag().and_then(|tag| self.overrides.get(tag));
        if inside_span(zone.span(), hour) {
            changed
                .map(|(day, _)| day.as_str())
                .unwrap_or_else(|| zone.atmoset())
        } else {
            changed
                .map(|(_, night)| night.as_str())
                .unwrap_or_else(|| zone.atmoset_alternate())
        }
    }

    /// Every zone that contains the listener, in record order, with the set its span selects and
    /// that set's accumulated variant weight.
    #[must_use]
    pub fn candidates<'a>(
        &'a self,
        library: &SoundLibrary,
        listener: [f32; 3],
        hour: f32,
    ) -> Vec<Candidate<'a>> {
        let mut out = Vec::new();
        for (index, zone) in self.zones.iter().enumerate() {
            let shape = ZoneShape::of(zone);
            if !shape.contains(listener) {
                continue;
            }
            let set = self.zone_set(zone, hour);
            out.push(Candidate {
                zone: index,
                set,
                weight: library.atmo(set).map_or(0, total_weight),
                distance: shape.distance(listener),
            });
        }
        out
    }

    /// The set the ambience plays at `listener` for the day fraction `day_fraction`, with the app's
    /// own random draw choosing one hit by accumulated weight (`SF2-AUDIO-ATMO-ZONE`).
    ///
    /// Deterministic: the same data, listener, fraction and draw give the same selection.
    #[must_use]
    pub fn select<'a>(
        &'a self,
        library: &'a SoundLibrary,
        listener: [f32; 3],
        day_fraction: f32,
        draw: u32,
    ) -> Selection<'a> {
        let hour = day_fraction * 24.0;
        let candidates = self.candidates(library, listener, hour);
        let nearest = candidates
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.distance.total_cmp(&b.distance))
            .map(|(_, candidate)| candidate.zone);
        match pick(&candidates, draw).and_then(|at| candidates.get(at)) {
            Some(chosen) => Selection {
                zone: Some(chosen.zone),
                set: chosen.set,
                weight: chosen.weight,
                position: self
                    .zones
                    .get(chosen.zone)
                    .map_or(listener, |zone| zone.positioned().position()),
                nearest,
            },
            None => Selection {
                zone: None,
                set: self.world_set(hour),
                weight: 0,
                position: listener,
                nearest: None,
            },
        }
    }

    /// Change the two sets of every zone tagged `tag` (`AtmoZoneChange {Tag, AtmoDay, AtmoNight}`,
    /// `base\script\gds\definitions\gdsactionsfx.lua`, `CScriptActionAtmoZoneChangeType`).
    ///
    /// Returns how many zones the tag named. The window's ambience tick feeds it the world's
    /// overrides every tick (`SF2-WORLD-ATMOZONE`, `SF2-AUDIO-ATMO-ZONE`).
    pub fn change_sets(&mut self, tag: &str, day: &str, night: &str) -> usize {
        let named = self
            .zones
            .iter()
            .filter(|zone| zone.entity().tag() == Some(tag))
            .count();
        if named > 0 {
            self.overrides
                .insert(tag.to_string(), (day.to_string(), night.to_string()));
        }
        named
    }
}

/// The accumulated weight of a set's variants (the engine's per-hit weight,
/// `src: 0x0077E1C0 [decomp]`).
#[must_use]
pub fn total_weight(set: &AtmoSet) -> u32 {
    set.variants
        .iter()
        .fold(0u32, |sum, variant| sum.saturating_add(variant.weight))
}

/// The index of the candidate `draw` picks, by accumulated weight (`_rand() % total`, subtracting
/// each entry's weight: `src: 0x0077E1C0 [decomp]`).
///
/// A zero total weight picks the first candidate (the engine's `% 0` is not defined, and a set
/// whose variants all weigh nothing is silent either way); no candidates pick nothing.
#[must_use]
pub fn pick(candidates: &[Candidate<'_>], draw: u32) -> Option<usize> {
    let total = candidates
        .iter()
        .fold(0u32, |sum, c| sum.saturating_add(c.weight));
    if total == 0 {
        return (!candidates.is_empty()).then_some(0);
    }
    let mut left = draw % total;
    for (index, candidate) in candidates.iter().enumerate() {
        if left < candidate.weight {
            return Some(index);
        }
        left -= candidate.weight;
    }
    candidates.len().checked_sub(1)
}

/// The index of the variant `draw` picks inside a set, by accumulated weight
/// (`src: 0x0077E1C0 [decomp]` picks the hit; the set's own variant pick is the same rule).
#[must_use]
pub fn pick_variant(set: &AtmoSet, draw: u32) -> Option<usize> {
    let total = total_weight(set);
    if total == 0 {
        return (!set.variants.is_empty()).then_some(0);
    }
    let mut left = draw % total;
    for (index, variant) in set.variants.iter().enumerate() {
        if left < variant.weight {
            return Some(index);
        }
        left -= variant.weight;
    }
    set.variants.len().checked_sub(1)
}

/// The request for one atmo variant: a looping 3-D voice on the environment bus, at the variant's
/// volume and falloff endpoints (`SF2-AUDIO-SETS-ATMO`, `SF2-AUDIO-3D`).
///
/// A variant whose endpoints are degenerate (the shipped ones are not) falls back to the cue
/// defaults rather than refusing to play.
#[must_use]
pub fn voice_request(clip: Clip, variant: &AtmoVariant, position: [f32; 3]) -> PlayRequest {
    let spatial = CueSpatial::new(variant.volume, variant.falloff_min, variant.falloff_max)
        .unwrap_or_else(|_| CueSpatial::defaults());
    let mut request = PlayRequest::world(
        clip,
        Vec3::new(position[0], position[1], position[2]),
        spatial,
        false,
    )
    .looped();
    request.bus = Bus::Env;
    request
}

/// The request for a set's stereo bed: a looping 2-D voice on the environment bus at the set's
/// `stereoVolume` (`SF2-AUDIO-SETS-ATMO`).
#[must_use]
pub fn bed_request(clip: Clip, set: &AtmoSet) -> PlayRequest {
    let mut request = PlayRequest::flat(clip)
        .looped()
        .with_volume(set.stereo_volume);
    request.bus = Bus::Env;
    request
}

/// Everything that can go wrong while reading a map's ambience.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmbienceError {
    /// The map carries no chunk `1000`.
    NoWorld,
    /// Chunk `1000` does not parse.
    World(String),
    /// Chunk `1010` does not parse.
    Zones(String),
}

impl std::fmt::Display for AmbienceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWorld => write!(f, "no world record (chunk {WORLD_CHUNK})"),
            Self::World(error) => write!(f, "chunk {WORLD_CHUNK}: {error}"),
            Self::Zones(error) => write!(f, "chunk {ZONES_CHUNK}: {error}"),
        }
    }
}

impl std::error::Error for AmbienceError {}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn zone(
        mode: u32,
        position: [f32; 3],
        yaw: f32,
        bounds: [[f32; 3]; 2],
        radius: f32,
    ) -> ZoneShape {
        ZoneShape {
            mode,
            position,
            yaw,
            bounds,
            radius,
        }
    }

    /// A box `±10` in x and `±5` in z around `(100, 0, 200)`, unrotated.
    fn boxed() -> ZoneShape {
        zone(
            0,
            [100.0, 0.0, 200.0],
            0.0,
            [[-10.0, 0.0, -5.0], [10.0, 5.0, 5.0]],
            0.0,
        )
    }

    #[test]
    fn a_box_contains_by_its_two_ground_axes_and_includes_its_edges() {
        let z = boxed();
        assert!(z.contains([100.0, 0.0, 200.0]), "centre");
        assert!(z.contains([109.9, 3.0, 204.9]), "inside");
        assert!(z.contains([110.0, 0.0, 205.0]), "both edges inclusive");
        assert!(!z.contains([110.1, 0.0, 200.0]), "past +x");
        assert!(!z.contains([89.9, 0.0, 200.0]), "past -x");
        assert!(!z.contains([100.0, 0.0, 205.1]), "past +z");
        assert!(
            z.contains([100.0, 999.0, 200.0]),
            "height is not tested by the plugin"
        );
    }

    #[test]
    fn a_box_turns_with_the_zone_yaw() {
        // A quarter turn swaps the two extents: 10 along x becomes 10 along z.
        let turned = zone(
            0,
            [0.0, 0.0, 0.0],
            std::f32::consts::FRAC_PI_2,
            [[-10.0, 0.0, -2.0], [10.0, 5.0, 2.0]],
            0.0,
        );
        assert!(turned.contains([0.0, 0.0, 9.0]), "local x is world z");
        assert!(!turned.contains([9.0, 0.0, 0.0]), "local z is world -x");
        assert!(turned.contains([1.5, 0.0, 9.0]));
    }

    #[test]
    fn a_radius_zone_is_a_strict_disc_on_the_ground() {
        let disc = zone(1, [300.0, 40.0, 300.0], 0.7, [[0.0; 3]; 2], 50.0);
        assert!(disc.contains([300.0, 0.0, 300.0]));
        assert!(disc.contains([330.0, 0.0, 335.0]), "30² + 35² < 50²");
        assert!(!disc.contains([330.0, 0.0, 341.0]), "30² + 41² > 50²");
        assert!(!disc.contains([300.0, 0.0, 350.0]), "the edge is outside");
        assert!(
            disc.contains([300.0, 999.0, 300.0]),
            "height is not tested by the plugin"
        );
    }

    #[test]
    fn an_unknown_mode_is_no_hit() {
        let odd = zone(2, [0.0; 3], 0.0, [[-1.0; 3], [1.0; 3]], 1.0);
        assert!(!odd.contains([0.0; 3]));
    }

    #[test]
    fn a_span_includes_both_edges_so_the_lake_window_runs_0700_to_2200() {
        // The 482 records that carry a window: (0.2917, 0.9167) = 07:00 .. 22:00.
        let span = [0.291_666_7, 0.916_666_7];
        assert!(inside_span(span, 12.0), "noon");
        assert!(inside_span(span, 7.001), "just after 07:00");
        assert!(inside_span(span, 21.999), "just before 22:00");
        assert!(!inside_span(span, 6.999), "just before 07:00");
        assert!(!inside_span(span, 22.001), "just after 22:00");
        // The edges themselves are inside to the stored f32's resolution: the boundary hour is
        // 0.2916667 of a day, which f32 holds to about a second.
        assert!(inside_span(span, 7.0 + 1e-3));
        assert!(inside_span(span, 22.0 - 1e-3));
        // The 713 mode-0 records: the whole day.
        assert!(inside_span([0.0, 1.0], 0.0));
        assert!(inside_span([0.0, 1.0], 24.0));
    }

    #[test]
    fn the_world_pair_is_night_before_seven_and_after_twenty_one() {
        assert_eq!(world_side(6.99), Side::Night);
        assert_eq!(world_side(7.0), Side::Day);
        assert_eq!(world_side(12.0), Side::Day);
        assert_eq!(world_side(21.0), Side::Day, "21:00 is still the day set");
        assert_eq!(world_side(21.01), Side::Night);
        assert_eq!(world_side(0.0), Side::Night, "midnight");
    }

    fn candidates(weights: &[u32]) -> Vec<Candidate<'static>> {
        weights
            .iter()
            .enumerate()
            .map(|(zone, &weight)| Candidate {
                zone,
                set: "base/sound/00_atmoset_test.xml",
                weight,
                distance: zone as f32,
            })
            .collect()
    }

    #[test]
    fn the_weighted_pick_follows_the_accumulated_weights() {
        let list = candidates(&[3, 1]);
        // 0..2 pick the first (weight 3), 3 picks the second.
        for draw in 0..3 {
            assert_eq!(pick(&list, draw), Some(0), "draw {draw}");
        }
        assert_eq!(pick(&list, 3), Some(1));
        assert_eq!(pick(&list, 4), Some(0), "4 % 4 = 0 wraps");
        assert_eq!(pick(&candidates(&[0, 0]), 7), Some(0), "silent fallback");
        assert_eq!(pick(&[], 0), None);
    }

    /// The same draw sequence gives the same picks, and the counts follow the weights: that is the
    /// rule "deterministic under a fixed seed" of the brief.
    #[test]
    fn the_weighted_pick_is_deterministic_and_weighted() {
        let list = candidates(&[3, 1]);
        let mut seen = [0usize; 2];
        let mut state = 0x1234_5678u32;
        let mut sequence = Vec::new();
        for _ in 0..4_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let index = pick(&list, state >> 8).unwrap_or(99);
            seen[index.min(1)] += 1;
            sequence.push(index);
        }
        let mut state = 0x1234_5678u32;
        let mut again = Vec::new();
        for _ in 0..4_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            again.push(pick(&list, state >> 8).unwrap_or(99));
        }
        assert_eq!(sequence, again);
        let ratio = seen[0] as f32 / seen[1].max(1) as f32;
        assert!(
            (2.4..3.6).contains(&ratio),
            "weights 3:1 give about 3:1, got {seen:?}"
        );
    }

    #[test]
    fn the_variant_pick_follows_the_variants_weights() {
        let set = AtmoSet {
            volume: 1.0,
            stereo: None,
            stereo_volume: 1.0,
            variants: vec![variant(1, "a"), variant(0, "b"), variant(2, "c")],
            unknown: Vec::new(),
        };
        assert_eq!(total_weight(&set), 3);
        assert_eq!(pick_variant(&set, 0), Some(0));
        assert_eq!(pick_variant(&set, 1), Some(2));
        assert_eq!(pick_variant(&set, 2), Some(2));
        assert_eq!(pick_variant(&set, 3), Some(0), "wraps");
    }

    fn variant(weight: u32, name: &str) -> AtmoVariant {
        AtmoVariant {
            volume: 0.5,
            weight,
            falloff_min: 7.0,
            falloff_max: 77.0,
            path: crate::SoundPath::new(format!("base/sound/{name}.wav")),
        }
    }

    fn clip() -> Clip {
        Clip::new(44_100, 1, vec![0i16; 441]).expect("a mono clip")
    }

    #[test]
    fn a_variant_is_a_looping_3d_voice_on_the_environment_bus() {
        let request = voice_request(clip(), &variant(1, "birds"), [1.0, 2.0, 3.0]);
        assert!(request.looping);
        assert_eq!(request.bus, Bus::Env);
        match request.placement {
            sf_sound::Placement::World { position, rule } => {
                assert_eq!(position, Vec3::new(1.0, 2.0, 3.0));
                assert!((rule.volume - 0.5).abs() < 1e-6);
                assert!((rule.ref_distance - 7.0).abs() < 1e-6);
                assert!((rule.max_distance - 77.0).abs() < 1e-6);
            }
            other => panic!("expected a world placement, got {other:?}"),
        }
    }

    #[test]
    fn a_bed_is_a_looping_2d_voice_at_the_stereo_volume() {
        let set = AtmoSet {
            volume: 0.8,
            stereo: Some(crate::SoundPath::new("base/sound/bed.wav")),
            stereo_volume: 0.35,
            variants: Vec::new(),
            unknown: Vec::new(),
        };
        let request = bed_request(clip(), &set);
        assert!(request.looping);
        assert_eq!(request.bus, Bus::Env);
        assert_eq!(request.placement, sf_sound::Placement::Flat);
        assert!((request.volume - 0.35).abs() < 1e-6);
    }

    #[test]
    fn a_degenerate_variant_falls_back_to_the_cue_defaults() {
        let mut bad = variant(1, "bad");
        bad.falloff_max = bad.falloff_min;
        let request = voice_request(clip(), &bad, [0.0; 3]);
        match request.placement {
            sf_sound::Placement::World { rule, .. } => {
                assert!((rule.ref_distance - CueSpatial::defaults().falloff_min).abs() < 1e-6);
                assert!((rule.max_distance - CueSpatial::defaults().falloff_max).abs() < 1e-6);
            }
            other => panic!("expected a world placement, got {other:?}"),
        }
    }
}
