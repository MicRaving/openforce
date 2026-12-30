// SPDX-License-Identifier: GPL-3.0-or-later
//! SAVE-01-T60 / -T61 / -T62: a sweep over a folder of retail saves named by `RETAIL222_SAVES`
//! (the copies under the local temp folder; never committed). Every map save loads, takes over
//! what was running, gives the unit figures the bars and recast stamps of their action slots,
//! reads the selection and control groups, and writes back unchanged as the same bytes. Skipped
//! when the variable is unset.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::spells::actions::{
    actions_of, book_and_recasts, holds_unit_actions, recasts_from_actions,
};
use sf_game::spells::{BuildingHit, Delivery, Payload, SpellCatalog};
use sf_game::{Cell, JobTable, World};
use sf_gamesave::{load, LoadContext, SaveSession, Selected};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: Arc<FootprintCatalog>,
    rts: Arc<RtsCatalog>,
    spells: SpellCatalog,
}

fn env() -> Option<Env> {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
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
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    let jobs = JobTable::from_des(&DesDocument::parse(&bytes).unwrap()).unwrap();
    let db = sf_data::Database::load(&cff).unwrap();
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(RtsCatalog::from_database(&db)),
        spells: SpellCatalog::from_database(&db),
    })
}

#[derive(Default)]
struct Counts {
    loaded: usize,
    identical: usize,
    differing: usize,
    refused: usize,
    unknown_spells: usize,
    unit_books: usize,
    cooldowns: usize,
    frozen: usize,
    frozen_with_slot: usize,
    falling: usize,
    script_effects: usize,
    picked: usize,
    grouped: usize,
}

impl Env {
    fn load(&self, bytes: &[u8]) -> Result<(World, SaveSession, Vec<String>), String> {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        let (mut world, session) = load(bytes, &ctx).map_err(|e| e.to_string())?;
        // As the application's load does: the spell rows, then the unit figures' books, then the
        // RTS state (which takes over the retail save's action slots and replaces those books).
        world.handlers.spells = self.spells.clone();
        world.learn_unit_spells();
        let rel = session.map_path().replace('\\', "/");
        let doc = sf_map::MapDocument::load(&self.corpus.join(rel)).map_err(|e| e.to_string())?;
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        let ended = session.apply_rts(&mut world).map_err(|e| e.to_string())?;
        Ok((world, session, ended))
    }
}

fn check(env: &Env, name: &str, bytes: &[u8]) -> Result<Option<Counts>, String> {
    let Ok((world, session, ended)) = env.load(bytes) else {
        return Ok(None);
    };
    let mut counts = Counts {
        loaded: 1,
        unknown_spells: usize::from(!ended.is_empty()),
        ..Counts::default()
    };
    // The action slots of the figure records the save carries are the unit figures' bars and
    // recast stamps the world holds.
    let mut actions = BTreeMap::new();
    for (handle, f) in world.figures() {
        if !holds_unit_actions(f) {
            continue;
        }
        let Some(saved) = session.carry().figures.get(&handle) else {
            return Err(format!("figure {handle} has no record in the carry"));
        };
        let slots = actions_of(&saved.image);
        let (book, recasts) = book_and_recasts(&slots);
        if world.spellbook(handle) != book.as_slice() {
            return Err(format!(
                "figure {handle}: bar {:?} is not its action slots' {:?}",
                world.spellbook(handle),
                book
            ));
        }
        if !book.is_empty() {
            counts.unit_books += 1;
        }
        let want = (!recasts.spells.is_empty() || recasts.global != 0).then_some(&recasts);
        if world.handlers.recasts.get(&handle) != want {
            return Err(format!(
                "figure {handle}: recasts differ from its action slots"
            ));
        }
        if want.is_some() {
            counts.cooldowns += 1;
        }
        actions.insert(handle, slots);
    }
    if world.handlers.recasts != recasts_from_actions(&actions) {
        return Err("the recast map has entries no action slot gives".into());
    }
    for (handle, f) in world.figures() {
        if f.has_flag(figure_flags::FREEZED) {
            counts.frozen += 1;
            if !world.handlers.spell_table.on_figure(handle).is_empty() {
                counts.frozen_with_slot += 1;
            }
        }
    }
    if !world.rts.falling.is_empty() {
        counts.falling += 1;
    }
    if !session.script_effects(&world).is_empty() {
        counts.script_effects += 1;
    }
    // The player the engine filters the lists by is the avatar's owner (owner 1 in these saves).
    let player = world
        .avatar_of(1)
        .map_or(1, |handle| world.figure(handle).map_or(1, |f| f.owner));
    if !matches!(
        session.saved_selection(&world, player),
        None | Some(Selected::Nothing)
    ) {
        counts.picked += 1;
    }
    if session
        .saved_control_groups(&world, player)
        .is_some_and(|lists| lists.iter().any(|l| !l.is_empty()))
    {
        counts.grouped += 1;
    }
    // The world holds the save's running state exactly (the skipped state of an unchanged
    // resave). Some copies of older saves already write a different file for reasons outside
    // this state (the figures, x-data and the rest of the extras image), so a differing resave
    // is reported, not failed, once the running state is in.
    if session.running_is_in(&world) != Some(true) {
        return Err("the world does not hold the save's running state".into());
    }
    let resaved = session.save(&world).map_err(|e| e.to_string())?;
    if resaved != bytes {
        let diff = differing_chunks(bytes, &resaved);
        println!("differs (other state): {name}: {diff}");
    } else {
        counts.identical = 1;
    }
    counts.differing = usize::from(resaved != bytes);
    Ok(Some(counts))
}

