// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: every map entry of the retail install, when the install is present.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped. The install is opened
//! read-only and nothing is written anywhere.
//!
//! What it pins down (`docs/spec/SF2-MAP.md`): 181 `.map` entries resolving to 112 distinct maps,
//! 24 chunks per map or 25 when `1024` is present, every image closing to its exact end, and the
//! per-id tag (the census's "version") agreeing with the measured inventory on all of them, plus the
//! entity category each chunk of the loader's walk starts with (SF2-MAP-ENTITIES), which must be the
//! same on every map that carries the chunk, and chunk `1000`'s record prologue (SF2-MAP-WORLD),
//! which must close on the terrain magic on every map, and the runs of chunks `1001`, `1003`,
//! `1004`, `1006`, `1007`, `1008`, `1010`, `1011`, `1012`, `1018`, `1020`, `1021`, `1022` and
//! `1024` (SF2-MAP-OBJECTS,
//! SF2-MAP-OBJECTRESOURCES, `SF2-MAP-PLAYERKIT`, `SF2-MAP-BUILDINGS`, SF2-MAP-FIGURES,
//! SF2-MAP-ATMO, SF2-MAP-MUSIC, `SF2-MAP-PORTALS`, SF2-MAP-DEFENSE, `SF2-MAP-AREAS`,
//! SF2-MAP-SCRIPTZONES, SF2-MAP-WATER, SF2-MAP-SCRIPTGROUPS, SF2-MAP-IMPOSTORS), the team list
//! of chunk `9000` (SF2-MAP-TEAMS), the player table of chunk `3000` (SF2-MAP-PLAYERS), the
//! texture of chunk `9010` (SF2-MAP-TEXTURE), the map's own settings record of chunk `1014`
//! (SF2-MAP-SETTINGS) and the five empty runs (`SF2-MAP-EMPTYRUN`), plus the measured correlation
//! between chunk `1024` and world version 0x0E (M2). Every id of the inventory is typed, so
//! `Map::preserved()` is zero on every map.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount
}

/// The chunk `0x007E6590` feeds to the entity factory (`SF2-MAP-LOADER`), in the loader's order.
const ENTITY_CHUNKS: [u16; 22] = [
    1014, 1000, 1013, 1015, 1016, 1001, 1003, 1006, 1007, 1008, 1004, 1010, 1011, 1012, 1002, 1009,
    1018, 1020, 1021, 1022, 1024, 1017,
];

/// The tag each chunk id carries, measured over all 181 entries.
fn expected_tag(id: u16) -> Option<u16> {
    Some(match id {
        1000 | 1001 | 1003 | 1004 | 1007 | 1008 | 1010 | 1011 | 1012 | 1013 | 1015 | 1016 => 2,
        1006 | 9000 => 3,
        1002 | 1009 | 1014 | 1018 | 1019 | 1020 | 1021 | 1022 | 1024 | 3000 | 9010 => 1,
        _ => return None,
    })
}

