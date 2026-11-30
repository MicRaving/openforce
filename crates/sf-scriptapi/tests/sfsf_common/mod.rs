// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the SFSF twin tests (`docs/spec/SFSF-COMPAT.md` 6): a host over one mod
//! script (the Lua twin), a world to step, and the reads the assertions need. Skips when the
//! install or the corpus map is absent, like every corpus test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::spells::{SpellRow, SpellTarget};
use sf_game::units::UnitCatalog;
use sf_game::{Cell, Figure, JobTable, World};
use sf_scriptapi::ScriptApi;

/// The install, as the corpus rule reads it.
pub fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

/// A scratch overlay holding one twin, under the lane's target directory.
pub fn write_mod_script(tag: &str, body: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("sfsf-r59").join(tag);
    let script = root.join("script").join("twin.lua");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, body).unwrap();
    root
}

/// A host over `tag`'s twin and the Greyfell world it pumps. The world's spell catalogue starts
/// empty; the test inserts the rows its twin needs. Skips (`None`) without the corpus map.
pub fn host(install: &Path, tag: &str, body: &str) -> Option<(ScriptApi, World)> {
    let overlay = write_mod_script(tag, body);
    let grid = greyfell_grid(install)?;
    let mut world = World::new(grid, job_table(install));
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), 63).ok()?;
    api.set_event_scripts(vec!["script/twin.lua".to_string()]);
    api.load_with(&[], &[]);
    // The first pump adopts the registrations and records the baseline.
    api.pump(&mut world);
    Some((api, world))
}

/// The Greyfell grid from the corpus, as `tests/common` reads it.
pub fn greyfell_grid(install: &Path) -> Option<sf_game::MapGrid> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let map = root.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        return None;
    }
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    let catalog = sf_game::footprint::FootprintCatalog::from_database(
        &sf_data::Database::load(&cff).unwrap(),
    );
    let doc = sf_map::MapDocument::load(&map).unwrap();
    Some(sf_game::MapGrid::from_map_with(&doc, Some(&catalog)).unwrap())
}

/// The job table from the install's `data/jobdata.des`, as `tests/common` reads it.
pub fn job_table(install: &Path) -> JobTable {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let bytes = vfs.read_virtual("data/jobdata.des").unwrap_or_default();
    sf_assets::DesDocument::parse(&bytes)
        .ok()
        .and_then(|d| JobTable::from_des(&d).ok())
        .unwrap_or_else(|| JobTable::from_millis(&[]))
}

/// The unit catalogue from the install's GameData, for the twins that spawn figures.
pub fn unit_catalog(install: &Path) -> Option<Arc<UnitCatalog>> {
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).ok()?;
    Some(Arc::new(UnitCatalog::from_database(&db)))
}

/// A string global the twin appended to, read back.
pub fn seen(api: &mut ScriptApi) -> String {
    api.eval("return seen")
        .ok()
        .and_then(|v| v.first().and_then(|v| v.to_bytes()))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

pub fn step_and_pump(api: &mut ScriptApi, world: &mut World, ticks: u32) {
    // The spell passes run with the step world set, the way `World::step` holds it for its
    // own stages (the before chain's read families ask through it).
    let _guard = sf_game::script_events::set_step_world(world);
    for _ in 0..ticks {
        world.tick += 1;
        world.step_spells();
    }
    drop(_guard);
    api.pump(world);
}

/// A figure of `owner` standing at `cell`, with the words the twins read.
pub fn unit(owner: u16, cell: Cell) -> Figure {
    let mut f = Figure {
        cell,
        destination: cell,
        owner,
        unit_id: 100,
        race: 1,
        level: 1,
        ..Figure::default()
    };
    f.stats.life.base = 100;
    f.stats.mana.base = 1000;
    f
}

/// A spell row with the first ten handler parameters set.
pub fn spell_row(id: u16, line: u16, params: &[u32]) -> SpellRow {
    let mut row = SpellRow {
        id,
        line,
        ..SpellRow::default()
    };
    for (i, p) in params.iter().enumerate().take(10) {
        row.params[i] = *p;
    }
    row
}

/// Cast: the spell enters the table with `source` casting at `target`.
pub fn cast(world: &mut World, spell: u16, source: u16, target: u16) -> Option<u16> {
    world.add_spell(
        spell,
        SpellTarget::figure(source),
        SpellTarget::figure(target),
    )
}

/// The life `figure` has left (0 when gone).
pub fn life_of(world: &World, figure: u16) -> u32 {
    world
        .figure(figure)
        .map(|f| u32::from(f.stats.life.max().saturating_sub(f.stats.life.used)))
        .unwrap_or(0)
}

/// A direct `figure.melee_hit` emission (the before chain), with the step world set: the test
/// drives the point the way `melee_swing` does, outside a whole `World::step`.
pub fn melee_hit(world: &mut World, attacker: u16, target: u16, damage: u16) -> u16 {
    let _guard = sf_game::script_events::set_step_world(world);
    world
        .handlers
        .script
        .melee_hit(attacker, target, damage, false)
}

/// A direct `figure.ranged_hit` emission.
pub fn ranged_hit(world: &mut World, attacker: u16, target: u16, damage: u16) -> Option<u16> {
    let _guard = sf_game::script_events::set_step_world(world);
    world.handlers.script.ranged_hit(attacker, target, damage)
}

/// A direct `building.worker_enter` emission (the before chain), with the step world set.
pub fn worker_enter(world: &mut World, building: u16, figure: u16, player: u16) -> bool {
    let _guard = sf_game::script_events::set_step_world(world);
    world.handlers.script.worker_enter(building, figure, player)
}
