// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's climate (chunk `0x1F40`): the weather type the map carries, and the sky, fog and
//! light that type draws.
//!
//! # The field
//!
//! Chunk `0x1F40` is `{u8 settings format, u8 weather type, u16 time of day}` in its 4-byte form
//! (`[RW]`, `docs/FORMATS.md` §6; `sf_map::views::MapSettings`), optional in `167/181` maps and
//! defaulting to time of day 100. The weather type numbers the **shipped weather tables**
//! (`script/Weather0..7.lua`, RENDER-03-14): 0 Clear, 1 Cloudy, 2 Storm, 3 Lavafog, 4 Lavafog
//! Bright, 5 Desertfog, 6 Swampfog, 7 Lavanight.
//!
//! # What the viewport draws
//!
//! The tables are already transcribed in `sf_render::lighting`
//! (`WEATHER_CLEAR`/`SKY_CLEAR`, `…_CLOUDY`, `…_STORM`, `…_LAVAFOG`, `…_DESERTFOG`), and
//! `sf_render::weather::light_of` is the one rule that picks a kind's tables and applies the
//! kind's residual where the shipped data has none. This module only maps the map's **type
//! byte** onto that call, so a climate change is previewed with the game's own sky, fog and light
//! instead of a second set of numbers:
//!
//! * 0 → [`WeatherKind::Clear`], 1 → `Overcast` (the cloudy tables; the rain/snow kinds ride the
//!   same light, RENDER-03-14), 2 → `Storm`, 3..=7 → `Fog` (the fog family's tables are the
//!   lava and desert fog; `weather::tables_of` picks by the map's own climate class);
//! * the map is lit at **noon**: the settings chunk's `u16` time of day has no decoded unit, so
//!   the preview does not guess a fraction from it ([`day_fraction`]).
//!
//! Picking a type is a preview first: the byte is mirrored into the document's settings view (the
//! scene reads it there) and, when the map's settings payload can carry a weather byte, the save
//! writes it — so a pick on a map whose `0x1F40` is the one-byte form stays a preview and the file
//! keeps its own settings.

use sf_map::MapDocument;
use sf_render::lighting::{LightmapParams, SceneLight};
use sf_render::weather::{self, Climate, WeatherKind};

/// The chunk's base id.
pub const CHUNK_ID: u16 = 0x1F40;

/// The shipped weather types, in the order `script/Weather0..7.lua` name them (RENDER-03-14).
pub const TYPES: [(u8, &str); 8] = [
    (0, "Clear"),
    (1, "Cloudy"),
    (2, "Storm"),
    (3, "Lavafog"),
    (4, "Lavafog bright"),
    (5, "Desertfog"),
    (6, "Swampfog"),
    (7, "Lavanight"),
];

/// What editing the climate can refuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClimateError {
    /// The chunk's payload is too short to carry a weather byte (it must have at least two).
    ShortPayload(usize),
    /// The number is not a shipped weather type (`0..=7`).
    UnknownType(u8),
}

impl std::fmt::Display for ClimateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClimateError::ShortPayload(n) => write!(
                f,
                "the settings chunk is {n} B; a weather byte needs its second byte"
            ),
            ClimateError::UnknownType(t) => write!(
                f,
                "{t} is not a shipped weather type (0 Clear .. 7 Lavanight)"
            ),
        }
    }
}

impl std::error::Error for ClimateError {}

/// What the viewport draws a map's climate as: the map's own type byte, or a shipped type the
/// author picked to preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClimateChoice {
    /// The type the map file carries.
    #[default]
    Map,
    /// A shipped weather type (`0..=7`), previewed (and saved when the map's settings chunk can
    /// carry the byte).
    Type(u8),
}

impl ClimateChoice {
    /// The combo's line.
    pub fn label(self) -> String {
        match self {
            ClimateChoice::Map => "Map's own".to_string(),
            ClimateChoice::Type(byte) => format!("{byte}  {}", type_name(byte)),
        }
    }
}

/// The weather type the map file carries (`None` when it carries no settings chunk or its byte
/// is 0-length).
pub fn map_type(doc: &MapDocument) -> Option<u8> {
    doc.views.settings.as_ref().and_then(|s| s.weather)
}

/// The shipped type's name.
pub fn type_name(byte: u8) -> &'static str {
    TYPES
        .iter()
        .find(|(n, _)| *n == byte)
        .map_or("unknown type", |(_, name)| *name)
}

/// The engine kind a type byte draws as (see the module's rule).
pub fn kind_of_type(byte: u8) -> Option<WeatherKind> {
    Some(match byte {
        0 => WeatherKind::Clear,
        1 => WeatherKind::Overcast,
        2 => WeatherKind::Storm,
        3..=7 => WeatherKind::Fog,
        _ => return None,
    })
}

