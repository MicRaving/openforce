// SPDX-License-Identifier: GPL-3.0-or-later
//! The end-to-end check of the script command stores (`SF2-SCRIPT-WORLD`, review 1 finding B):
//! a map's own opening, run on the real `sf2-game` world, must put quest, item, dialog and flag
//! writes into the world's stores, not only call the adapter. Every store write is gated on the
//! player existing in the map's player table, so the test also asserts that `pl_Human` is there
//! (an absent player would drop every write and leave the distinct-transition count unchanged).
//!
//! Skip when `SPELLFORCE2_INSTALL` (the Gold install) is unset.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::{Product, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_script::{Arg, GameWorld, MapBuild, ScriptHost, ScriptWorld, STEPS_PER_SECOND};

/// The spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// What a five-minute run left in the world's stores.
#[derive(Debug)]
struct Stores {
    /// `World::has_player("pl_Human")`: a row of the player table or a team's link.
    human: bool,
    players: Vec<String>,
    quests: usize,
    items: usize,
    dialogs: usize,
    conversations: usize,
    portals: usize,
    unswappable: usize,
    anims: usize,
    kits: usize,
}

/// Runs the map with the file-name prefix `prefix` of the Gold install for `seconds` of game time,
/// from the campaign start when `campaign_start` is set; `None` when the install or the map is
/// missing.
fn run_map(prefix: &str, campaign_start: bool, seconds: u64) -> Option<Stores> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let installs = Installs::with_roots(Some(root), None, None);
    let mount: ProductMount = installs
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let stem = mount.mount().keys().into_iter().find_map(|key| {
        let lower = key.to_ascii_lowercase().replace('/', "\\");
        let rest = lower.strip_prefix("base\\map\\campaign\\")?;
        let name = rest.strip_suffix(".map")?;
        (name.starts_with(prefix) && !name.contains('\\')).then(|| name.to_owned())
    })?;
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    let dir = "base\\map\\campaign";
    let map_path = format!("{dir}\\{stem}.map");
    let platform = format!("{dir}\\{stem}\\script\\_{stem}.lua");
    let patch = format!("{dir}\\{stem}\\script\\_scriptsavegamepatch.lua");
    let tag = format!("_{stem}");
    let map_bytes = mount.read(&normalise(&map_path)).expect("the map");
    let has_patch = mount.contains(&normalise(&patch));
    let mount = Rc::new(mount);

    let mut host = ScriptHost::new(0x5F32_0010);
    let files = Rc::clone(&mount);
    host.set_file_source(move |path| files.read(&normalise(path)).ok());
    let report = host.build_map(&MapBuild {
        platform: &platform,
        tag: &tag,
        script_list: false,
        map: &map_path,
        map_bytes: Some(&map_bytes),
        patch: has_patch.then_some(patch.as_str()),
    });
    assert!(report.failures.is_empty(), "{:?}", report.failures);

    let map = sf2_map::Map::parse(&map_bytes).expect("the map parses");
    let mut started: World = World::load(&map, &stack, Product::Gold).expect("the world loads");
    if campaign_start {
        started.start_campaign(&stack, 26, Some([100.0, 100.0]));
    }
    let mut world = GameWorld::new(started);
    let mut main = host.main.borrow_mut();
    world.run(&mut main, seconds * STEPS_PER_SECOND);

    let w = world.world();
    let mut items = 0usize;
    for kind in 1..=3 {
        for id in 0..2000 {
            for player in ["pl_Human", "pl_Human1"] {
                if w.inventory().item_count(player, kind, id) != 0 {
                    items += 1;
                }
            }
        }
    }
    Some(Stores {
        human: w.has_player("pl_Human"),
        players: w.players().iter().map(|p| p.name.clone()).collect(),
        quests: w.quests().len(),
        items: items + w.inventory().len(),
        dialogs: w.dialogs().dialogs().count(),
        conversations: w.dialogs().conversations().count(),
        portals: w.script_flags().portals().count(),
        unswappable: w.script_flags().unswappable().len(),
        anims: w.script_flags().anims().len(),
        kits: w.script_flags().kits().len(),
    })
}

/// A malformed argument list (missing words) is a no-op or false, never a panic and never a write
/// on a guessed default (review 1 finding G).
#[test]
fn malformed_argument_lists_write_nothing() {
    let Some(root) = std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty()) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let installs = Installs::with_roots(Some(PathBuf::from(root)), None, None);
    let mount = installs
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    let bytes = mount
        .read(&normalise("base\\map\\campaign\\p300_westguard.map"))
        .expect("the map");
    let map = sf2_map::Map::parse(&bytes).expect("the map parses");
    let mut world =
        GameWorld::new(World::load(&map, &stack, Product::Gold).expect("the world loads"));
    let before = (
        world.world().quests().len(),
        world.world().inventory().len(),
    );
    for class in [
        "CScriptActionSetQuestState",
        "CScriptActionPlayerGiveItem",
        "CScriptActionPlayerTakeItem",
        "CScriptActionPlayerTransferGood",
    ] {
        world.action(class, &[]);
        world.action(class, &[Arg::str("pl_Human")]);
    }
    assert_eq!(
        (
            world.world().quests().len(),
            world.world().inventory().len()
        ),
        before,
        "a short argument list changed a store"
    );
    assert!(!world.condition("CScriptConditionQuestState", &[]));
    assert!(!world.condition("CScriptConditionPlayerHasItem", &[Arg::str("pl_Human")]));
}

#[test]
fn p300_opening_reaches_the_quest_item_and_dialog_stores() {
    let Some(stores) = run_map("p300", false, 300) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p300");
        return;
    };
    println!("p300 stores after five minutes: {stores:#?}");
    // `pl_Human` is not a row of the player table: the team `tm_Team1` links it (SF2-WORLD-PLAYERS).
    assert!(
        stores.human,
        "p300 does not know pl_Human: {:?}",
        stores.players
    );
    assert!(stores.quests > 0, "no quest write reached the store");
    assert!(stores.items > 0, "no item or good write reached the store");
    assert!(
        stores.dialogs + stores.conversations > 0,
        "no dialog write reached the store"
    );
    assert!(
        stores.unswappable > 0,
        "no FigureSetUnswappable reached the store"
    );
    assert!(stores.anims > 0, "no PlayOneTimeAnim reached the store");
    assert!(stores.kits > 0, "no TransferPlayerkit reached the store");
    // `stores.portals` is printed only: p300's opening enables no portal.
    let _ = stores.portals;
}

#[test]
fn p301_opening_reaches_the_stores_when_the_install_carries_it() {
    let Some(stores) = run_map("p301", true, 300) else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p301");
        return;
    };
    println!("p301 stores after five minutes: {stores:#?}");
    assert!(
        stores.human,
        "p301 does not know pl_Human: {:?}",
        stores.players
    );
    // Measured: no quest or item write in 300 s on p301 (the trace's `SetQuestState('pl_Human',
    // 'Prolog', ...)` follows a trigger this world does not produce yet, SF2-SCRIPT-OPEN), so only
    // the dialog store is asserted here; the player is known, so this is not a dropped write.
    assert!(
        stores.dialogs + stores.conversations > 0,
        "no dialog write reached the store"
    );
}
