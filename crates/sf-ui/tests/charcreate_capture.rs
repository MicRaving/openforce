// SPDX-License-Identifier: GPL-3.0-or-later
//! The character-creation screen rendered offscreen from the install (M-A lane L5).
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the unpacked art (`SPELLFORCE_CORPUS`); every
//! test **skips** when either is absent. `SF_UI_OUT` names the directory the PNGs go to.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_game::avatar::{Archetype, Stat};
use sf_ui::charcreate::Mode;
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::widget::Widget;
use sf_ui::{
    AbilityNames, AddOns, AssetLoader, CharAction, CharCreate, CharEntry, CharOutcome, DirSource,
    CANVAS_HEIGHT,
};

struct Env {
    install: PathBuf,
    corpus: PathBuf,
}

fn env() -> Option<Env> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    Some(Env {
        install: dir("SPELLFORCE_INSTALL")?,
        corpus: dir("SPELLFORCE_CORPUS")?,
    })
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn saved() -> Vec<CharEntry> {
    ["MicRaving", "Grarg", "Lyra"]
        .iter()
        .enumerate()
        .map(|(i, name)| CharEntry {
            name: (*name).to_string(),
            label: format!("{name}~Save{i}"),
            level: 1 + 14 * i as u8,
            stats: [27, 25, 26, 124, 40, 40, 124],
            school: Some(7),
            spec: 2,
        })
        .collect()
}

fn build(env: &Env) -> (CharCreate, FontSet) {
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let abilities = AbilityNames::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
    let screen = CharCreate::new(
        &mut loader,
        &strings,
        abilities,
        AddOns::detect(&env.install),
        40,
        saved(),
        sf_ui::Campaign::OrderOfDawn,
    )
    .unwrap();
    (screen, fonts)
}

