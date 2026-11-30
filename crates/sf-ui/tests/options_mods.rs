// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods tab lists the options the loaded mods offer (ours, r70). The registry is process-wide,
//! so this lives in an integration test of its own.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_ui::modspage::{ModsEntry, OptionRow, RowKind};
use sf_ui::options::{specs_of, Kind, Settings, ENHANCEMENTS_MODE};
use sf_ui::options_mods::set_mod_options;

fn row(key: &str, label: &str, kind: RowKind, default: i32) -> OptionRow {
    OptionRow {
        key: key.to_string(),
        label: label.to_string(),
        kind,
        value: default,
        default,
    }
}

#[test]
fn a_mods_options_become_rows_of_the_mods_tab() {
    assert_eq!(specs_of(ENHANCEMENTS_MODE).count(), 1);
    set_mod_options(&[ModsEntry {
        id: "m".into(),
        name: "M".into(),
        version: "1".into(),
        options: vec![
            row("m.hard", "Hard mode", RowKind::Bool, 0),
            row("m.gold", "Gold rate", RowKind::Int { min: 1, max: 9 }, 5),
            row(
                "m.theme",
                "Theme",
                RowKind::Choice(vec!["Light".into(), "Dark".into(), "Gold".into()]),
                1,
            ),
        ],
    }]);
    let specs: Vec<_> = specs_of(ENHANCEMENTS_MODE).collect();
    assert_eq!(specs.len(), 4);
    let rows: Vec<u8> = specs.iter().map(|s| s.row).collect();
    assert_eq!(rows, vec![0, 1, 2, 3]);
    let [_, hard, gold, theme] = specs.as_slice() else {
        panic!("four rows");
    };
    assert_eq!(hard.kind, Kind::Check);
    assert_eq!(gold.kind, Kind::Slider { min: 1, max: 9 });
    assert!(matches!(theme.kind, Kind::Choice(_)));
    assert_eq!((hard.section, hard.key), ("Mods", "m.hard"));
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
