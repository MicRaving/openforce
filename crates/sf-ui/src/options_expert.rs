// SPDX-License-Identifier: GPL-3.0-or-later
//! The **Expert** page of the Graphics settings (ours, owner 2026-12-09, lane xpanel44): the
//! player-meaningful subset of the Extreme light's tuning, one slider per number, each with its
//! default and a reset. The raw tuning (`sf_render::xtune`, `sf_render::devtweak::Lab`) stays for
//! developers (the dev menu's Lighting lab page); this page picks twelve of its rows.
//!
//! * A row is stored as `Expert.<Key> = round(value * 100)` in the settings file, applies at once
//!   (`Honour::Now`) through [`apply`], and a missing key is the row's default, so an old file and
//!   a fresh install draw the frame as shipped.
//! * Nearly every row acts at **Lighting Extreme** only (the page says so); below it the Extreme
//!   passes do not run and the rows change nothing. The two glow rows act at night.
//! * The page is a mode of the options dialog that has no tab: the Graphics page's "Expert..."
//!   button opens it, its Back button returns.
//! * Presentation only: the sim never reads a row.

use crate::options::{Honour, Kind, Spec};
use sf_render::devtweak::Lab;
use sf_render::xtune::K;

/// The page's index among the dialog's modes (after the five tabs).
pub const MODE: usize = 5;
/// The settings section of the rows.
pub const SECTION: &str = "Expert";
/// The stored integer is the value times this.
pub const SCALE: f32 = 100.0;

/// What a row drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A row of the tuning registry (`sf_render::xtune`), by name.
    Tune(&'static str),
    /// A row of the lighting lab's table (`sf_render::devtweak`).
    Lab(Lab),
}

/// One row of the page.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// The settings key (`Expert.<key>`).
    pub key: &'static str,
    /// The label's id (ours, `0xF3A0..`) and its English text.
    pub label: u16,
    pub text: &'static str,
    /// The tooltip (English; a key of `own_text`).
    pub tip: &'static str,
    pub target: Target,
    pub min: f32,
    pub max: f32,
    /// What the renderer runs at when nothing moved the row.
    pub def: f32,
}

/// The default of a registry row, as the renderer has it (so a changed default moves with it).
#[allow(clippy::indexing_slicing)] // `K` is the table's own index (checked by its tests)
const fn kdef(key: sf_render::xtune::K) -> f32 {
    sf_render::xtune::KNOBS[key as usize].def
}

/// The stored integer of a value.
pub const fn scaled(v: f32) -> i32 {
    (v * SCALE + if v < 0.0 { -0.5 } else { 0.5 }) as i32
}

const fn row(
    key: &'static str,
    label: u16,
    text: &'static str,
    tip: &'static str,
    target: Target,
    (min, max, def): (f32, f32, f32),
) -> Row {
    Row {
        key,
        label,
        text,
        tip,
        target,
        min,
        max,
        def,
    }
}

/// How many rows the page has.
pub const COUNT: usize = 12;

/// The rows, in reading order (two columns of six).
pub const ROWS: [Row; COUNT] = [
    row(
        "EyeAdaptation",
        0xF3A0,
        "Eye adaptation",
        "How far the exposure follows the brightness of the picture: 0 keeps it fixed, higher lets \
         it brighten in the dark and dim in the glare. Lighting Extreme only.",
        Target::Tune("xgi.adapt"),
        (0.0, 1.0, kdef(K::Adapt)),
    ),
    row(
        "Contrast",
        0xF3A1,
        "Contrast",
        "The depth of the blacks and the punch of the lights. Lighting Extreme only.",
        Target::Tune("xgi.contrast"),
        (0.7, 1.6, kdef(K::Contrast)),
    ),
    row(
        "Saturation",
        0xF3A2,
        "Saturation",
        "How strong the colours are. Lighting Extreme only.",
        Target::Tune("xgi.saturation"),
        (0.5, 1.6, kdef(K::Saturation)),
    ),
    row(
        "BloomStrength",
        0xF3A3,
        "Bloom strength",
        "How much bright lights glow into their surroundings. Lighting Extreme only.",
        Target::Tune("xgi.bloom"),
        (0.0, 0.4, kdef(K::BloomStrength)),
    ),
    row(
        "BounceLight",
        0xF3A4,
        "Bounce light",
        "How much light bounces off lit surfaces onto their neighbours. Lighting Extreme only.",
        Target::Tune("xgi.ssgi_gain"),
        (0.0, 6.0, kdef(K::SsgiGain)),
    ),
    row(
        "FireBrightness",
        0xF3A5,
        "Fire and lantern light",
        "The brightness of fires, lanterns and glowing magic on the ground. Lighting Extreme only.",
        Target::Tune("xgi.light_gain"),
        (0.5, 6.0, kdef(K::LightGain)),
    ),
    row(
        "NightBrightness",
        0xF3A6,
        "Night brightness",
        "How bright the moonlit night is: low is dark, high is almost day. Lighting Extreme only.",
        Target::Tune("xgi.night_ambient"),
        (0.1, 1.5, kdef(K::NightAmbient)),
    ),
    row(
        "FogDensity",
        0xF3A7,
        "Fog density",
        "The thickness of the fog and haze. Lighting Extreme only.",
        Target::Lab(Lab::FogDensity),
        (0.25, 4.0, 1.0),
    ),
    row(
        "ShadowSoftness",
        0xF3A8,
        "Shadow softness",
        "How soft the edges of the sun's and moon's shadows are. Lighting Extreme only.",
        Target::Lab(Lab::ShadowSoft),
        (0.0, 4.0, 1.0),
    ),
    row(
        "OcclusionStrength",
        0xF3A9,
        "Occlusion strength",
        "How dark the corners and creases get where surfaces meet. Lighting Extreme only.",
        Target::Lab(Lab::AoStrength),
        (0.0, 4.0, sf_render::xscreen::AO_POWER),
    ),
    row(
        "AirGlow",
        0xF3AA,
        "Glow in the air",
        "The glow of lanterns and fires in the night air. Lighting Extreme only.",
        Target::Tune("xgi.air_glow"),
        (0.0, 1.0, kdef(K::AirGlow)),
    ),
    row(
        "LitWindows",
        0xF3AB,
        "Lit windows",
        "How brightly the windows glow at night. Lighting Extreme only.",
        Target::Tune("xgi.window_glow"),
        (0.0, 6.0, kdef(K::WindowGlow)),
    ),
];