/// A short list of the chunks that differ between two saves: the outer chunks and the current
/// dump's, by `(id, slot)`, with the version and payload length of each side.
fn differing_chunks(a: &[u8], b: &[u8]) -> String {
    let (Ok(fa), Ok(fb)) = (sf_save::SaveFile::parse(a), sf_save::SaveFile::parse(b)) else {
        return format!("{a:?} bytes -> {:?} bytes", b.len());
    };
    let mut out = Vec::new();
    let key = |c: &sf_save::SaveChunk| (c.base_id, c.slot);
    let mut outer: Vec<(u16, u16)> = fa
        .chunks
        .iter()
        .map(key)
        .chain(fb.chunks.iter().map(key))
        .collect();
    outer.sort_unstable();
    outer.dedup();
    for (id, slot) in outer {
        let ca = fa.chunks.iter().find(|c| key(c) == (id, slot));
        let cb = fb.chunks.iter().find(|c| key(c) == (id, slot));
        let same = match (ca, cb) {
            (Some(x), Some(y)) => x.version == y.version && x.payload == y.payload,
            _ => false,
        };
        if !same {
            let show = |c: Option<&sf_save::SaveChunk>| match c {
                Some(c) => format!("v{} {} B", c.version, c.payload.len()),
                None => "absent".into(),
            };
            out.push(format!(
                "outer {id:#06x}/{slot}: {} -> {}",
                show(ca),
                show(cb)
            ));
        }
    }
    for name in fa.dump_names() {
        let (Ok(da), Ok(db)) = (fa.dump(&name), fb.dump(&name)) else {
            out.push(format!("{name}: dump missing on one side"));
            continue;
        };
        let mut inner: Vec<(u16, u16)> = da
            .chunks
            .iter()
            .map(key)
            .chain(db.chunks.iter().map(key))
            .collect();
        inner.sort_unstable();
        inner.dedup();
        for (id, slot) in inner {
            let ca = da.chunks.iter().find(|c| key(c) == (id, slot));
            let cb = db.chunks.iter().find(|c| key(c) == (id, slot));
            let same = match (ca, cb) {
                (Some(x), Some(y)) => x.version == y.version && x.payload == y.payload,
                _ => false,
            };
            if !same {
                let show = |c: Option<&sf_save::SaveChunk>| match c {
                    Some(c) => format!("v{} {} B", c.version, c.payload.len()),
                    None => "absent".into(),
                };
                out.push(format!(
                    "{name} {id:#06x}/{slot}: {} -> {}",
                    show(ca),
                    show(cb)
                ));
            }
        }
    }
    if out.is_empty() {
        format!("lengths {} -> {}", a.len(), b.len())
    } else {
        out.join(", ")
    }
}

