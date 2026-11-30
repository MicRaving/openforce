// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI's chunk `0x31` in the T-001 saves (SAVE-01-T7): every retail payload decodes
//! to the end and encodes to the same bytes; its counter is the scheduler's at the saved tick; a
//! load rebuilds the clans the engine's way (no clan 0, figures back by their group leader); an
//! unchanged world writes the source chunk; and a world that ran on writes a chunk that reloads
//! into the same AI and the same run.
//!
//! Skips when the saves, the install or the corpus are absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_assets::DesDocument;
use sf_game::ai::save::{AiImage, AI_CHUNK_ID};
use sf_game::ai::Activity;
use sf_game::footprint::FootprintCatalog;
use sf_game::{GridPlanner, JobTable, World};
use sf_gamesave::{load, LoadContext, SaveSession};

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";
const SAVES: [&str; 4] = [
    "Grarg~000_Greyfell start.sav",
    "Grarg~000_Greyfell levelup.sav",
    "Grarg~000_Greyfell.sav",
    "Grarg~AUTOSAVE.sav",
];

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn save(name: &str) -> Option<Vec<u8>> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let dir = if local.exists() {
        local
    } else {
        Path::new(MAIN).join("target/rig/saves/T-001")
    };
    std::fs::read(dir.join(name)).ok()
}

/// The AI chunk of the save's current dump and the dump's step.
fn ai_chunk(bytes: &[u8]) -> (Vec<u8>, u32) {
    let file = sf_save::SaveFile::parse(bytes).unwrap();
    let name = file
        .dump_names()
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case("000_Greyfell.sav"))
        .unwrap();
    let dump = file.dump(&name).unwrap();
    let c = dump.chunk(AI_CHUNK_ID, 0).unwrap();
    assert_eq!(c.version, 3);
    let clock = dump.chunk(0x09, 0).unwrap();
    let (_, step) = sf_game::savegame::read_clock(&clock.payload).unwrap();
    (c.payload.clone(), step)
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: FootprintCatalog,
    rules: sf_game::BattleRules,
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
        footprints: FootprintCatalog::from_database(&db),
        rules: sf_game::BattleRules::from_database(&db),
    })
}

impl Env {
    fn load(&self, bytes: &[u8]) -> (World, SaveSession) {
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
        let (mut world, session) = load(bytes, &ctx).unwrap();
        world.set_battle_rules(self.rules.clone());
        world.enable_creature_ai();
        (world, session)
    }
}

#[test]
fn the_retail_ai_chunks_decode_and_encode_to_the_same_bytes() {
    let mut seen = 0;
    for name in SAVES {
        let Some(bytes) = save(name) else {
            continue;
        };
        seen += 1;
        let (payload, step) = ai_chunk(&bytes);
        let (image, rest) = AiImage::decode(&payload).unwrap();
        assert!(
            rest.is_empty(),
            "{name}: {} bytes after the clans",
            rest.len()
        );
        assert_eq!(image.encode(), payload, "{name}");
        // The counter is the scheduler's after the saved tick's call (AI-01-02).
        let expected = ((u64::from(step) + 9) % 10 + 1) as u8;
        assert_eq!(image.counter, expected, "{name} at step {step}");
        // Clan 0 is never saved; Greyfell's twelve clans are.
        assert!(image.clans.iter().all(|c| c.id != 0));
        assert_eq!(image.clans.len(), 12, "{name}");
    }
    if seen == 0 {
        eprintln!("skipped: no T-001 saves");
    }
}

#[test]
fn a_load_rebuilds_the_clans_the_engines_way_and_an_unchanged_world_keeps_the_chunk() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        eprintln!("skipped: corpus or saves absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    assert!(session.ai().decoded(), "{:?}", session.ai().note);
    // Nothing changed: the same file (the members go back on the first AI call).
    assert!(world.ai.rebuild_pending);
    assert!(session.save(&world).unwrap() == bytes);
    world.step(&mut GridPlanner);
    let ai = &world.ai;
    // No clan 0 after a load, and its animals never join one.
    assert!(!ai.clans.contains_key(&0));
    assert!(!ai.settled.is_empty());
    // Clan 27's two scouts are back in their groups by their group leader.
    let camp = &ai.clans[&27];
    let scouts: Vec<(u8, u16, Vec<u16>)> = camp
        .goal
        .groups
        .iter()
        .filter(|(_, g)| matches!(g.activity, Activity::Scout(_)))
        .map(|(&id, g)| (id, g.leader, g.members.iter().copied().collect()))
        .collect();
    assert_eq!(scouts, vec![(1, 208, vec![208]), (2, 209, vec![209])]);
    // The group size is the saved member count (0x00779050 takes the count as the size).
    for g in camp.goal.groups.values() {
        if matches!(g.activity, Activity::Scout(_)) {
            assert_eq!(g.size, 1);
        }
    }
}

#[test]
fn a_world_that_ran_on_reloads_into_the_same_ai_and_the_same_run() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        eprintln!("skipped: corpus or saves absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    for _ in 0..25 {
        world.step(&mut GridPlanner);
    }
    let written = session.save(&world).unwrap();
    let (payload, _) = ai_chunk(&written);
    let (image, rest) = AiImage::decode(&payload).unwrap();
    assert_eq!(image, world.ai_image(), "the engine's part is the world's");
    assert!(rest.starts_with(b"OFAI"), "the trailer follows the clans");
    let (mut back, _) = env.load(&written);
    assert_eq!(back.ai, world.ai);
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        back.step(&mut GridPlanner);
        assert_eq!(back.state_hash(), world.state_hash(), "tick {}", world.tick);
    }
    assert_eq!(back.ai, world.ai);
}