/// The Graphics page's button that opens the page.
pub const LABEL_BUTTON: u16 = 0xF3B0;
/// The page's caption.
pub const LABEL_PAGE: u16 = 0xF3B1;
/// The page's Back button (to the Graphics page).
pub const LABEL_BACK: u16 = 0xF3B2;
/// The page's reset button.
pub const LABEL_RESET: u16 = 0xF3B3;
/// The line under the title: what the page acts on.
pub const LABEL_NOTE: u16 = 0xF3B4;

pub const TEXT_BUTTON: &str = "Expert...";
pub const TEXT_PAGE: &str = "Expert lighting";
pub const TEXT_BACK: &str = "Back to Graphics";
pub const TEXT_RESET: &str = "Reset expert settings";
pub const TEXT_NOTE: &str =
    "Most of these act at Lighting Extreme only; every slider starts at its default.";
/// The tooltip of the Expert button.
pub const TIP_BUTTON: &str = "Fine-tune the Extreme light: exposure, contrast, colour, bloom, \
     bounce light, fire and night brightness, fog, shadows and occlusion. Most rows act at \
     Lighting Extreme only.";
/// The tooltip of the reset button.
pub const TIP_RESET: &str = "Puts every slider of this page back to its default.";

/// The captions of the page's own labels (the row labels come from [`ROWS`]).
pub const LABELS: [(u16, &str); 5] = [
    (LABEL_BUTTON, TEXT_BUTTON),
    (LABEL_PAGE, TEXT_PAGE),
    (LABEL_BACK, TEXT_BACK),
    (LABEL_RESET, TEXT_RESET),
    (LABEL_NOTE, TEXT_NOTE),
];

/// The English text of one of the page's labels (a row's or one of [`LABELS`]).
pub fn label_text(id: u16) -> Option<&'static str> {
    LABELS
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, t)| *t)
        .or_else(|| ROWS.iter().find(|r| r.label == id).map(|r| r.text))
}

/// The tooltip of a label of the page (English), if it has one.
pub fn tip_of(label: u16) -> Option<&'static str> {
    if label == LABEL_BUTTON {
        return Some(TIP_BUTTON);
    }
    if label == LABEL_RESET {
        return Some(TIP_RESET);
    }
    ROWS.iter().find(|r| r.label == label).map(|r| r.tip)
}

/// Every English text the page draws (the keys of `own_text`).
pub fn own_texts() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = LABELS.iter().map(|(_, t)| *t).collect();
    out.push(TIP_BUTTON);
    out.push(TIP_RESET);
    for r in &ROWS {
        out.push(r.text);
        out.push(r.tip);
    }
    out
}

/// The `Spec` of row `i` (page [`MODE`], row `i`).
#[allow(clippy::indexing_slicing)] // a const index into the table, checked at compile time
pub const fn spec(i: usize) -> Spec {
    let r = &ROWS[i];
    Spec {
        mode: MODE as u8,
        row: i as u8,
        section: SECTION,
        key: r.key,
        label: r.label,
        tip: 0,
        kind: Kind::Slider {
            min: scaled(r.min),
            max: scaled(r.max),
        },
        default: scaled(r.def),
        honour: Honour::Now,
    }
}