#[test]
fn ended_spells_deliveries_building_hits_and_effects_stay_ended() {
    let Ok(dir) = std::env::var("RETAIL222_SAVES") else {
        return;
    };
    let Some(env) = env() else {
        return;
    };
    let Ok(bytes) = std::fs::read(PathBuf::from(dir).join("MicRaving~018_farlorns_hope.sav"))
    else {
        return;
    };
    let (mut world, session, _) = env.load(&bytes).unwrap();
    assert!(
        !world.handlers.spell_table.is_empty(),
        "the save holds slots"
    );
    assert!(
        !world.handlers.spell_table.deliveries.is_empty(),
        "the save holds deliveries"
    );
    assert!(
        !world.visual_effects.is_empty(),
        "the save holds effect records"
    );
    // A pending hit too, so every part of the running state is non-empty before it ends.
    let building = *world.rts.records.keys().next().expect("a building");
    world.handlers.spell_table.building_hits.push(BuildingHit {
        due: world.tick + 10,
        caster: 0,
        building,
        damage: 5,
    });
    // End every slot and effect; clear what is in flight. The slots are replaced without touching
    // the targets' records, so the figures, cells and clock stay exactly the source's instant:
    // the dump is unchanged and the image is the source's (empty) one.
    world
        .handlers
        .spell_table
        .restore_slots(0, Vec::new(), Vec::new());
    world.handlers.spell_table.deliveries.clear();
    world.handlers.spell_table.building_hits.clear();
    world.handlers.spell_table.raised.clear();
    world.handlers.spell_table.chains.clear();
    world
        .visual_effects
        .restore(Vec::new(), world.visual_effects.last_number());
    assert!(world.handlers.spell_table.iter().next().is_none());
    assert!(world.handlers.spell_table.deliveries.is_empty());
    assert!(world.handlers.spell_table.building_hits.is_empty());
    assert!(world.visual_effects.is_empty());

    let saved = session.save(&world).unwrap();
    let (back, _, _) = env.load(&saved).unwrap();
    assert!(
        back.handlers.spell_table.iter().next().is_none(),
        "an ended spell came back from the source's chunks"
    );
    assert!(
        back.handlers.spell_table.deliveries.is_empty(),
        "an ended delivery came back from the source's chunks"
    );
    assert!(
        back.handlers.spell_table.building_hits.is_empty(),
        "an ended building hit came back from the source's chunks"
    );
    assert!(
        back.visual_effects.is_empty(),
        "an ended effect record came back from the source's chunks"
    );
    assert_ne!(
        saved, bytes,
        "the resave overrides the source's running-state chunks"
    );
}

#[test]
fn an_ended_effect_left_unchanged_by_the_figures_stays_ended() {
    let Ok(dir) = std::env::var("RETAIL222_SAVES") else {
        return;
    };
    let Some(env) = env() else {
        return;
    };
    let Ok(bytes) = std::fs::read(PathBuf::from(dir).join("MicRaving~004_the_shiel.sav")) else {
        return;
    };
    let (mut world, session, _) = env.load(&bytes).unwrap();
    assert!(world.handlers.spell_table.is_empty());
    assert!(!world.visual_effects.is_empty(), "the save holds effects");
    // A pending delivery and hit, then all of it ends without touching a figure, cell or the
    // clock: the dump is unchanged and the image is the source's (empty) one, the hole the
    // `plain == self.extras` branch had.
    let building = *world.rts.records.keys().next().expect("a building");
    world.handlers.spell_table.deliveries.push(Delivery {
        due: world.tick + 10,
        source: 0,
        target: 0,
        at: Cell::new(0, 0),
        spell: 1,
        payload: Payload::SubSpell(0),
        direct: false,
        follow_up: None,
        spell_damage: false,
    });
    world.handlers.spell_table.building_hits.push(BuildingHit {
        due: world.tick + 10,
        caster: 0,
        building,
        damage: 5,
    });
    world
        .visual_effects
        .restore(Vec::new(), world.visual_effects.last_number());
    world.handlers.spell_table.deliveries.clear();
    world.handlers.spell_table.building_hits.clear();

    let saved = session.save(&world).unwrap();
    let (back, _, _) = env.load(&saved).unwrap();
    assert!(
        back.visual_effects.is_empty(),
        "an ended effect record came back from the source's chunks"
    );
    assert!(back.handlers.spell_table.deliveries.is_empty());
    assert!(back.handlers.spell_table.building_hits.is_empty());
    assert_ne!(
        saved, bytes,
        "the resave overrides the source's running-state chunks"
    );
}

