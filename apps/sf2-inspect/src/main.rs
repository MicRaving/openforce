// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf2-inspect` — mount a SpellForce 2 install's archives and report what is there.
//!
//! ```text
//! sf2-inspect <install> [--list PREFIX] [--read NAME]
//! sf2-inspect <install> --db [--chunk ID]
//! sf2-inspect <install> --maps
//! sf2-inspect <install> --map NAME
//! sf2-inspect campaign --start sw [--travel P302]
//! ```
//!
//! `--list` prints every name starting with `PREFIX` (case-insensitive) with its size and the
//! archive it resolves to; `--read` writes that payload's length and first bytes. `--db` opens the
//! three databases and prints, per chunk, its record count, its bytes and whether it decoded or
//! was preserved with a reason; `--chunk` narrows that to one id. `--map` prints one map's header
//! and, per chunk, its tag, flag word, sizes and first words. The install is opened read-only and
//! nothing is written anywhere.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod campaign;
mod trace;

const CHUNK_COLUMN: usize = 60;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(install) = args.next() else {
        return usage();
    };
    if install == "trace" {
        return trace::run(args);
    }
    if install == "campaign" {
        return campaign::run(args);
    }
    let mut prefix: Option<String> = None;
    let mut read: Option<String> = None;
    let mut database = false;
    let mut maps = false;
    let mut map: Option<String> = None;
    let mut chunk: Option<u16> = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--list" => match args.next() {
                Some(value) => prefix = Some(value.to_ascii_lowercase()),
                None => return usage(),
            },
            "--read" => match args.next() {
                Some(value) => read = Some(value),
                None => return usage(),
            },
            "--db" => database = true,
            "--maps" => maps = true,
            "--map" => match args.next() {
                Some(value) => map = Some(value),
                None => return usage(),
            },
            "--chunk" => match args.next().map(|v| v.parse::<u16>()) {
                Some(Ok(value)) => chunk = Some(value),
                _ => return usage(),
            },
            _ => return usage(),
        }
    }

    let install = PathBuf::from(install);
    if database {
        return report_databases(&install, chunk);
    }

    let mut mount = sf2_pak::Mount::new();
    let mut archives = 0usize;
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            match mount.mount_dir(&path) {
                Ok(count) => archives += count,
                Err(error) => {
                    eprintln!("{error}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    mount.mount_loose(&install);
    if archives == 0 {
        eprintln!(
            "{}: no *.pak found under base/pak, addon1/pak, addon2/pak or pak",
            install.display()
        );
        return ExitCode::FAILURE;
    }

    println!("archives            {archives}");
    println!("records             {}", mount.records());
    println!("distinct names      {}", mount.key_count());
    println!(
        "overridden records  {}",
        mount.records().saturating_sub(mount.key_count())
    );

    if let Some(name) = map {
        return report_map(&mount, &name);
    }

    if maps {
        return report_maps(&mount);
    }

    if let Some(prefix) = prefix {
        for key in mount.keys() {
            if !key.starts_with(&prefix) {
                continue;
            }
            if let Some((archive, entry)) = mount.resolve(key) {
                let file = archive
                    .path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("?");
                println!("{:>10}  {file:18}  {}", entry.size(), entry.name());
            }
        }
    }

    if let Some(name) = read {
        match mount.read(&name) {
            Ok(bytes) => {
                let head: String = bytes
                    .iter()
                    .take(32)
                    .map(|b| {
                        if b.is_ascii_graphic() || *b == b' ' {
                            char::from(*b)
                        } else {
                            '.'
                        }
                    })
                    .collect();
                println!("read {name}: {} bytes, starts {head:?}", bytes.len());
            }
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }

    ExitCode::SUCCESS
}

/// Print each database's chunks: id, declared count, payload size, and what the reader made of it.
fn report_databases(install: &Path, only: Option<u16>) -> ExitCode {
    let mut total_chunks = 0usize;
    let mut total_decoded = 0usize;
    let mut total_records = 0usize;
    let mut found = false;
    for name in [
        "base/data/GameData.cff",
        "base/data/english.cff",
        "addon1/data/gamedata.cff",
    ] {
        let path = install.join(name);
        if !path.is_file() {
            continue;
        }
        found = true;
        let database = match sf2_data::Database::open(&path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!("{name}: {error}");
                return ExitCode::FAILURE;
            }
        };
        println!(
            "\n{name}   {} chunks, {} decoded, {} preserved, {} records",
            database.chunks().len(),
            database.decoded().count(),
            database.preserved().count(),
            database.record_total()
        );
        for chunk in database.chunks() {
            if only.is_some_and(|id| id != chunk.id()) {
                continue;
            }
            total_chunks += 1;
            let layout = match chunk.plan() {
                Some(plan) => plan.class.to_string(),
                None => "-".to_string(),
            };
            let verdict = match chunk.decoded() {
                sf2_data::Decoded::Records(records) => {
                    total_decoded += 1;
                    total_records += records.len();
                    "records".to_string()
                }
                sf2_data::Decoded::Preserved { reason } => {
                    let mut text = format!("preserved: {reason}");
                    if text.len() > CHUNK_COLUMN {
                        text.truncate(CHUNK_COLUMN.saturating_sub(3));
                        text.push_str("...");
                    }
                    text
                }
            };
            println!(
                "  {:>5}  {:>5} records  {:>8} B  {:<10} {verdict}",
                chunk.id(),
                chunk.count(),
                chunk.raw().len(),
                if layout.is_empty() { "-" } else { &layout },
            );
        }
    }
    if !found {
        eprintln!(
            "{}: no GameData.cff, english.cff or addon gamedata.cff",
            install.display()
        );
        return ExitCode::FAILURE;
    }
    println!(
        "\n{total_chunks} chunks listed, {total_decoded} decoded, {total_records} records typed"
    );
    ExitCode::SUCCESS
}

/// Print the map inventory: entries, distinct maps, chunk payloads and the maps that carry `1024`.
fn report_maps(mount: &sf2_pak::Mount) -> ExitCode {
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
    println!(
        "
maps                {entries} entries, {} distinct",
        keys.len()
    );
    let mut payloads = 0usize;
    let mut with_1024 = 0usize;
    for key in &keys {
        let image = match mount.read(key) {
            Ok(image) => image,
            Err(error) => {
                eprintln!("{key}: {error}");
                return ExitCode::FAILURE;
            }
        };
        let unit_map = match sf2_map::Map::parse(&image) {
            Ok(map) => map,
            Err(error) => {
                eprintln!("{key}: {error}");
                return ExitCode::FAILURE;
            }
        };
        payloads += unit_map.chunks().len();
        if unit_map.chunk(1024).is_some() {
            with_1024 += 1;
        }
    }
    println!(
        "  {payloads} chunk payloads, {with_1024} of the {} maps carry 1024",
        keys.len()
    );
    println!(
        "  every payload preserved; 1000, 1001, 1003, 1004, 1006, 1007, 1008, 1010-1012, 1018, 1019-1022, 1024, 3000, 9000, 9010 are typed"
    );
    println!("  (WorldRecord, Objects, ObjectResources, PlayerKits, Figures, AtmoZones,");
    println!("   MusicZones, Portals, WeatherRecord, DefenseAreas, Areas, ScriptZones, Waters,");
    println!("   Buildings, ScriptGroups, Impostors, Teams, Players, MapTexture)");
    ExitCode::SUCCESS
}

/// Print one map: the container header, then per chunk its tag, flags, sizes and first words.
fn report_map(mount: &sf2_pak::Mount, name: &str) -> ExitCode {
    let image = match mount.read(name) {
        Ok(image) => image,
        Err(error) => {
            eprintln!("{name}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let map = match sf2_map::Map::parse(&image) {
        Ok(map) => map,
        Err(error) => {
            eprintln!("{name}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let header = map.header();
    println!(
        "
{name}
  {} bytes, version {}, file type {}, word {}, {} chunks",
        image.len(),
        header.version(),
        header.file_type(),
        header.word(),
        map.chunks().len()
    );
    println!("    id  tag   flags   declared    stored  first 24 bytes");
    for chunk in map.chunks() {
        let head: String = chunk
            .raw()
            .iter()
            .take(24)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        println!(
            "  {:>5}  {:>3}  {:#06x}  {:>10}  {:>8}  {head}",
            chunk.id(),
            chunk.tag(),
            chunk.flags(),
            chunk.raw().len(),
            chunk.stored().len()
        );
    }
    if let Some(chunk) = map.chunk(1000) {
        match sf2_map::WorldRecord::parse(chunk.raw()) {
            Ok(world) => {
                let objects = world.objects();
                let grass = world.grass();
                println!(
                    "
  world            {}x{}, version {:#04x}, {} terrain slots, {} B",
                    world.width(),
                    world.height(),
                    world.version(),
                    world.terrain().len(),
                    chunk.raw().len()
                );
                println!("    music          {}", world.music()[0]);
                println!("                   {}", world.music()[1]);
                println!("    atmoset        {}", world.paths()[0]);
                println!("                   {}", world.paths()[2]);
                println!(
                    "    terrain        object versions {}/{}, {} floats each, extent {:.1}x{:.1}",
                    objects[0].version(),
                    objects[1].version(),
                    objects[0].floats(),
                    objects[0].extent()[0],
                    objects[0].extent()[1]
                );
                println!(
                    "    grass          version {}, layers {}",
                    grass.version(),
                    grass
                        .layers()
                        .iter()
                        .map(|layer| format!(
                            "{} {}x{}",
                            layer.name(),
                            layer.width(),
                            layer.height()
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                match world.tail_grid() {
                    Some(tail) => println!(
                        "    tail grid      {}x{} u16, trailing {}",
                        tail.width(),
                        tail.height(),
                        tail.trailing()
                    ),
                    None => println!("    tail grid      none (world version 0x0D)"),
                }
                println!(
                    "    record ends    {:#x} of {:#x} B",
                    world.end(),
                    chunk.raw().len()
                );
            }
            Err(error) => println!(
                "
  world record: {error}"
            ),
        }
    }
    if let Some(chunk) = map.chunk(1004) {
        match sf2_map::PlayerKits::parse(chunk.raw()) {
            Ok(kits) => {
                println!(
                    "
  player kits      {} records, {} B",
                    kits.kits().len(),
                    chunk.raw().len()
                );
                for kit in kits.kits().iter().take(4) {
                    println!(
                        "    {:<20} {} item(s), flag {}",
                        kit.tag(),
                        kit.items().len(),
                        kit.flag()
                    );
                }
            }
            Err(error) => println!(
                "
  player kits: {error}"
            ),
        }
    }
    if let Some(chunk) = map.chunk(1007) {
        match sf2_map::Figures::parse(chunk.raw()) {
            Ok(figures) => {
                println!(
                    "\n  figures          {} records, {} B",
                    figures.figures().len(),
                    chunk.raw().len()
                );
                for figure in figures.figures().iter().take(4) {
                    let position = figure.positioned().position();
                    println!(
                        "    {:<20} at ({:.1}, {:.1}, {:.1}), {} aspect(s)",
                        figure.entity().tag().unwrap_or("-"),
                        position[0],
                        position[1],
                        position[2],
                        figure.entity().aspects().len()
                    );
                }
            }
            Err(error) => println!("\n  figures: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1012) {
        match sf2_map::Portals::parse(chunk.raw()) {
            Ok(portals) => {
                println!(
                    "\n  portal points    {} records, {} B",
                    portals.portals().len(),
                    chunk.raw().len()
                );
                for portal in portals.portals().iter().take(4) {
                    let position = portal.positioned().position();
                    println!(
                        "    {:<20} at ({:.1}, {:.1}, {:.1})",
                        portal.name(),
                        position[0],
                        position[1],
                        position[2]
                    );
                }
            }
            Err(error) => println!("\n  portal points: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1001) {
        match sf2_map::Objects::parse(chunk.raw()) {
            Ok(objects) => {
                println!(
                    "\n  objects          {} records, {} B",
                    objects.objects().len(),
                    chunk.raw().len()
                );
                for object in objects.objects().iter().take(3) {
                    let position = object.positioned().position();
                    let values = object.values();
                    println!(
                        "    kind {:>5}  values ({:.3}, {:.3})  at ({:.1}, {:.1}, {:.1})",
                        object.kind(),
                        values[0],
                        values[1],
                        position[0],
                        position[1],
                        position[2]
                    );
                }
            }
            Err(error) => println!("\n  objects: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1003) {
        match sf2_map::ObjectResources::parse(chunk.raw()) {
            Ok(resources) => {
                println!(
                    "\n  object resources {} records, {} B",
                    resources.resources().len(),
                    chunk.raw().len()
                );
                for resource in resources.resources().iter().take(3) {
                    let values = resource.values();
                    println!(
                        "    kind {:>5}  values ({:.3}, {:.3})",
                        resource.kind(),
                        values[0],
                        values[1]
                    );
                }
            }
            Err(error) => println!("\n  object resources: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1008) {
        match sf2_map::Waters::parse(chunk.raw()) {
            Ok(waters) => {
                println!(
                    "\n  water            {} records, {} B",
                    waters.waters().len(),
                    chunk.raw().len()
                );
                for water in waters.waters().iter().take(3) {
                    println!(
                        "    version {}{}  level {:>6.1}  preset {}  {:?}",
                        water.version(),
                        if water.flagged() { " flagged" } else { "" },
                        water.level(),
                        water.preset(),
                        water.names()
                    );
                }
            }
            Err(error) => println!("\n  water: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1006) {
        match sf2_map::Buildings::parse(chunk.raw()) {
            Ok(buildings) => {
                println!(
                    "\n  buildings        {} records, {} B",
                    buildings.buildings().len(),
                    chunk.raw().len()
                );
                for building in buildings.buildings().iter().take(3) {
                    let position = building.positioned().position();
                    println!(
                        "    id {:>4}  variant {}  word {}  rts {}  flags {} {}  links {:?}  at ({:.1}, {:.1}, {:.1})",
                        building.id(),
                        building.variant(),
                        building.word(),
                        building.rts(),
                        building.flag_four(),
                        building.flag_eight(),
                        building.links(),
                        position[0],
                        position[1],
                        position[2]
                    );
                }
            }
            Err(error) => println!("\n  buildings: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1018) {
        match sf2_map::ScriptGroups::parse(chunk.raw()) {
            Ok(groups) => {
                println!(
                    "\n  script groups    {} records, {} B",
                    groups.groups().len(),
                    chunk.raw().len()
                );
                for group in groups.groups().iter().take(3) {
                    println!(
                        "    tag {:?}  version {}  names {:?}",
                        group.entity().tag().unwrap_or_default(),
                        group.version(),
                        group.names().iter().take(3).collect::<Vec<_>>()
                    );
                }
            }
            Err(error) => println!("\n  script groups: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1024) {
        match sf2_map::Impostors::parse(chunk.raw()) {
            Ok(impostors) => {
                println!(
                    "\n  impostors        {} records, {} B",
                    impostors.impostors().len(),
                    chunk.raw().len()
                );
                for impostor in impostors.impostors().iter().take(3) {
                    let position = impostor.position();
                    println!(
                        "    {:?}  version {}  {:<40} at ({:.1}, {:.1}, {:.1})  extent {:.1}",
                        impostor.entity().tag().unwrap_or_default(),
                        impostor.version(),
                        impostor.model(),
                        position[0],
                        position[1],
                        position[2],
                        impostor.extent()
                    );
                }
            }
            Err(error) => println!("\n  impostors: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(9000) {
        match sf2_map::Teams::parse(chunk.raw()) {
            Ok(teams) => {
                println!(
                    "\n  teams            {} records, {} B",
                    teams.teams().len(),
                    chunk.raw().len()
                );
                for team in teams.teams() {
                    let players: usize =
                        team.entries().iter().map(|entry| entry.links().len()).sum();
                    println!(
                        "    {:?}  version {}  {} entries, {} players, {} relations, {} rows",
                        team.name(),
                        team.version(),
                        team.entries().len(),
                        players,
                        team.settings().pairs().len(),
                        team.settings().rows().len()
                    );
                    for entry in team.entries().iter().take(4) {
                        println!(
                            "      {:<14} kind {:>2}  code {:?}  players {:?}",
                            entry.name(),
                            entry.kind(),
                            entry.code(),
                            entry
                                .links()
                                .iter()
                                .map(|link| link.player())
                                .collect::<Vec<_>>()
                        );
                    }
                }
            }
            Err(error) => println!("\n  teams: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(3000) {
        match sf2_map::Players::parse(chunk.raw()) {
            Ok(players) => {
                println!(
                    "\n  players          {} records, {} B",
                    players.players().len(),
                    chunk.raw().len()
                );
                for player in players.players().iter().take(4) {
                    let data = player.data();
                    println!(
                        "    {:<22} version {}  {} values {:?}  names {:?}  {} pairs  {} words  {} tail",
                        player.name(),
                        data.version(),
                        data.values().len(),
                        data.values()
                            .iter()
                            .take(3)
                            .map(|value| (value.index(), value.value()))
                            .collect::<Vec<_>>(),
                        data.names().iter().take(2).collect::<Vec<_>>(),
                        data.pairs().len(),
                        data.words().len(),
                        data.tail().len()
                    );
                }
            }
            Err(error) => println!("\n  players: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(9010) {
        match sf2_map::MapTexture::parse(chunk.raw()) {
            Ok(texture) => {
                let body = texture.texture();
                println!(
                    "\n  texture          v{} {} {} × {} px, {} units, {} B",
                    texture.version(),
                    texture.name(),
                    body.width(),
                    body.height(),
                    body.size_units(),
                    chunk.raw().len()
                );
                println!(
                    "    second name {:?}  load screen {:?}  words {} {}",
                    texture.second_name(),
                    texture.load_screen(),
                    texture.first(),
                    texture.second()
                );
            }
            Err(error) => println!("\n  texture: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1010) {
        match sf2_map::AtmoZones::parse(chunk.raw()) {
            Ok(zones) => {
                println!(
                    "\n  atmo zones       {} records, {} B",
                    zones.zones().len(),
                    chunk.raw().len()
                );
                for zone in zones.zones().iter().take(3) {
                    let bounds = zone.bounds();
                    let span = zone.span();
                    println!(
                        "    {} -> {}  {:.3} … {:.3}  mode {}  box ({:.1}, {:.1}, {:.1}) … ({:.1}, {:.1}, {:.1})",
                        zone.atmoset(),
                        zone.atmoset_alternate(),
                        span[0],
                        span[1],
                        zone.mode(),
                        bounds[0][0],
                        bounds[0][1],
                        bounds[0][2],
                        bounds[1][0],
                        bounds[1][1],
                        bounds[1][2]
                    );
                }
            }
            Err(error) => println!("\n  atmo zones: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1011) {
        match sf2_map::MusicZones::parse(chunk.raw()) {
            Ok(zones) => {
                println!(
                    "\n  music zones      {} records, {} B",
                    zones.zones().len(),
                    chunk.raw().len()
                );
                for zone in zones.zones().iter().take(2) {
                    let times = zone.times();
                    println!(
                        "    times {:.3} / {:.3} / {:.3}  first {}",
                        times[0],
                        times[1],
                        times[2],
                        zone.tracks().first().map_or("", String::as_str)
                    );
                }
            }
            Err(error) => println!("\n  music zones: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1020) {
        match sf2_map::DefenseAreas::parse(chunk.raw()) {
            Ok(areas) => {
                println!(
                    "\n  defence areas    {} records, {} B",
                    areas.areas().len(),
                    chunk.raw().len()
                );
                for area in areas.areas().iter().take(4) {
                    let position = area.positioned().position();
                    println!(
                        "    {:<20} size {:>6.1}  words {:?}  at ({:.1}, {:.1}, {:.1})",
                        area.name(),
                        area.extent(),
                        area.words(),
                        position[0],
                        position[1],
                        position[2]
                    );
                }
            }
            Err(error) => println!("\n  defence areas: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1022) {
        match sf2_map::ScriptZones::parse(chunk.raw()) {
            Ok(zones) => {
                println!(
                    "\n  script zones     {} records, {} B",
                    zones.zones().len(),
                    chunk.raw().len()
                );
                for zone in zones.zones().iter().take(2) {
                    let bounds = zone.bounds();
                    println!(
                        "    box ({:.1}, {:.1}, {:.1}) … ({:.1}, {:.1}, {:.1}), values {:?}",
                        bounds[0][0],
                        bounds[0][1],
                        bounds[0][2],
                        bounds[1][0],
                        bounds[1][1],
                        bounds[1][2],
                        zone.values()
                    );
                }
            }
            Err(error) => println!("\n  script zones: {error}"),
        }
    }
    if let Some(chunk) = map.chunk(1019) {
        match sf2_map::WeatherRecord::parse(chunk.raw()) {
            Ok(weather) => {
                println!(
                    "
  weather          version {}, {} set(s), {} B",
                    weather.version(),
                    weather.entries().len(),
                    chunk.raw().len()
                );
                for entry in weather.entries() {
                    println!("    set {:<3}        {}", entry.value(), entry.path());
                }
            }
            Err(error) => println!(
                "
  weather record: {error}"
            ),
        }
    }
    if let Some(chunk) = map.chunk(1021) {
        match sf2_map::Areas::parse(chunk.raw()) {
            Ok(areas) => {
                println!(
                    "
  no-build areas   {} records, {} B",
                    areas.areas().len(),
                    chunk.raw().len()
                );
                for area in areas.areas().iter().take(4) {
                    let position = area.positioned().position();
                    println!(
                        "    {:<20} extent {:>6.1}  at ({:.1}, {:.1}, {:.1})",
                        area.entity().tag().unwrap_or("-"),
                        area.extent(),
                        position[0],
                        position[1],
                        position[2]
                    );
                }
            }
            Err(error) => println!(
                "
  no-build areas: {error}"
            ),
        }
    }
    ExitCode::SUCCESS
}

fn usage() -> ExitCode {
    eprintln!("usage: sf2-inspect trace <log> [--map NAME] [--json OUT] [--install DIR] ...");
    eprintln!("usage: sf2-inspect <install> [--list PREFIX] [--read NAME]");
    eprintln!("       sf2-inspect <install> --db [--chunk ID]");
    eprintln!("       sf2-inspect <install> --maps");
    eprintln!("       sf2-inspect <install> --map NAME");
    ExitCode::from(2)
}