/// The value row `r` has in `s` (the stored one, else its default).
pub fn value_of(s: &crate::Settings, r: &Row) -> f32 {
    s.int(SECTION, r.key, scaled(r.def)) as f32 / SCALE
}

/// Write one row's value into the renderer's own setting. Returns the value it took.
pub fn write(r: &Row, value: f32) -> f32 {
    let v = value.clamp(r.min, r.max);
    match r.target {
        Target::Tune(name) => {
            sf_render::xtune::set(name, v);
        }
        Target::Lab(key) => sf_render::devtweak::set_lab(key, v),
    }
    v
}

/// The integers last applied, per row (`None` before the first apply).
static LAST: std::sync::Mutex<[Option<i32>; COUNT]> = std::sync::Mutex::new([None; COUNT]);

/// Apply the page's rows from `s`. A row is written when its stored value changed since the last
/// call (the first call writes every row), so a live edit of the developer's lab survives a later
/// apply of unchanged settings.
pub fn apply(s: &crate::Settings) {
    let Ok(mut last) = LAST.lock() else {
        return;
    };
    for (r, seen) in ROWS.iter().zip(last.iter_mut()) {
        let now = s.int(SECTION, r.key, scaled(r.def));
        if *seen != Some(now) {
            write(r, now as f32 / SCALE);
            *seen = Some(now);
        }
    }
}

/// Forget what [`apply`] last wrote (the next call writes every row again).
pub fn forget_applied() {
    if let Ok(mut last) = LAST.lock() {
        *last = [None; COUNT];
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// Every row names a real row of the renderer, its range holds its default, and its stored
    /// default is the renderer's own default (so a fresh install draws the frame as shipped).
    #[test]
    fn every_row_names_a_renderer_row_and_starts_at_its_default() {
        let mut keys = std::collections::BTreeSet::new();
        for r in &ROWS {
            assert!(keys.insert(r.key), "{} twice", r.key);
            assert!(r.min <= r.def && r.def <= r.max, "{}", r.key);
            assert!(!r.text.is_empty() && !r.tip.is_empty(), "{}", r.key);
            match r.target {
                Target::Tune(name) => {
                    let k = sf_render::xtune::find(name).unwrap_or_else(|| panic!("{name}"));
                    assert!((k.def - r.def).abs() < 1e-4, "{}: default {}", name, k.def);
                    assert!(k.min <= r.min && r.max <= k.max, "{name}: range");
                }
                Target::Lab(key) => {
                    let lab = sf_render::devtweak::LAB_ROWS
                        .iter()
                        .find(|l| l.key == key)
                        .unwrap();
                    assert!((lab.def - r.def).abs() < 1e-4, "{}: default", r.key);
                    assert!(lab.min <= r.min && r.max <= lab.max, "{}: range", r.key);
                }
            }
        }
        let ids: std::collections::BTreeSet<u16> = ROWS
            .iter()
            .map(|r| r.label)
            .chain(LABELS.iter().map(|(i, _)| *i))
            .collect();
        assert_eq!(ids.len(), COUNT + LABELS.len(), "one id per label");
    }

    /// The settings text round trip: a changed row is stored as an integer of hundredths and read
    /// back, an untouched row is its default.
    #[test]
    fn a_row_round_trips_through_the_settings_text() {
        let mut s = crate::Settings::defaults();
        let contrast = &ROWS[1];
        assert!((value_of(&s, contrast) - ROWS[1].def).abs() < 1e-2);
        let sp = spec(1);
        s.set_spec(&sp, 143);
        let text = s.to_text();
        assert!(text.contains("Expert.Contrast = 143"), "{text}");
        let back = crate::Settings::from_text(&text);
        assert!((value_of(&back, contrast) - 1.43).abs() < 1e-6);
        assert!(
            (value_of(&back, &ROWS[0]) - ROWS[0].def).abs() < 1e-2,
            "untouched"
        );
    }

    /// Apply writes the renderer's rows once per change and leaves a later live edit alone while
    /// the stored value stays.
    #[test]
    fn apply_writes_each_changed_row_once() {
        forget_applied();
        sf_render::xtune::reset_all();
        let mut s = crate::Settings::defaults();
        s.set_spec(&spec(3), 25);
        apply(&s);
        assert_eq!(sf_render::xtune::value("xgi.bloom"), Some(0.25));
        // A developer's live edit; the same stored value does not overwrite it.
        sf_render::xtune::set("xgi.bloom", 0.05);
        apply(&s);
        assert_eq!(sf_render::xtune::value("xgi.bloom"), Some(0.05));
        s.set_spec(&spec(3), 30);
        apply(&s);
        assert_eq!(sf_render::xtune::value("xgi.bloom"), Some(0.30));
        sf_render::xtune::reset_all();
        forget_applied();
    }
}
