// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods tab lists the options the loaded mods offer (ours, MOD-OPT-01). The registry is
//! process-wide, so this lives in an integration test of its own.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_ui::modspage::RowKind;
use sf_ui::options::{specs_of, Kind, Settings, ENHANCEMENTS_MODE};
use sf_ui::options_mods::{description, sections, set_sections, OptionSpec, SectionSpec};

fn option(key: &str, label: &str, description: &str, kind: RowKind, default: i32) -> OptionSpec {
    OptionSpec {
        key: key.to_string(),
        label: label.to_string(),
        description: description.to_string(),
        kind,
        default,
    }
}

#[test]
fn a_mods_options_become_rows_of_the_mods_tab() {
    // Without a mod the tab holds its own ragdoll row and no section; a mod's options follow it.
    assert_eq!(specs_of(ENHANCEMENTS_MODE).count(), 1);
    assert!(sections().is_empty());
    set_sections(&[SectionSpec {
        id: "m".into(),
        name: "M".into(),
        version: "1.0.0".into(),
        options: vec![
            option("m.hard", "Hard mode", "A harder game.", RowKind::Bool, 0),
            option(
                "m.gold",
                "Gold rate",
                "",
                RowKind::Int { min: 1, max: 9 },
                5,
            ),
            option(
                "m.theme",
                "Theme",
                "",
                RowKind::Choice(vec!["Light".into(), "Dark".into(), "Gold".into()]),
                1,
            ),
        ],
    }]);
    let specs: Vec<_> = specs_of(ENHANCEMENTS_MODE).collect();
    assert_eq!(specs.len(), 4);
    let [ragdolls, hard, gold, theme] = specs.as_slice() else {
        panic!("four rows");
    };
    assert_eq!(ragdolls.key, "Ragdolls");
    assert_eq!(hard.kind, Kind::Check);
    assert_eq!(gold.kind, Kind::Slider { min: 1, max: 9 });
    assert!(matches!(theme.kind, Kind::Choice(_)));
    assert_eq!((hard.section, hard.key), ("Mods", "m.hard"));
    // The section header carries the mod's name and version, and holds the three rows.
    let secs = sections();
    assert_eq!(secs.len(), 1);
    assert_eq!(secs[0].name, "M");
    assert_eq!(secs[0].version, "1.0.0");
    assert_eq!((secs[0].first, secs[0].count), (0, 3));
    // The description is the row's tooltip; an option without one has none (the tooltip falls
    // back to the label).
    assert_eq!(description(hard.label), Some("A harder game."));
    assert!(description(gold.label).is_none());
    // The defaults come from the mod, the values clamp and survive the settings file.
    let mut s = Settings::defaults();
    assert_eq!(s.value(gold), 5);
    s.set_spec(gold, 40);
    s.set_spec(theme, 2);
    s.set_spec(hard, 1);
    let back = Settings::from_text(&s.to_text());
    assert_eq!(back.get("Mods", "m.gold"), Some(9));
    assert_eq!(back.get("Mods", "m.theme"), Some(2));
    assert_eq!(back.get("Mods", "m.hard"), Some(1));
    // A second registration of the same options adds nothing (no leak, same rows).
    let again = specs_of(ENHANCEMENTS_MODE).count();
    assert_eq!(again, 4);
}