#[test]
fn the_creation_screen_draws_with_the_install_art_and_text() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (mut cc, fonts) = build(&env);
    cc.text('G');
    cc.text('r');
    cc.text('a');
    let report = sf_ui::render_png(cc.screen(), &fonts, &out_dir().join("charcreate.png")).unwrap();
    assert!(report.skin_texels > 100_000, "the art drew");
    assert!(report.glyph_texels > 0, "the captions drew");
    assert!(report.missing_faces.is_empty());
    for w in cc.screen().widgets() {
        match w {
            Widget::Image(i) => assert!(i.skin.missing_textures().is_empty(), "{}", i.name),
            Widget::Stretched(i) => assert!(i.skin.missing_textures().is_empty(), "{}", i.name),
            Widget::Nine(i, _) => assert!(i.skin.missing_textures().is_empty(), "{}", i.name),
            Widget::Fill(_) => {}
            Widget::Button(b) => {
                assert!(b.skins.normal.missing_textures().is_empty(), "{}", b.name)
            }
            Widget::Label(l) => assert!(!l.text.contains("<has no entry>"), "{}", l.name),
        }
    }
    let label = |name: &str| -> String {
        cc.screen()
            .widgets()
            .iter()
            .find_map(|w| match w {
                Widget::Label(l) if l.name == name => Some(l.text.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(label("lbTitle"), "CAMPAIGN");
    assert_eq!(label("lbHeaderChar"), "NEW CHARACTER");
    assert_eq!(label("lbHeaderAbility"), "ABILITIES");
    assert_eq!(label("lbHeaderSpecial"), "SPECIALIZATION");
    assert_eq!(label("lbHeaderStats"), "STATS");
    assert_eq!(label("lbSkipPrologue"), "Skip Prologue");
    assert_eq!(label("lbStat0"), "Strength");
    assert_eq!(label("lbStat6"), "Charisma");
    assert_eq!(label("lbStatValue0"), "25");
    assert_eq!(label("lbPointsNumber"), "30");
    assert_eq!(
        label("edName"),
        "Gra|",
        "the first character replaces the default name"
    );
}

#[test]
fn clicking_changes_the_choice_and_accept_hands_it_over() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (mut cc, fonts) = build(&env);
    // Click a school button, a specialisation and a stat arrow through the pointer path.
    let click = |cc: &mut CharCreate, name: &str| -> Option<CharOutcome> {
        let rect = cc
            .screen()
            .widgets()
            .iter()
            .find_map(|w| match w {
                Widget::Button(b) if b.name == name => Some(b.rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no button {name}"));
        let (x, y) = (rect.x + 3, rect.y + 3);
        cc.pointer_move(x, y);
        cc.pointer_down(x, y);
        cc.pointer_up(x, y)
    };
    assert!(click(&mut cc, "btArchetype2").is_none());
    assert_eq!(cc.choice().archetype, Archetype::HeavyFighter);
    assert!(click(&mut cc, "btSpec3").is_none());
    assert_eq!(cc.choice().spec, 3);
    // Accept stays off until the whole pool is spent.
    assert!(click(&mut cc, "btAcceptMain").is_none());
    // Strength is row 0, Wisdom row 5: put the 30 points on Strength (cap 40) and Wisdom.
    for _ in 0..15 {
        assert!(click(&mut cc, "btStatUp0").is_none());
    }
    assert_eq!(cc.choice().stat(Stat::Strength), 40);
    for _ in 0..15 {
        assert!(click(&mut cc, "btStatUp5").is_none());
    }
    assert_eq!(cc.choice().points_left(), 0);
    assert!(click(&mut cc, "btStatDown0").is_none());
    assert_eq!(cc.choice().stat(Stat::Strength), 39);
    assert!(click(&mut cc, "btStatUp0").is_none());
    assert!(click(&mut cc, "btFemale").is_none());
    assert!(cc.choice().female);
    // S-002: the chosen sex is drawn lit (its `_pressed` picture) and the other plain, both
    // clickable.
    let look = |s: &sf_ui::skin::Skin| {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.hash_look(&mut h);
        h.finish()
    };
    let sex = |cc: &CharCreate, name: &str| -> (bool, bool) {
        cc.screen()
            .widgets()
            .iter()
            .find_map(|w| match w {
                Widget::Button(b) if b.name == name => {
                    Some((look(&b.skins.normal) == look(&b.skins.pressed), b.enabled))
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(sex(&cc, "btFemale"), (true, true), "chosen: lit");
    assert_eq!(sex(&cc, "btMale"), (false, true), "other: plain");
    assert!(click(&mut cc, "btMale").is_none());
    assert_eq!(sex(&cc, "btMale"), (true, true));
    assert_eq!(sex(&cc, "btFemale"), (false, true));
    assert!(click(&mut cc, "btFemale").is_none());
    sf_ui::render_png(
        cc.screen(),
        &fonts,
        &out_dir().join("charcreate_fighter.png"),
    )
    .unwrap();

    match click(&mut cc, "btAcceptMain") {
        Some(CharOutcome::Start(choice)) => {
            assert_eq!(choice.archetype, Archetype::HeavyFighter);
            assert_eq!(choice.spec, 3);
            assert_eq!(choice.name, "Hero");
        }
        other => panic!("accept should start the game, got {other:?}"),
    }
    // An empty name cannot be accepted.
    for _ in 0..10 {
        cc.backspace();
    }
    assert!(click(&mut cc, "btAcceptMain").is_none());
    assert_eq!(click(&mut cc, "btBackMain"), Some(CharOutcome::Back));
}

#[test]
fn the_saved_characters_are_listed_and_one_can_be_picked() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (mut cc, fonts) = build(&env);
    assert!(cc.act(CharAction::ToggleMode).is_none());
    assert_eq!(cc.mode(), Mode::Load);
    // Accept is off until a character is picked.
    assert!(cc.act(CharAction::Accept).is_none());
    cc.act(CharAction::Pick(1));
    assert_eq!(cc.selected(), Some(1));
    sf_ui::render_png(cc.screen(), &fonts, &out_dir().join("charcreate_load.png")).unwrap();
    match cc.act(CharAction::Accept) {
        Some(CharOutcome::Start(choice)) => {
            assert_eq!(choice.name, "Grarg");
            assert_eq!(choice.level, 15);
            assert_eq!(choice.stat(Stat::Intelligence), 124);
        }
        other => panic!("expected the picked character, got {other:?}"),
    }
}

/// bowfix F1 (PLAY-01-16/-19): the predefined panel names its hero in the screen's one `edName`
/// field, so typed text must reach the hero the shell starts. Before, `text`/`backspace` took
/// input only on the create panel and the field was inert here.
#[test]
fn a_predefined_hero_takes_the_typed_name() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (mut cc, _fonts) = build(&env);
    cc.set_predefined(vec![sf_ui::charcreate::PredefinedHero {
        level: 1,
        ability: None,
        stats: [25; 7],
    }]);
    assert_eq!(cc.mode(), Mode::Predefined);
    for c in "Aryn".chars() {
        cc.text(c);
    }
    assert_eq!(cc.choice().name, "Aryn", "the field takes the typed name");
    cc.backspace();
    assert_eq!(cc.choice().name, "Ary");
    match cc.act(CharAction::Accept) {
        Some(CharOutcome::StartPredefined(0)) => {}
        other => panic!("expected the picked predefined hero, got {other:?}"),
    }
    // The field stays inert on the save list (it edits a save's name, not a new hero's).
    cc.act(CharAction::ToggleMode);
    cc.act(CharAction::ToggleMode);
    assert_eq!(cc.mode(), Mode::Load);
    cc.text('x');
    assert_eq!(cc.choice().name, "Ary");
}
