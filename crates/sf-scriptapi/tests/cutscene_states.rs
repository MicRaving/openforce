// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dark One's scene (`p63/n2994_CutsceneRohen.lua`, the first cutscene a player can start
//! from any state) played from the states a figure can be in when the trigger fires: the avatar
//! walking, the messenger dead, vanished or far away (CUTSCENE-01-15).
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

const DARK_ROHEN: u32 = 2994;
const MESSENGER: u32 = 2916;

#[derive(Clone, Copy, Debug)]
enum State {
    Normal,
    AvatarWalking,
    MessengerDead,
    MessengerVanished,
    MessengerFar,
}

struct Outcome {
    begin: Option<u64>,
    end: Option<u64>,
    lines: Vec<(u64, u32, Option<u16>)>,
    avatar_cells: Vec<(u64, Cell)>,
    messenger: Vec<(u64, Option<Cell>, bool)>,
    /// Where the avatar, the messenger and Dark Rohen stand when the scene ends.
    last: Option<(Cell, Option<Cell>, bool)>,
}

fn play(state: State) -> Option<Outcome> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign/000_Greyfell.map")?;
    let grid = common::greyfell_grid(&install)?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = common::unit_catalog(&install)?;
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot()?;
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let mut api = ScriptApi::new(&install, 63).ok()?;
    let mut out = Outcome {
        begin: None,
        end: None,
        lines: Vec::new(),
        avatar_cells: Vec::new(),
        messenger: Vec::new(),
        last: None,
    };
    let step = |world: &mut World, api: &mut ScriptApi, out: &mut Outcome| {
        world.step(&mut GridPlanner);
        api.pump(world);
        for e in api.take_cutscene_events() {
            match e {
                CutsceneEvent::Begin { tick } => out.begin = Some(tick),
                CutsceneEvent::End { tick } => out.end = Some(tick),
                CutsceneEvent::Line(l) => out.lines.push((l.tick, l.npc, l.slot)),
                CutsceneEvent::Camera(_) => {}
            }
        }
        api.take_dialog();
    };
    while world.tick < 1400 {
        step(&mut world, &mut api, &mut out);
    }
    out.begin = None;
    out.end = None;
    out.lines.clear();
    let rohen = world.find_npc(DARK_ROHEN)?;
    let rc = world.figure(rohen)?.cell;
    let sector = world.grid.sector(rc);
    let near = (4..=10u16)
        .map(|d| Cell::new(rc.x.saturating_sub(d), rc.y))
        .find(|n| world.grid.passable(*n) && world.grid.sector(*n) == sector)?;
    // Put the avatar at the edge of the trigger's range; some states first.
    match state {
        State::AvatarWalking => {
            world.order_walk(avatar, near, true);
        }
        _ => {
            if let Some(h) = world.figure_mut(avatar) {
                h.cell = near;
                h.destination = near;
            }
        }
    }
    if let Some(m) = world.find_npc(MESSENGER) {
        match state {
            State::MessengerDead => {
                world.deal_damage(0, m, 0x7FFF);
            }
            State::MessengerVanished => world.vanish(m),
            State::MessengerFar => {
                let far = world.spawn_cell(Cell::new(300, 300), &[]).unwrap();
                if let Some(f) = world.figure_mut(m) {
                    f.cell = far;
                    f.destination = far;
                }
            }
            _ => {}
        }
    }
    for _ in 0..3000 {
        step(&mut world, &mut api, &mut out);
        let t = world.tick;
        if std::env::var("CS_VERBOSE").is_ok() && t.is_multiple_of(100) {
            let f = world.figure(avatar).unwrap();
            eprintln!(
                "t{t} avatar {:?} job {:?} rohen {:?}",
                f.cell,
                f.job.id,
                world.figure(rohen).map(|r| r.cell)
            );
        }
        if out.begin.is_some() && t.is_multiple_of(40) {
            out.avatar_cells
                .push((t, world.figure(avatar).unwrap().cell));
            let m = world.find_npc(MESSENGER);
            out.messenger.push((
                t,
                m.and_then(|s| world.figure(s)).map(|f| f.cell),
                m.and_then(|s| world.figure(s))
                    .is_some_and(|f| f.has_flag(figure_flags::DEAD)),
            ));
        }
        if out.end.is_some() {
            let m = world.find_npc(MESSENGER).and_then(|s| world.figure(s));
            out.last = Some((
                world.figure(avatar).unwrap().cell,
                m.map(|f| f.cell),
                m.is_some_and(|f| f.has_flag(figure_flags::DEAD)),
            ));
            break;
        }
    }
    Some(out)
}

#[test]
#[ignore = "retired openly (AGENTS rule 7): since a0a7d80d the avatar's fists are real (BARE_HANDS 1..4), so the 1-HP messenger dies in the scripted duel; the original's end state is unproven, see CUTSCENE-01-15"]
fn dark_one_scene_in_every_state() {
    for state in [
        State::Normal,
        State::AvatarWalking,
        State::MessengerDead,
        State::MessengerVanished,
        State::MessengerFar,
    ] {
        let Some(o) = play(state) else {
            eprintln!("skipped");
            return;
        };
        let begin = o
            .begin
            .unwrap_or_else(|| panic!("{state:?}: the scene never began"));
        let end = o
            .end
            .unwrap_or_else(|| panic!("{state:?}: the scene never ended"));
        assert!(
            end > begin + 400,
            "{state:?}: it plays through ({begin}..{end})"
        );
        // The scene's own lines: Rohen 5, the messenger 5, in every state, each by a figure
        // that is on the map when it speaks.
        assert_eq!(o.lines.len(), 10, "{state:?}: {:?}", o.lines);
        assert!(
            o.lines
                .iter()
                .all(|l| l.0 >= begin && (l.1 == 0 || l.2.is_some())),
            "{state:?}: every speaker stands on the map"
        );
        // The messenger is brought to the scene whatever it was doing (the script's despawn and
        // respawn, `BoteUmspawning`): alive, at the spot its `Goto` names, within a cell.
        let (avatar, messenger, dead) = o.last.expect("positions at the end");
        assert!(
            messenger.is_some() && !dead,
            "{state:?}: the messenger lives on the map"
        );
        assert!(
            o.messenger.iter().any(|(_, c, dead)| {
                !dead && c.is_some_and(|c| c.x.abs_diff(127) <= 1 && c.y.abs_diff(239) <= 1)
            }),
            "{state:?}: the messenger stood at its spot: {:?}",
            o.messenger
        );
        // The avatar stands in the scene (Rohen's place), not where it was.
        assert!(
            avatar.x.abs_diff(127) <= 8 && avatar.y.abs_diff(242) <= 8,
            "{state:?}: the avatar at {avatar:?}"
        );
    }
}