/// The day fraction the preview lights the map at: **noon** (0.5).
///
/// The settings chunk carries a `u16` "time of day" (default 100), but its unit is not decoded —
/// `[RW]` names the field only. Rather than guess a fraction from it (100 would be midnight under
/// a `pct / 100` reading, which is not what a shipped map looks like), the preview lights every
/// map at noon and the field is kept untouched; the day's own clock belongs to the game.
pub fn day_fraction(_doc: &MapDocument) -> f32 {
    0.5
}

/// The light, fog and sky of a type byte on a climate (the shipped tables through
/// `sf_render::weather::light_of`). An unknown byte draws the clear tables.
pub fn light_of_type(byte: u8, climate: Climate, day: f32) -> (SceneLight, LightmapParams) {
    match kind_of_type(byte) {
        Some(kind) => weather::light_of(kind, climate, day),
        None => SceneLight::at_tables(
            &sf_render::lighting::WEATHER_CLEAR,
            &sf_render::lighting::SKY_CLEAR,
            day,
        ),
    }
}

/// The payload of a settings chunk with its weather byte set to `byte`. Refused for a value that
/// is not a shipped type and for a payload too short to hold one.
pub fn payload_with_type(payload: &[u8], byte: u8) -> Result<Vec<u8>, ClimateError> {
    if kind_of_type(byte).is_none() {
        return Err(ClimateError::UnknownType(byte));
    }
    let mut out = payload.to_vec();
    let Some(slot) = out.get_mut(1) else {
        return Err(ClimateError::ShortPayload(payload.len()));
    };
    *slot = byte;
    Ok(out)
}

/// The climate line the panel and the scene's notes show.
pub fn describe(byte: u8, climate: Climate, day: f32) -> String {
    format!(
        "climate: type {byte} {} ({:?}), day {:.2}",
        type_name(byte),
        climate.class,
        day
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with_settings(payload: Vec<u8>) -> MapDocument {
        let doc = MapDocument::parse(&tiny_map(&payload)).expect("the tiny map parses");
        // The parse fills the view from the chunk it read.
        assert!(doc.views.settings.is_some());
        doc
    }

    /// A one-chunk map carrying a `0x1F40` payload.
    fn tiny_map(payload: &[u8]) -> Vec<u8> {
        let chunks: Vec<(u32, u16, Vec<u8>)> = vec![(u32::from(CHUNK_ID), 1, payload.to_vec())];
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    #[test]
    fn the_type_maps_onto_the_shipped_kinds() {
        assert_eq!(kind_of_type(0), Some(WeatherKind::Clear));
        assert_eq!(kind_of_type(1), Some(WeatherKind::Overcast));
        assert_eq!(kind_of_type(2), Some(WeatherKind::Storm));
        for t in 3..=7u8 {
            assert_eq!(kind_of_type(t), Some(WeatherKind::Fog));
        }
        assert_eq!(kind_of_type(8), None);
        assert_eq!(type_name(0), "Clear");
        assert_eq!(type_name(2), "Storm");
        assert_eq!(type_name(7), "Lavanight");
        assert_eq!(type_name(9), "unknown type");
    }

    #[test]
    fn a_payload_round_trips_its_type_and_a_bad_one_is_refused() {
        let payload = [1u8, 2, 0x64, 0];
        let patched = payload_with_type(&payload, 5).expect("type 5 is a shipped type");
        assert_eq!(patched, [1u8, 5, 0x64, 0]);
        assert_eq!(
            payload_with_type(&payload, 9),
            Err(ClimateError::UnknownType(9))
        );
        assert_eq!(
            payload_with_type(&[1u8], 0),
            Err(ClimateError::ShortPayload(1))
        );
    }

    #[test]
    fn the_chunk_reads_its_type_and_the_preview_lights_at_noon() {
        let doc = doc_with_settings(vec![1, 1, 0x64, 0]);
        assert_eq!(map_type(&doc), Some(1));
        assert!(
            (day_fraction(&doc) - 0.5).abs() < 1e-6,
            "the time byte's unit is not decoded: the preview is noon"
        );
        let doc = doc_with_settings(vec![1, 3, 50, 0]);
        assert!((day_fraction(&doc) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_clear_day_and_a_lava_fog_differ_in_sky_and_fog() {
        let climate = Climate::default();
        let (clear, _) = light_of_type(0, climate, 0.5);
        let (fog, _) = light_of_type(3, climate, 0.5);
        assert_ne!(
            clear.fog_colour, fog.fog_colour,
            "the fog colour is the table's"
        );
        assert_ne!(clear.sky_sun, fog.sky_sun, "the sky is the table's");
        assert!(clear.fog_curve.is_some());
        assert!(fog.fog_curve.is_some());
        let (storm, _) = light_of_type(2, climate, 0.5);
        assert_ne!(
            storm.sun_colour, clear.sun_colour,
            "the storm's disc is dimmer"
        );
        // An unknown type draws the clear tables rather than nothing.
        let (unknown, _) = light_of_type(9, climate, 0.5);
        assert_eq!(unknown.fog_colour, clear.fog_colour);
        assert!(describe(0, climate, 0.5).contains("Clear"));
    }
}