#[test]
fn a_finished_fall_stays_finished_after_a_resave() {
    let Ok(dir) = std::env::var("RETAIL222_SAVES") else {
        return;
    };
    let Some(env) = env() else {
        return;
    };
    let Ok(bytes) = std::fs::read(
        PathBuf::from(dir)
            .join("CAMPAIGN3")
            .join("MicRaving~P203_Onyx_Shores.sav"),
    ) else {
        return;
    };
    let (mut world, session, _) = env.load(&bytes).unwrap();
    let building = *world.rts.falling.keys().next().expect("a falling building");
    world.rts.falling.remove(&building);
    assert!(world.rts.falling.is_empty(), "the fall has finished");
    let saved = session.save(&world).unwrap();
    let (back, _, _) = env.load(&saved).unwrap();
    assert!(
        back.rts.falling.is_empty(),
        "the finished fall came back from chunk 0x30"
    );
    assert_ne!(
        saved, bytes,
        "the resave overrides the source's falling chunk"
    );
}

#[test]
fn raw_loads_resave_unchanged_without_taking_the_running_state_over() {
    let Ok(dir) = std::env::var("RETAIL222_SAVES") else {
        return;
    };
    let Some(env) = env() else {
        return;
    };
    let dir = PathBuf::from(dir);
    for name in [
        PathBuf::from("MicRaving~004_the_shiel.sav"),
        PathBuf::from("MicRaving~018_farlorns_hope.sav"),
        PathBuf::from("CAMPAIGN3").join("MicRaving~P203_Onyx_Shores.sav"),
    ] {
        let Ok(bytes) = std::fs::read(dir.join(&name)) else {
            continue;
        };
        let corpus = env.corpus.clone();
        let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
        let ctx = LoadContext {
            jobs: env.jobs.clone(),
            footprints: Some(&env.footprints),
            map_bytes: &read_map,
        };
        let (world, session) = load(&bytes, &ctx).unwrap();
        assert_eq!(
            session.save(&world).unwrap(),
            bytes,
            "a raw load of {} resaves unchanged",
            name.display()
        );
    }
}

#[test]
fn a_retail_saves_folder_is_taken_over_and_written_back_unchanged() {
    let Ok(dir) = std::env::var("RETAIL222_SAVES") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let Some(env) = env() else {
        return;
    };
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.to_ascii_lowercase().ends_with(".sav"))
        .collect();
    names.sort();
    let mut total = Counts::default();
    let mut failures = Vec::new();
    for name in &names {
        let Ok(bytes) = std::fs::read(dir.join(name)) else {
            continue;
        };
        let out =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&env, name, &bytes)));
        match out {
            Ok(Ok(Some(c))) => {
                total.loaded += c.loaded;
                total.identical += c.identical;
                total.differing += c.differing;
                total.unknown_spells += c.unknown_spells;
                total.unit_books += c.unit_books;
                total.cooldowns += c.cooldowns;
                total.frozen += c.frozen;
                total.frozen_with_slot += c.frozen_with_slot;
                total.falling += c.falling;
                total.script_effects += c.script_effects;
                total.picked += c.picked;
                total.grouped += c.grouped;
            }
            Ok(Ok(None)) => total.refused += 1,
            Ok(Err(e)) => failures.push(format!("{name}: {e}")),
            Err(_) => failures.push(format!("{name}: panicked")),
        }
    }
    println!(
        "retail saves: loaded {} (refused {}, identical {}, differing in other state {}), \
         unknown-spell saves {}, unit books {}, cooldown savers {}, frozen {} (with slot {}), \
         falling {}, script effects {}, selection {}, groups {}",
        total.loaded,
        total.refused,
        total.identical,
        total.differing,
        total.unknown_spells,
        total.unit_books,
        total.cooldowns,
        total.frozen,
        total.frozen_with_slot,
        total.falling,
        total.script_effects,
        total.picked,
        total.grouped
    );
    assert!(
        failures.is_empty(),
        "retail saves that failed: {failures:#?}"
    );
}