#[test]
fn every_map_entry_walks() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    let mount = mount(&install);

    let mut entries = 0usize;
    for archive in mount.archives() {
        for entry in archive.entries() {
            if entry.name().to_ascii_lowercase().ends_with(".map") {
                entries += 1;
            }
        }
    }
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();

    let mut bytes = 0usize;
    let mut chunks = 0usize;
    let mut with_1024 = 0usize;
    let mut per_id = std::collections::BTreeMap::<u16, usize>::new();
    let mut category = std::collections::BTreeMap::<u16, u32>::new();
    let mut worlds = 0usize;
    let mut weathers = 0usize;
    let mut kits = 0usize;
    let mut waters = 0usize;
    let mut buildings = 0usize;
    let mut script_groups = 0usize;
    let mut impostors = 0usize;
    let mut team_tables = 0usize;
    let mut team_entries = 0usize;
    let mut team_links = 0usize;
    let mut team_pairs = 0usize;
    let mut player_records = 0usize;
    let mut player_legacy = 0usize;
    let mut texture_records = 0usize;
    let mut texture_texels = 0usize;
    let mut texture_versions = [0usize; 3];
    let mut texture_shapes = [0usize; 4];
    let mut figures = 0usize;
    let mut defense = 0usize;
    let mut zones = 0usize;
    let mut atmo = 0usize;
    let mut music = 0usize;
    let mut object_records = 0usize;
    let mut resource_records = 0usize;
    let mut portals = 0usize;
    let mut areas = 0usize;
    let mut settings_records = 0usize;
    let mut empty_runs = 0usize;

    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        bytes += image.len();
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        assert_eq!(map.write(), image, "{key}: re-emit is not byte-identical");
        for id in ENTITY_CHUNKS {
            let Some(chunk) = map.chunk(id) else { continue };
            if chunk.raw().len() < 4 {
                continue;
            }
            let head = u32::from_le_bytes([
                chunk.raw()[0],
                chunk.raw()[1],
                chunk.raw()[2],
                chunk.raw()[3],
            ]);
            // The leading word is the record category the entity factory switches on, and every map
            // that carries the chunk starts it with the same one (`SF2-MAP-ENTITIES`). The factory's
            // table covers 1…=0x16 and asserts for 9, 12 and 16, so no chunk may start with those.
            assert!(
                (1..=0x16).contains(&head) && !matches!(head, 9 | 12 | 16),
                "{key}: chunk {id} starts with {head}, outside the factory's creators"
            );
            if let Some(seen) = category.get(&id) {
                assert_eq!(*seen, head, "{key}: chunk {id} changed its category");
            } else {
                category.insert(id, head);
            }
            // The base entity prefix (`0x007EE000`, `SF2-MAP-ENTITIES`): after the category comes a
            // zero word, then the file version, which is 2 on every walk record. `1014` never
            // reaches the factory — its five bytes go to `0x007DC520` instead.
            if id != 1014 {
                assert_eq!(
                    &chunk.raw()[4..8],
                    &[0, 0, 0, 0],
                    "{key}: chunk {id} has a non-zero word after its category"
                );
                assert_eq!(
                    chunk.raw()[8],
                    2,
                    "{key}: chunk {id} has entity version {}, not 2",
                    chunk.raw()[8]
                );
            }
        }
        // Chunk 1000's whole record closes on every map (SF2-MAP-WORLD): the world's own size, its
        // 32 terrain slots, two empty path slots, the two terrain objects, the three grass layers
        // and — on world version 0x0E only — the trailing grid, ending on the payload's last byte.
        let world_chunk = map
            .chunk(1000)
            .unwrap_or_else(|| panic!("{key}: no world chunk"));
        let world = sf2_map::WorldRecord::parse(world_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1000: {e}"));
        assert_eq!(world.end(), world_chunk.raw().len(), "{key}");
        assert!(
            matches!(
                world.version(),
                sf2_map::world::WORLD_VERSION_0D | sf2_map::world::WORLD_VERSION_0E
            ),
            "{key}: world version {:#04x}",
            world.version()
        );
        assert_eq!(world.tag_word(), 0, "{key}");
        assert_eq!(world.entity_version(), 2, "{key}");
        assert_eq!(world.entity_entries(), 0, "{key}");
        assert!(
            matches!(
                (world.width(), world.height()),
                (256, 256) | (256, 512) | (512, 256) | (512, 512)
            ),
            "{key}: world {}x{}",
            world.width(),
            world.height()
        );
        assert_eq!(
            world.terrain().len(),
            usize::from(sf2_map::world::TERRAIN_SLOTS),
            "{key}"
        );
        assert!(
            world.paths()[1].is_empty() && world.paths()[3].is_empty(),
            "{key}: path slots 1 and 3 are not empty"
        );
        for slot in world.terrain() {
            assert!(!slot.path().is_empty(), "{key}: empty terrain name");
            assert!(matches!(slot.flag(), 0 | 1), "{key}: flag {}", slot.flag());
        }
        let (width, height) = (u32::from(world.width()), u32::from(world.height()));
        for grid in world.grids() {
            assert_eq!((grid.width(), grid.height()), (width, height), "{key}");
        }
        let objects = world.objects();
        for object in objects {
            assert!(
                matches!(object.version(), 1 | 2),
                "{key}: terrain object version {}",
                object.version()
            );
            assert_eq!((object.width(), object.height()), (width, height), "{key}");
            assert!(
                (object.extent()[0] - width as f32 * 1.4).abs() < 0.01
                    && (object.extent()[1] - height as f32 * 1.4).abs() < 0.01,
                "{key}: terrain extent is not 1.4 x the world"
            );
        }
        assert_eq!(
            objects[0].floats(),
            objects[1].floats(),
            "{key}: the two terrain objects disagree on their float count"
        );
        let grass = world.grass();
        assert_eq!(grass.version(), sf2_map::world::GRASS_VERSION, "{key}");
        assert_eq!((grass.width(), grass.height()), (width, height), "{key}");
        assert_eq!(grass.layers().len(), sf2_map::world::GRASS_LAYERS, "{key}");
        for layer in grass.layers() {
            assert!(layer.name().ends_with(".dds"), "{key}: {}", layer.name());
            assert_eq!(
                (layer.width(), layer.height()),
                (width / 4, height / 4),
                "{key}: grass layer grid"
            );
            assert_eq!(
                layer.block().len(),
                sf2_map::world::GRASS_BLOCK_BYTES,
                "{key}"
            );
        }
        match world.tail_grid() {
            Some(tail) => {
                assert_eq!(
                    world.version(),
                    sf2_map::world::WORLD_VERSION_0E,
                    "{key}: a 0x0D record has no trailing grid"
                );
                assert_eq!((tail.width(), tail.height()), (width, height), "{key}");
            }
            None => assert_eq!(
                world.version(),
                sf2_map::world::WORLD_VERSION_0D,
                "{key}: a 0x0E record must carry the trailing grid"
            ),
        }
        worlds += 1;

        // Chunk 1019 is the weather record (SF2-MAP-WEATHER): version 1, at most two weather sets,
        // each a `…/Weather/litAtmo_….xml` path plus a byte, ending on the payload's last byte.
        let weather_chunk = map
            .chunk(1019)
            .unwrap_or_else(|| panic!("{key}: no weather chunk"));
        let weather = sf2_map::WeatherRecord::parse(weather_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1019: {e}"));
        assert_eq!(weather.end(), weather_chunk.raw().len(), "{key}");
        assert_eq!(
            weather.version(),
            sf2_map::weather::WEATHER_VERSION,
            "{key}"
        );
        assert!(
            weather.entries().len() <= 2,
            "{key}: {} sets",
            weather.entries().len()
        );
        for entry in weather.entries() {
            // The stored path is whatever the designer's editor wrote — a relative archive path on
            // most maps, an absolute build path on the AddOn1 campaign ones — so only the file name
            // is an invariant: `litAtmo_‹map›.xml`.
            let name = entry.path().rsplit('/').next().unwrap_or_default();
            assert!(
                name.starts_with("litAtmo_") && name.ends_with(".xml"),
                "{key}: {}",
                entry.path()
            );
            assert!(
                matches!(entry.value(), 0 | 1 | 50 | 100),
                "{key}: weather value {}",
                entry.value()
            );
        }
        weathers += 1;

        // Chunk 1004 is a run of category-10 `CGdPlayerKit` records (SF2-MAP-PLAYERKIT): each the
        // entity prefix (zero word, file version 2, one aspect) + an `CGdAspectNPCTag` name + the
        // kit's version 3, its items and the constructor's last word. The run must end exactly.
        let kit_chunk = map
            .chunk(1004)
            .unwrap_or_else(|| panic!("{key}: no player-kit chunk"));
        let parsed = sf2_map::PlayerKits::parse(kit_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1004: {e}"));
        assert_eq!(parsed.end(), kit_chunk.raw().len(), "{key}");
        assert!(!parsed.kits().is_empty(), "{key}: no player kit");
        for kit in parsed.kits() {
            assert_eq!(kit.word(), 0, "{key}");
            assert!(!kit.tag().is_empty(), "{key}: empty kit tag");
            assert!(kit.items().len() <= 5, "{key}: {} items", kit.items().len());
            assert!(matches!(kit.flag(), 0 | 1), "{key}: flag {}", kit.flag());
        }
        kits += parsed.kits().len();

        // Chunk 1021 is a run of category-21 `CGdEntityAreaNoBuild` records (SF2-MAP-AREAS): the
        // shared entity prefix, the version-9 positioned block, then the area's own version 1 and
        // its extent. The run must end exactly on the payload's last byte.
        let area_chunk = map
            .chunk(1021)
            .unwrap_or_else(|| panic!("{key}: no no-build area chunk"));
        let parsed = sf2_map::Areas::parse(area_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1021: {e}"));
        assert_eq!(parsed.end(), area_chunk.raw().len(), "{key}");
        for area in parsed.areas() {
            assert_eq!(
                area.entity().category(),
                sf2_map::areas::AREA_CATEGORY,
                "{key}"
            );
            assert_eq!(area.entity().word(), 0, "{key}");
            assert!(
                area.entity().aspects().len() <= 1,
                "{key}: {} aspects on an area",
                area.entity().aspects().len()
            );
            assert_eq!(area.version(), sf2_map::areas::AREA_VERSION, "{key}");
            assert!(
                area.extent() > 0.0 && area.extent() <= 100.0,
                "{key}: area extent {}",
                area.extent()
            );
        }
        areas += parsed.areas().len();

        // Chunk 1012 is a run of category-19 `CGdPortalPoint` records (SF2-MAP-PORTALS): the
        // shared entity prefix, the version-9 positioned block, the portal's own version 1 and
        // its name. The run must end exactly on the payload's last byte.
        let portal_chunk = map
            .chunk(1012)
            .unwrap_or_else(|| panic!("{key}: no portal chunk"));
        let parsed = sf2_map::Portals::parse(portal_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1012: {e}"));
        assert_eq!(parsed.end(), portal_chunk.raw().len(), "{key}");
        for portal in parsed.portals() {
            assert_eq!(
                portal.entity().category(),
                sf2_map::portals::PORTAL_CATEGORY,
                "{key}"
            );
            assert_eq!(portal.entity().word(), 0, "{key}");
            assert_eq!(portal.version(), sf2_map::portals::PORTAL_VERSION, "{key}");
        }
        portals += parsed.portals().len();

        // Chunk 1007 is a run of category-1 `CGdFigure` records (SF2-MAP-FIGURES): the shared
        // entity prefix, the version-9 positioned block, the figure's version 4 and its eleven
        // own bytes. The run must end exactly on the payload's last byte.
        let figure_chunk = map
            .chunk(1007)
            .unwrap_or_else(|| panic!("{key}: no figure chunk"));
        let parsed = sf2_map::Figures::parse(figure_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1007: {e}"));
        assert_eq!(parsed.end(), figure_chunk.raw().len(), "{key}");
        for figure in parsed.figures() {
            assert_eq!(
                figure.entity().category(),
                sf2_map::figures::FIGURE_CATEGORY,
                "{key}"
            );
            assert_eq!(figure.entity().word(), 0, "{key}");
            assert_eq!(figure.version(), sf2_map::figures::FIGURE_VERSION, "{key}");
        }
        figures += parsed.figures().len();

        // Chunk 1008 is a run of category-13 `CGdWater` records (SF2-MAP-WATER): the shared
        // prefix, the positioned block, a version byte whose high bit is a flag, a level, a
        // preset and two or three names — plus version 5's link word. The run must end exactly
        // on the payload's last byte.
        let water_chunk = map
            .chunk(1008)
            .unwrap_or_else(|| panic!("{key}: no water chunk"));
        let parsed = sf2_map::Waters::parse(water_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1008: {e}"));
        assert_eq!(parsed.end(), water_chunk.raw().len(), "{key}");
        for water in parsed.waters() {
            assert_eq!(
                water.entity().category(),
                sf2_map::water::WATER_CATEGORY,
                "{key}"
            );
            assert_eq!(water.entity().word(), 0, "{key}");
            assert!(
                sf2_map::water::WATER_VERSIONS.contains(&water.version()),
                "{key}: water version {}",
                water.version()
            );
            let expected = if water.version() <= 3 {
                sf2_map::water::WATER_NAMES_LEGACY
            } else {
                sf2_map::water::WATER_NAMES
            };
            assert_eq!(water.names().len(), expected, "{key}");
            assert!(
                water.level() > 0.0 && water.level() <= 200.0,
                "{key}: water level {}",
                water.level()
            );
            assert!(
                matches!(water.preset(), 1..=4),
                "{key}: water preset {}",
                water.preset()
            );
        }
        waters += parsed.waters().len();

        // Chunk 1006 is a run of category-2 `CGdBuilding` records (SF2-MAP-BUILDINGS): the shared
        // prefix, the positioned block, the building's version 7, its id, two selector fields, a
        // flag byte's two bits and up to three trailing words. The run must end exactly on the
        // payload's last byte.
        let building_chunk = map
            .chunk(1006)
            .unwrap_or_else(|| panic!("{key}: no building chunk"));
        let parsed = sf2_map::Buildings::parse(building_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1006: {e}"));
        assert_eq!(parsed.end(), building_chunk.raw().len(), "{key}");
        for building in parsed.buildings() {
            assert_eq!(
                building.entity().category(),
                sf2_map::buildings::BUILDING_CATEGORY,
                "{key}"
            );
            assert_eq!(building.entity().word(), 0, "{key}");
            assert_eq!(
                building.version(),
                sf2_map::buildings::BUILDING_VERSION,
                "{key}"
            );
            assert!(
                (83..=203).contains(&building.id()),
                "{key}: building id {}",
                building.id()
            );
            assert!(
                matches!(building.variant(), 1 | 3..=12 | 16),
                "{key}: building variant {}",
                building.variant()
            );
            assert!(
                (1..=30).contains(&building.word()),
                "{key}: building word {}",
                building.word()
            );
            assert_eq!(building.zero(), 0, "{key}");
            assert!(building.links().len() <= 3, "{key}");
            for link in building.links() {
                assert!((6..=57).contains(link), "{key}: link {link}");
            }
        }
        buildings += parsed.buildings().len();

        // Chunk 1018 is a run of category-4 `CGdScriptGroup` records (SF2-MAP-SCRIPTGROUPS):
        // the shared prefix with one type-1 aspect (the group's name), then the group's
        // version 1 and its list of names. There is no positioned block, and the run must end
        // exactly on the payload's last byte.
        let group_chunk = map
            .chunk(1018)
            .unwrap_or_else(|| panic!("{key}: no script group chunk"));
        let parsed = sf2_map::ScriptGroups::parse(group_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1018: {e}"));
        assert_eq!(parsed.end(), group_chunk.raw().len(), "{key}");
        for group in parsed.groups() {
            assert_eq!(
                group.entity().category(),
                sf2_map::script_groups::SCRIPT_GROUP_CATEGORY,
                "{key}"
            );
            assert_eq!(group.entity().word(), 0, "{key}");
            assert_eq!(group.entity().aspects().len(), 1, "{key}");
            assert_eq!(group.entity().aspects()[0].kind(), 1, "{key}");
            assert!(
                group.entity().tag().is_some_and(|tag| !tag.is_empty()),
                "{key}: a script group without a name"
            );
            assert_eq!(
                group.version(),
                sf2_map::script_groups::SCRIPT_GROUP_VERSION,
                "{key}"
            );
            assert!(
                group.names().len() <= 60,
                "{key}: {} names",
                group.names().len()
            );
        }
        script_groups += parsed.groups().len();

        // Chunk 1024 is a run of category-6 `CGdEntityImpostor` records (SF2-MAP-IMPOSTORS):
        // the shared prefix with one type-1 aspect (the impostor's name), then version 2, the
        // model path, three floats, nine floats, a float, a zero byte and a flag byte. Only six
        // addon maps carry a non-empty payload; the run must end exactly on its last byte.
        if let Some(impostor_chunk) = map.chunk(1024) {
            let parsed = sf2_map::Impostors::parse(impostor_chunk.raw())
                .unwrap_or_else(|e| panic!("{key}: chunk 1024: {e}"));
            assert_eq!(parsed.end(), impostor_chunk.raw().len(), "{key}");
            for impostor in parsed.impostors() {
                assert_eq!(
                    impostor.entity().category(),
                    sf2_map::impostors::IMPOSTOR_CATEGORY,
                    "{key}"
                );
                assert_eq!(impostor.entity().word(), 0, "{key}");
                assert_eq!(impostor.entity().aspects().len(), 1, "{key}");
                assert!(
                    impostor.entity().tag().is_some_and(|tag| !tag.is_empty()),
                    "{key}: an impostor without a name"
                );
                assert_eq!(
                    impostor.version(),
                    sf2_map::impostors::IMPOSTOR_VERSION,
                    "{key}"
                );
                assert!(
                    impostor.model().starts_with("addon1/gfx/common/"),
                    "{key}: model {}",
                    impostor.model()
                );
                assert_eq!(impostor.zero(), 0, "{key}");
                assert_eq!(impostor.flag(), 1, "{key}");
            }
            impostors += parsed.impostors().len();
        }

        // Chunk 9000 is the map's clan table (SF2-MAP-TEAMS): a `u32` count of one, then a version-3
        // record holding the table's name, its teams with their players and kits, and a version-4
        // settings record — the same record chunk 1014 ships on its own. The walk must end exactly
        // on the payload's last byte.
        let team_chunk = map
            .chunk(9000)
            .unwrap_or_else(|| panic!("{key}: no team chunk"));
        let parsed = sf2_map::Teams::parse(team_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 9000: {e}"));
        assert_eq!(parsed.end(), team_chunk.raw().len(), "{key}");
        for team in parsed.teams() {
            assert_eq!(team.version(), sf2_map::teams::TEAM_VERSION, "{key}");
            assert!(!team.name().is_empty(), "{key}: a table without a name");
            assert!(
                (5..=16).contains(&team.entries().len()),
                "{key}: {} entries",
                team.entries().len()
            );
            let settings = team.settings();
            assert_eq!(
                settings.version(),
                sf2_map::teams::SETTINGS_VERSION,
                "{key}"
            );
            assert_eq!(
                settings.rows().len(),
                team.entries().len(),
                "{key}: the settings rows do not mirror the entries"
            );
            assert!(
                (25..=256).contains(&settings.pairs().len()),
                "{key}: {} relation triples",
                settings.pairs().len()
            );
            for pair in settings.pairs() {
                assert!(
                    (1..=16).contains(&pair.first()) && (1..=16).contains(&pair.second()),
                    "{key}: relation ({}, {})",
                    pair.first(),
                    pair.second()
                );
                assert!(
                    matches!(pair.value(), 0 | 1 | 255),
                    "{key}: relation value {}",
                    pair.value()
                );
                team_pairs += 1;
            }
            // The named rows are the entries in capitals, sorted (`0x007DC759`).
            let mut rows: Vec<&str> = settings.rows().iter().map(|row| row.name()).collect();
            rows.sort_unstable();
            let mut expected: Vec<String> = team
                .entries()
                .iter()
                .map(|entry| entry.name().to_ascii_uppercase())
                .collect();
            expected.sort_unstable();
            assert_eq!(rows, expected, "{key}: settings rows are not the entries");
            for row in settings.rows() {
                assert_eq!(row.value(), 0, "{key}");
            }
            for entry in team.entries() {
                assert!(
                    (1..=16).contains(&entry.kind()),
                    "{key}: team kind {}",
                    entry.kind()
                );
                // Kinds 1, 2 and 3 are normalised to 0x29, 0x2a and 0x2b by `0x007A0AFC`, and the
                // file stores the value the reader would write.
                if entry.kind() <= 3 {
                    assert_eq!(
                        entry.code(),
                        Some(0x28 + entry.kind()),
                        "{key}: kind {} code",
                        entry.kind()
                    );
                }
                for link in entry.links() {
                    assert!(
                        (1..=3).contains(&link.slot()),
                        "{key}: slot {}",
                        link.slot()
                    );
                    assert!(!link.player().is_empty(), "{key}: a player without a name");
                    assert!(!link.kit().is_empty(), "{key}: a player without a kit");
                    team_links += 1;
                }
                team_entries += 1;
            }
            team_tables += 1;
        }

        // Chunk 3000 is the map's per-clan player table (SF2-MAP-PLAYERS): a version-1 payload with a
        // `u32` count, then per player a name and a data record whose five lists carry the player's
        // numbers. The walk must end exactly on the payload's last byte.
        let player_chunk = map
            .chunk(3000)
            .unwrap_or_else(|| panic!("{key}: no player chunk"));
        let parsed = sf2_map::Players::parse(player_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 3000: {e}"));
        assert_eq!(parsed.end(), player_chunk.raw().len(), "{key}");
        assert_eq!(parsed.version(), sf2_map::players::PLAYERS_VERSION, "{key}");
        let mut names: Vec<&str> = parsed
            .players()
            .iter()
            .map(|player| player.name())
            .collect();
        names.sort_unstable();
        assert!(
            names.windows(2).all(|pair| pair[0] != pair[1]),
            "{key}: two players share a name"
        );
        for player in parsed.players() {
            assert!(!player.name().is_empty(), "{key}: a player without a name");
            let data = player.data();
            assert!(
                sf2_map::players::PLAYER_DATA_VERSIONS.contains(&data.version()),
                "{key}: player record version {}",
                data.version()
            );
            assert!((7..=11).contains(&data.values().len()), "{key}");
            for value in data.values() {
                assert!(
                    value.index() <= 10,
                    "{key}: player value slot {}",
                    value.index()
                );
            }
            assert!(data.names().len() <= 8, "{key}");
            for pair in data.pairs() {
                assert!(
                    matches!(pair.second(), 0 | 1),
                    "{key}: pair {}",
                    pair.second()
                );
            }
            if data.version() == 1 {
                assert!(
                    data.tail().is_empty(),
                    "{key}: a version-1 record stores no trailing list"
                );
                player_legacy += 1;
            }
            player_records += 1;
        }

        // Chunk 9010 is the map's texture (SF2-MAP-TEXTURE): a version byte, a word, three names,
        // two words, then the texture record — a header naming width and height and the width ×
        // height texels behind it. The walk must end exactly on the payload's last byte.
        let texture_chunk = map
            .chunk(9010)
            .unwrap_or_else(|| panic!("{key}: no texture chunk"));
        let parsed = sf2_map::MapTexture::parse(texture_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 9010: {e}"));
        assert_eq!(parsed.end(), texture_chunk.raw().len(), "{key}");
        assert!(
            sf2_map::texture::TEXTURE_VERSIONS.contains(&parsed.version()),
            "{key}: texture version {}",
            parsed.version()
        );
        assert_eq!(parsed.flags(), 0, "{key}");
        let texture = parsed.texture();
        assert_eq!(
            texture.header_size(),
            sf2_map::texture::TEXTURE_HEADER_SIZE,
            "{key}"
        );
        let width = usize::from(texture.width());
        let height = usize::from(texture.height());
        assert!(matches!(width, 256 | 512), "{key}: width {width}");
        assert!(matches!(height, 256 | 512), "{key}: height {height}");
        assert_eq!(texture.texels().len(), width * height, "{key}");
        assert_eq!(
            usize::from(texture.size_units()) * 65_536,
            width * height * 4,
            "{key}: the texel block disagrees with width × height"
        );
        texture_versions[usize::from(parsed.version())] += 1;
        texture_shapes[match (width, height) {
            (256, 256) => 0,
            (512, 512) => 1,
            (256, _) => 2,
            _ => 3,
        }] += 1;
        texture_texels += width * height;
        texture_records += 1;

        // Chunk 1001 is a run of category-3 `CGdObject` records (SF2-MAP-OBJECTS): the shared
        // prefix, the positioned block, version 4, a kind word and two floats. The run must end
        // exactly on the payload's last byte.
        let object_chunk = map
            .chunk(1001)
            .unwrap_or_else(|| panic!("{key}: no object chunk"));
        let parsed = sf2_map::Objects::parse(object_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1001: {e}"));
        assert_eq!(parsed.end(), object_chunk.raw().len(), "{key}");
        for object in parsed.objects() {
            assert_eq!(
                object.entity().category(),
                sf2_map::objects::OBJECT_CATEGORY,
                "{key}"
            );
            assert_eq!(object.version(), sf2_map::objects::OBJECT_VERSION, "{key}");
        }
        object_records += parsed.objects().len();

        // Chunk 1003 is a run of category-5 `CGdObjectResource` records
        // (SF2-MAP-OBJECTRESOURCES): the object block, then the resource's own version 2. The run
        // must end exactly on the payload's last byte.
        let resource_chunk = map
            .chunk(1003)
            .unwrap_or_else(|| panic!("{key}: no object resource chunk"));
        let parsed = sf2_map::ObjectResources::parse(resource_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1003: {e}"));
        assert_eq!(parsed.end(), resource_chunk.raw().len(), "{key}");
        for resource in parsed.resources() {
            assert_eq!(
                resource.entity().category(),
                sf2_map::object_resources::OBJECT_RESOURCE_CATEGORY,
                "{key}"
            );
            assert_eq!(
                resource.version(),
                sf2_map::object_resources::OBJECT_RESOURCE_VERSION,
                "{key}"
            );
        }
        resource_records += parsed.resources().len();

        // Chunk 1010 is a run of category-17 `CGdEntityAtmoZone` records (SF2-MAP-ATMO): the shared
        // prefix, the positioned block, version 2, a mode word, a box, four floats, two atmoset
        // paths and two day fractions. The run must end exactly on the payload's last byte.
        let atmo_chunk = map
            .chunk(1010)
            .unwrap_or_else(|| panic!("{key}: no atmosphere zone chunk"));
        let parsed = sf2_map::AtmoZones::parse(atmo_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1010: {e}"));
        assert_eq!(parsed.end(), atmo_chunk.raw().len(), "{key}");
        for zone in parsed.zones() {
            assert_eq!(
                zone.entity().category(),
                sf2_map::atmo_zones::ATMO_ZONE_CATEGORY,
                "{key}"
            );
            assert_eq!(
                zone.version(),
                sf2_map::atmo_zones::ATMO_ZONE_VERSION,
                "{key}"
            );
        }
        atmo += parsed.zones().len();

        // Chunk 1011 is a run of category-18 `CGdEntityMusicZone` records (SF2-MAP-MUSIC): the
        // shared prefix, the positioned block, version 3, a mode word, a box, four floats, three day
        // fractions and eight tracks. The run must end exactly on the payload's last byte.
        let music_chunk = map
            .chunk(1011)
            .unwrap_or_else(|| panic!("{key}: no music zone chunk"));
        let parsed = sf2_map::MusicZones::parse(music_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1011: {e}"));
        assert_eq!(parsed.end(), music_chunk.raw().len(), "{key}");
        for zone in parsed.zones() {
            assert_eq!(
                zone.entity().category(),
                sf2_map::music_zones::MUSIC_ZONE_CATEGORY,
                "{key}"
            );
            assert_eq!(
                zone.version(),
                sf2_map::music_zones::MUSIC_ZONE_VERSION,
                "{key}"
            );
            assert_eq!(
                zone.tracks().len(),
                sf2_map::music_zones::MUSIC_ZONE_TRACKS,
                "{key}"
            );
        }
        music += parsed.zones().len();

        // Chunk 1020 is a run of category-20 `CGdEntityAreaDefense` records (SF2-MAP-DEFENSE):
        // the shared prefix, the positioned block, version 3, a size, a player tag and three
        // words. The run must end exactly on the payload's last byte.
        let defense_chunk = map
            .chunk(1020)
            .unwrap_or_else(|| panic!("{key}: no defence area chunk"));
        let parsed = sf2_map::DefenseAreas::parse(defense_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1020: {e}"));
        assert_eq!(parsed.end(), defense_chunk.raw().len(), "{key}");
        for area in parsed.areas() {
            assert_eq!(
                area.entity().category(),
                sf2_map::defense::DEFENSE_CATEGORY,
                "{key}"
            );
            assert_eq!(area.version(), sf2_map::defense::DEFENSE_VERSION, "{key}");
            assert!(
                area.name().is_empty() || area.name().starts_with("pl_"),
                "{key}: defence tag {:?}",
                area.name()
            );
            assert!(area.extent() > 0.0, "{key}: extent {}", area.extent());
        }
        defense += parsed.areas().len();

        // Chunk 1022 is a run of category-22 `CGdEntityScriptZone` records (SF2-MAP-SCRIPTZONES):
        // the shared prefix, the positioned block, version 1, a size, a six-float box and four
        // floats. The run must end exactly on the payload's last byte.
        let zone_chunk = map
            .chunk(1022)
            .unwrap_or_else(|| panic!("{key}: no script zone chunk"));
        let parsed = sf2_map::ScriptZones::parse(zone_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1022: {e}"));
        assert_eq!(parsed.end(), zone_chunk.raw().len(), "{key}");
        for zone in parsed.zones() {
            assert_eq!(
                zone.entity().category(),
                sf2_map::script_zones::SCRIPT_ZONE_CATEGORY,
                "{key}"
            );
            assert_eq!(
                zone.version(),
                sf2_map::script_zones::SCRIPT_ZONE_VERSION,
                "{key}"
            );
        }
        zones += parsed.zones().len();

        assert_eq!(map.header().version(), 3, "{key}");
        assert_eq!(map.header().file_type(), 1, "{key}");
        // Every id the inventory lists is typed (SF2-MAP-CHUNKS): the world, the run chunks, the
        // weather, the clan table, the players, the texture, the map's own settings record and the
        // five empty runs.
        assert_eq!(map.preserved(), 0, "{key}");
        assert!(
            (1..=4095).contains(&map.header().word()),
            "{key}: header word {}",
            map.header().word()
        );

        // Chunk 1014 is the map's own settings record (SF2-MAP-SETTINGS): `src: 0x007E6590` hands
        // its stream to `0x007DC520` before the entity walk starts. Every shipped record is five
        // bytes — version 4 and two zero counts — so a map's own lists are empty while its team
        // table's copy carries both filled.
        let settings_chunk = map
            .chunk(1014)
            .unwrap_or_else(|| panic!("{key}: no settings chunk"));
        let settings = sf2_map::TeamSettings::parse(settings_chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1014: {e}"));
        assert_eq!(settings_chunk.raw().len(), 5, "{key}");
        assert_eq!(
            settings.version(),
            sf2_map::teams::SETTINGS_VERSION,
            "{key}"
        );
        assert!(settings.pairs().is_empty(), "{key}: settings triples");
        assert!(settings.rows().is_empty(), "{key}: settings rows");
        settings_records += 1;

        // The five walk ids no shipped map gives a byte (SF2-MAP-EMPTYRUN): the loader's per-id
        // loop tests the stream's end before every factory call, so these payloads read as no
        // records at all.
        for id in sf2_map::EMPTY_RUN_IDS {
            let chunk = map
                .chunk(id)
                .unwrap_or_else(|| panic!("{key}: no chunk {id}"));
            let run = sf2_map::EmptyEntityRun::parse(chunk.raw())
                .unwrap_or_else(|e| panic!("{key}: chunk {id}: {e}"));
            assert_eq!(run.end(), 0, "{key}: chunk {id}");
            empty_runs += 1;
        }

        let carries_1024 = map.chunk(1024).is_some();
        if carries_1024 {
            with_1024 += 1;
        }
        // M2, measured: `1024` is present exactly on the maps whose world record is version 0x0E and
        // absent on every 0x0D map, so the chunk belongs to the editor generation that writes that
        // world version rather than to one addon.
        assert_eq!(
            carries_1024,
            world.version() == sf2_map::world::WORLD_VERSION_0E,
            "{key}: chunk 1024 against world version {:#04x}",
            world.version()
        );
        assert_eq!(
            map.chunks().len(),
            if carries_1024 { 25 } else { 24 },
            "{key}"
        );

        for chunk in map.chunks() {
            chunks += 1;
            assert!(
                sf2_map::MAP_CHUNK_IDS.contains(&chunk.id()),
                "{key}: chunk id {} is outside the inventory",
                chunk.id()
            );
            assert_eq!(
                expected_tag(chunk.id()),
                Some(chunk.tag()),
                "{key}: chunk {} tag",
                chunk.id()
            );
            assert!(
                !chunk.reason().is_empty(),
                "{key}: chunk {} reason",
                chunk.id()
            );
            let seen = per_id.entry(chunk.id()).or_insert(0);
            *seen += 1;
        }
    }

    eprintln!(
        "{} map entries, {} distinct maps, {} maps with 1024, {} chunk payloads, {} MiB",
        entries,
        keys.len(),
        with_1024,
        chunks,
        bytes / (1 << 20)
    );
    eprintln!("per id: {per_id:?}");
    eprintln!(
        "world records: {worlds}, weather records: {weathers}, player kits: {kits}, \
         areas: {areas}, portal points: {portals}, figures: {figures}, \
         defence areas: {defense}, script zones: {zones}, water regions: {waters}, buildings: {buildings}, \
         atmosphere zones: {atmo}, music zones: {music}, \
         objects: {object_records}, object resources: {resource_records}, \
script groups: {script_groups}, impostors: {impostors}, \
         team tables: {team_tables}, team entries: {team_entries}, team links: {team_links}, \
         relation triples: {team_pairs}, players: {player_records}, texels: {texture_texels}, \
         settings records: {settings_records}, empty runs: {empty_runs}"
    );

    // The census (`docs/SF2-PORT.md` §3.5) counts entries: 181, of which 76 carry `1024`.
    // Here the walk is per distinct map, so 74 of the 112 carry it (two of those maps ship in two
    // archives) and the payload total is 74 * 25 + 38 * 24.
    assert_eq!(entries, 181);
    assert_eq!(keys.len(), 112);
    assert_eq!(with_1024, 74);
    assert_eq!(worlds, keys.len());
    assert_eq!(weathers, keys.len());
    assert_eq!(kits, 897, "the corpus carries 897 player-kit records");
    assert_eq!(areas, 128, "the corpus carries 128 no-build area records");
    assert_eq!(portals, 285, "the corpus carries 285 portal point records");
    assert_eq!(figures, 21_040, "the corpus carries 21,040 figure records");
    assert_eq!(defense, 81, "the corpus carries 81 defence area records");
    assert_eq!(zones, 8, "the corpus carries 8 script zone records");
    assert_eq!(
        script_groups, 873,
        "the corpus carries 873 script group records"
    );
    assert_eq!(
        impostors, 12,
        "the corpus carries 12 impostor records on six addon maps"
    );
    assert_eq!(team_tables, 112, "every map carries one clan table");
    assert_eq!(team_entries, 669, "the corpus lists 669 teams");
    assert_eq!(team_links, 503, "the corpus fills 503 team slots");
    assert_eq!(team_pairs, 4_447, "the corpus stores 4,447 relations");
    assert_eq!(player_records, 611, "the corpus lists 611 players");
    assert_eq!(
        player_legacy, 184,
        "184 player records store the version-1 layout"
    );
    assert_eq!(texture_records, 112, "every map carries one texture");
    assert_eq!(
        texture_texels, 24_248_320,
        "the corpus stores 24,248,320 texels"
    );
    assert_eq!(
        texture_versions,
        [31, 15, 66],
        "the texture container versions split 31 / 15 / 66"
    );
    assert_eq!(
        texture_shapes,
        [22, 84, 3, 3],
        "256 × 256, 512 × 512, 256 × 512 and 512 × 256 textures"
    );
    assert_eq!(waters, 898, "the corpus carries 898 water records");
    assert_eq!(
        buildings, 2_174,
        "the corpus carries 2,174 building records"
    );
    assert_eq!(
        atmo, 1_209,
        "the corpus carries 1,209 atmosphere zone records"
    );
    assert_eq!(music, 203, "the corpus carries 203 music zone records");
    assert_eq!(
        object_records, 245_076,
        "the corpus carries 245,076 object records"
    );
    assert_eq!(
        resource_records, 61_866,
        "the corpus carries 61,866 object resource records"
    );
    assert_eq!(chunks, 74 * 25 + (112 - 74) * 24);
    assert_eq!(
        settings_records,
        keys.len(),
        "every map carries one settings record of its own"
    );
    assert_eq!(
        empty_runs,
        keys.len() * sf2_map::EMPTY_RUN_IDS.len(),
        "the five empty run ids occur on every map"
    );
}

/// The three Faith in Destiny DLC maps are container version 4 (`docs/spec/SF2-MAP.md`,
/// SF2-MAP-CONTAINER-V4). The container walk is the version-3 one; the header carries the word the
/// payload transform is keyed with, every chunk sets `flags` bit 2, and the records decode to the
/// same shapes the 112 version-3 maps carry.
#[test]
fn the_fid_dlc_maps_are_container_version_4() {
    let Some(root) = std::env::var("SPELLFORCE2_FID_INSTALL")
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
    else {
        eprintln!("skipped: set SPELLFORCE2_FID_INSTALL to the Faith in Destiny install folder");
        return;
    };
    let dir = root.join("dlc").join("map").join("Campaign");
    let names = [
        "P601_SecretDiary.map",
        "P602_Drakkar_Hunt.map",
        "P603_The_Last_Stand.map",
    ];
    let mut files = 0usize;
    for name in names {
        let path = dir.join(name);
        let image = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(map.header().version(), 4, "{name}");
        assert_ne!(map.header().pad(), 0, "{name}");
        assert_eq!(map.chunks().len(), 25, "{name}");
        assert_eq!(map.write(), image, "{name}: re-emit is not byte-identical");
        for chunk in map.chunks() {
            assert!(
                chunk.flags() & 4 != 0,
                "{name}: chunk {} has flags {:#06x}, bit 2 is the v4 mark",
                chunk.id(),
                chunk.flags()
            );
        }
        // Chunk 9010 is the one tag that differs from the version-3 census (2, not 1).
        assert_eq!(map.chunk(9010).expect("texture").tag(), 2, "{name}");

        // Every record type the version-3 maps close on closes here too, on its own last byte.
        let mut closed = 0usize;
        for chunk in map.chunks() {
            if let Some(result) = closes(chunk.id(), chunk.raw(), chunk.tag()) {
                let end = result.unwrap_or_else(|e| panic!("{name}: chunk {}: {e}", chunk.id()));
                assert_eq!(
                    end,
                    chunk.raw().len(),
                    "{name}: chunk {} ends at {end}",
                    chunk.id()
                );
                closed += 1;
            }
        }
        assert!(closed >= 15, "{name}: only {closed} record types closed");

        // Every walk record starts with the entity category the factory switches on, the zero word
        // and entity version 2 - the shared prefix of SF2-MAP-ENTITIES.
        for id in ENTITY_CHUNKS {
            let Some(chunk) = map.chunk(id) else { continue };
            if chunk.raw().len() < 9 {
                continue;
            }
            let head = u32::from_le_bytes([
                chunk.raw()[0],
                chunk.raw()[1],
                chunk.raw()[2],
                chunk.raw()[3],
            ]);
            assert!(
                (1..=0x16).contains(&head) && !matches!(head, 9 | 12 | 16),
                "{name}: chunk {id} starts with {head}, outside the factory's creators"
            );
            if id != 1014 {
                assert_eq!(&chunk.raw()[4..8], &[0, 0, 0, 0], "{name}: chunk {id}");
                assert_eq!(chunk.raw()[8], 2, "{name}: chunk {id} entity version");
            }
        }

        // The three records the version-3 maps type whole close on their own last byte.
        let world_chunk = map.chunk(1000).expect("chunk 1000");
        let world = sf2_map::WorldRecord::parse(world_chunk.raw())
            .unwrap_or_else(|e| panic!("{name}: chunk 1000: {e}"));
        assert_eq!(world.end(), world_chunk.raw().len(), "{name}");
        assert!(
            matches!(
                world.version(),
                sf2_map::world::WORLD_VERSION_0D | sf2_map::world::WORLD_VERSION_0E
            ),
            "{name}: world version {:#04x}",
            world.version()
        );
        assert_eq!(world.entity_version(), 2, "{name}");
        assert!(
            matches!(
                (world.width(), world.height()),
                (256, 256) | (256, 512) | (512, 256) | (512, 512)
            ),
            "{name}: world {}x{}",
            world.width(),
            world.height()
        );

        let texture_chunk = map.chunk(9010).expect("chunk 9010");
        let texture = sf2_map::MapTexture::parse_tagged(texture_chunk.raw(), texture_chunk.tag())
            .unwrap_or_else(|e| panic!("{name}: chunk 9010: {e}"));
        assert!(texture.dlc_key().is_some(), "{name}: no DLC key in 9010");
        assert!(
            texture.dlc_word().is_some(),
            "{name}: no word after the DLC key"
        );
        assert_eq!(texture.end(), texture_chunk.raw().len(), "{name}");
        assert!(
            matches!(texture.version(), 0..=2),
            "{name}: texture version {}",
            texture.version()
        );

        let teams_chunk = map.chunk(9000).expect("chunk 9000");
        let teams = sf2_map::Teams::parse(teams_chunk.raw())
            .unwrap_or_else(|e| panic!("{name}: chunk 9000: {e}"));
        assert!(!teams.teams().is_empty(), "{name}");

        let players_chunk = map.chunk(3000).expect("chunk 3000");
        let players = sf2_map::Players::parse(players_chunk.raw())
            .unwrap_or_else(|e| panic!("{name}: chunk 3000: {e}"));
        assert!(!players.players().is_empty(), "{name}");

        files += 1;
        eprintln!(
            "{name}: v4, 25 chunks, {}x{} world, texture version {}, DLC key {:#x}/{}",
            world.width(),
            world.height(),
            texture.version(),
            texture.dlc_key().unwrap_or(0),
            texture.dlc_word().unwrap_or(0)
        );
    }
    assert_eq!(files, 3);
}

/// One record type's decoder for a chunk, when the crate has one: the payload's end offset or the
/// reason it does not close. The DLC maps run every decoder the version-3 maps run.
fn closes(id: u16, raw: &[u8], tag: u16) -> Option<Result<usize, String>> {
    let result = match id {
        1000 => sf2_map::WorldRecord::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1001 => sf2_map::Objects::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1003 => sf2_map::ObjectResources::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1004 => sf2_map::PlayerKits::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1006 => sf2_map::Buildings::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1007 => sf2_map::Figures::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1008 => sf2_map::Waters::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1010 => sf2_map::AtmoZones::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1011 => sf2_map::MusicZones::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1012 => sf2_map::Portals::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1014 => sf2_map::TeamSettings::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1018 => sf2_map::ScriptGroups::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1019 => sf2_map::WeatherRecord::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1020 => sf2_map::DefenseAreas::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1021 => sf2_map::Areas::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1022 => sf2_map::ScriptZones::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1024 => sf2_map::Impostors::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        3000 => sf2_map::Players::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        9000 => sf2_map::Teams::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        9010 => sf2_map::MapTexture::parse_tagged(raw, tag)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        1002 | 1009 | 1013 | 1015 | 1016 => sf2_map::EmptyEntityRun::parse(raw)
            .map(|record| record.end())
            .map_err(|error| error.to_string()),
        _ => return None,
    };
    Some(result)
}
