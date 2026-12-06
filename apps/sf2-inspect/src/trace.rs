// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf2-inspect trace` — read a GDS trace log (`GdsTrace.log`), summarise its sessions and diff
//! each traced map against the script host (`SF2-SCRIPT-TRACEDIFF`).
//!
//! ```text
//! sf2-inspect trace <log> [--map NAME] [--json OUT] [--install DIR]...
//!                         [--tolerance N] [--offset N] [--max-steps N] [--needs] [--no-diff]
//!                         [--world recording|game]
//! ```
//!
//! `--world game` steps the host against the real `sf2-game` world, loaded from the traced map
//! and the layer stack of the map's campaign (`recording`, the default, is the test world).
//! Without an install the command only summarises the log. The installs searched for a map's
//! scripts are the `--install` directories, then `SPELLFORCE2_INSTALL`, `SPELLFORCE2_FID`
//! (`SPELLFORCE2_FID_INSTALL`) and `SPELLFORCE2_DOTP`; the first that ships the traced platform
//! script is used. The log and the installs are only read.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use sf2_pak::products::Campaign;
use sf2_pak::profile::ProductMount;
use sf2_pak::{Archive, Mount};
use sf2_save::campaign::{set_tutorial, Tutorial};
use sf2_script::trace::{parse_log, Session};
use sf2_script::tracediff::{
    diff_map, log_json, session_json, session_summary, DiffOptions, Json, MapDiff,
};
use sf2_script::{GameWorld, MapBuild, RecordingWorld, ScriptHost};

/// Which world the host is stepped against (`--world`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorldKind {
    /// The recording world: every figure alive, every unmodelled condition false.
    Recording,
    /// The real `sf2-game` world over the campaign's own product stack (`SF2-SCRIPT-WORLD`).
    Game,
}

struct Options {
    log: PathBuf,
    map: Option<String>,
    json: Option<PathBuf>,
    installs: Vec<PathBuf>,
    diff: DiffOptions,
    needs: bool,
    no_diff: bool,
    world: WorldKind,
}

pub fn run(args: impl Iterator<Item = String>) -> ExitCode {
    let Some(options) = parse_options(args) else {
        return usage();
    };
    let bytes = match std::fs::read(&options.log) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{}: {e}", options.log.display());
            return ExitCode::FAILURE;
        }
    };
    let log = parse_log(&bytes);
    println!(
        "{}: {} lines, {} events, {} sessions, {} malformed lines, {} unknown-kind lines",
        options.log.display(),
        log.lines,
        log.events,
        log.sessions.len(),
        log.malformed.len(),
        log.unknown_lines
    );
    for m in log.malformed.iter().take(5) {
        println!("  malformed: {m}");
    }
    let sessions: Vec<&Session> = match &options.map {
        Some(name) => log.session_for(name).into_iter().collect(),
        None => log.sessions.iter().collect(),
    };
    if sessions.is_empty() {
        eprintln!("no session matches the map");
        return ExitCode::FAILURE;
    }
    let mut installs: Vec<Install> = options.installs.iter().cloned().map(Install::new).collect();
    for (var, alt) in [
        ("SPELLFORCE2_INSTALL", None),
        ("SPELLFORCE2_FID", Some("SPELLFORCE2_FID_INSTALL")),
        ("SPELLFORCE2_DOTP", None),
    ] {
        let value = std::env::var_os(var).or_else(|| alt.and_then(std::env::var_os));
        if let Some(path) = value.filter(|v| !v.is_empty()).map(PathBuf::from) {
            if path.is_dir() {
                installs.push(Install::new(path));
            }
        }
    }

    let mut out_maps: Vec<Json> = Vec::new();
    for session in sessions {
        println!();
        print!("{}", session_summary(session));
        let mut entry = vec![("session", session_json(session))];
        if options.needs || options.no_diff || installs.is_empty() {
            let needs = sf2_script::tracediff::command_needs(session);
            print_needs(&needs);
            entry.push(("command_needs", sf2_script::tracediff::needs_json(&needs)));
        }
        if !options.no_diff {
            match diff_session(session, &mut installs, options.diff, options.world) {
                Ok(diff) => {
                    print!("{}", diff.summary());
                    entry.push(("diff", diff.json()));
                }
                Err(why) => println!("  no diff: {why}"),
            }
        }
        out_maps.push(Json::obj(entry));
    }
    if let Some(path) = &options.json {
        let doc = Json::obj(vec![("log", log_json(&log)), ("maps", Json::Arr(out_maps))]);
        if let Err(e) = std::fs::write(path, doc.render()) {
            eprintln!("{}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!("\nwrote {}", path.display());
    }
    ExitCode::SUCCESS
}

fn print_needs(needs: &[sf2_script::tracediff::CommandNeed]) {
    println!("  command needs: {} classes", needs.len());
    for n in needs.iter().take(40) {
        println!(
            "    beat {:>6}  {:<9} {:<46} {}  x{}",
            n.first_beat, n.kind, n.class, n.host_rule, n.fires
        );
    }
}

fn parse_options(mut args: impl Iterator<Item = String>) -> Option<Options> {
    let mut o = Options {
        log: PathBuf::from(args.next()?),
        map: None,
        json: None,
        installs: Vec::new(),
        diff: DiffOptions::default(),
        needs: false,
        no_diff: false,
        world: WorldKind::Recording,
    };
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--world" => {
                o.world = match args.next()?.as_str() {
                    "recording" => WorldKind::Recording,
                    "game" => WorldKind::Game,
                    _ => return None,
                }
            }
            "--map" => o.map = Some(args.next()?),
            "--json" => o.json = Some(PathBuf::from(args.next()?)),
            "--install" => o.installs.push(PathBuf::from(args.next()?)),
            "--tolerance" => o.diff.tolerance = args.next()?.parse().ok()?,
            "--offset" => o.diff.step_offset = args.next()?.parse().ok()?,
            "--max-steps" => o.diff.max_steps = Some(args.next()?.parse().ok()?),
            "--needs" => o.needs = true,
            "--no-diff" => o.no_diff = true,
            _ => return None,
        }
    }
    Some(o)
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: sf2-inspect trace <log> [--map NAME] [--json OUT] [--install DIR]... \
         [--tolerance N] [--offset N] [--max-steps N] [--needs] [--no-diff] \
         [--world recording|game]"
    );
    ExitCode::FAILURE
}

// ---------------------------------------------------------------------------------- installs

/// The Windows path spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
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

/// One install, mounted on first use.
struct Install {
    root: PathBuf,
    mount: Option<Rc<RefCell<Mount>>>,
}

impl Install {
    fn new(root: PathBuf) -> Install {
        Install { root, mount: None }
    }

    fn mount(&mut self) -> Rc<RefCell<Mount>> {
        if let Some(m) = &self.mount {
            return Rc::clone(m);
        }
        let m = Rc::new(RefCell::new(open_mount(&self.root)));
        self.mount = Some(Rc::clone(&m));
        m
    }
}

/// Every `*.pak` under `<root>\<dir>\pak` and `<root>\pak`, ascending, under the loose tree.
fn open_mount(root: &Path) -> Mount {
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(root) {
        dirs.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    let mut paks: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(dir.join("pak")) else {
            continue;
        };
        paks.extend(files.flatten().map(|f| f.path()).filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
        }));
    }
    paks.sort();
    let mut mount = Mount::new();
    for path in paks {
        if let Ok(archive) = Archive::open(path) {
            mount.mount(archive);
        }
    }
    mount.mount_loose(root);
    mount
}

/// A traced map's scripts in an install: `<family>\map\campaign\<dir>`.
struct MapScript {
    family: String,
    dir: String,
}

/// The campaign directory the traced platform machine's script lives in, from its path
/// (`base\map\campaign\p300_westguard\script\n0.lua`).
fn script_dir_from_trace(session: &Session) -> Option<MapScript> {
    for m in &session.machines {
        for text in [&m.script_file, &m.path] {
            let parts: Vec<&str> = text.split('\\').collect();
            if let Some(i) = parts.iter().position(|p| *p == "campaign") {
                if let (Some(family), Some(dir)) = (
                    i.checked_sub(2).and_then(|f| parts.get(f)),
                    parts.get(i + 1),
                ) {
                    return Some(MapScript {
                        family: (*family).to_string(),
                        dir: (*dir).to_string(),
                    });
                }
            }
        }
    }
    None
}

/// The campaign directory from the platform name (`P300` -> `p300_*`), searched in the mount.
fn script_dir_from_mount(session: &Session, mount: &Mount) -> Option<MapScript> {
    let prefix = format!("{}_", session.map.to_ascii_lowercase());
    for key in mount.keys() {
        let parts: Vec<&str> = key.split('\\').collect();
        if let [family, "map", "campaign", dir, "script", file] = parts.as_slice() {
            if dir.starts_with(&prefix) && *file == format!("_{dir}.lua") {
                return Some(MapScript {
                    family: (*family).to_string(),
                    dir: (*dir).to_string(),
                });
            }
        }
    }
    None
}

/// Build the traced map in a fresh host and diff it against the trace.
fn diff_session(
    session: &Session,
    installs: &mut [Install],
    opts: DiffOptions,
    kind: WorldKind,
) -> Result<MapDiff, String> {
    if installs.is_empty() {
        return Err("no install (use --install DIR or SPELLFORCE2_INSTALL)".into());
    }
    let traced = script_dir_from_trace(session);
    for install in installs.iter_mut() {
        let mount = install.mount();
        let found = {
            let m = mount.borrow();
            traced
                .as_ref()
                .map(|t| MapScript {
                    family: t.family.clone(),
                    dir: t.dir.clone(),
                })
                .or_else(|| script_dir_from_mount(session, &m))
        };
        let Some(MapScript { family, dir }) = found else {
            continue;
        };
        let script = format!("{family}\\map\\campaign\\{dir}\\script\\_{dir}.lua");
        if mount.borrow().read(&normalise(&script)).is_err() {
            continue;
        }
        let (host, map_bytes) = build_map(&mount, &family, &dir)?;
        let mut main = host.main.borrow_mut();
        return match kind {
            WorldKind::Recording => {
                let mut world = RecordingWorld::new(true);
                Ok(diff_map(&mut main, &mut world, session, opts))
            }
            WorldKind::Game => {
                let mut world = game_world(&install.root, &dir, map_bytes.as_deref())?;
                // The session start's flags and the speech clips, as the campaign driver gives
                // them (`SF2-WORLD-NEWGAME-TUTORIAL`, `SF2-SCRIPT-CMD-CUTSCENESAYTIME`).
                if let Some(campaign) = Campaign::from_map_name(&dir) {
                    set_tutorial(campaign, Tutorial::default(), &mut main, &mut world);
                }
                let files = Rc::clone(&mount);
                world.set_speech_files(Rc::new(move |key| files.borrow().read(key).ok()));
                let diff = diff_map(&mut main, &mut world, session, opts);
                eprintln!(
                    "  game world: {} entities vanished, {} unmodelled call class(es)",
                    world.vanished(),
                    world.unmodelled().len()
                );
                Ok(diff)
            }
        };
    }
    Err(format!(
        "no install ships the platform script of {}",
        if session.map.is_empty() {
            "?"
        } else {
            &session.map
        }
    ))
}

/// The engine's map load: GDS, the platform script, the entity scripts, the save patch,
/// `PostScriptLoad()` (`SF2-SCRIPT-BOOT`). Returns the host and the map's bytes, which a game
/// world loads from.
fn build_map(
    mount: &Rc<RefCell<Mount>>,
    family: &str,
    dir: &str,
) -> Result<(ScriptHost, Option<Vec<u8>>), String> {
    let mut host = ScriptHost::new(1);
    {
        let mount = Rc::clone(mount);
        host.set_file_source(move |path| mount.borrow().read(&normalise(path)).ok());
    }
    host.load_gds()?;
    let present = |name: &str| mount.borrow().read(&normalise(name)).is_ok();
    let script = format!("{family}\\map\\campaign\\{dir}\\script\\_{dir}.lua");
    let list = format!("{family}\\map\\campaign\\{dir}\\script\\_{dir}_scriptlist.lua");
    let tag = format!("_{dir}");
    let map = format!("{family}\\map\\campaign\\{dir}.map");
    let map_bytes = mount.borrow().read(&normalise(&map)).ok();
    let patch = format!("{family}\\map\\campaign\\{dir}\\script\\_scriptsavegamepatch.lua");
    let report = host.build_map(&MapBuild {
        platform: &script,
        tag: &tag,
        script_list: present(&list),
        map: &map,
        map_bytes: map_bytes.as_deref(),
        patch: present(&patch).then_some(patch.as_str()),
    });
    for f in report.failures.iter().take(5) {
        eprintln!("  build failure: {f}");
    }
    Ok((host, map_bytes))
}

/// The real world of a traced map: its map file on the layer stack of the campaign's own product
/// (`SF2-PRODUCTS-CAMPAIGNS`: Shadow Wars and Dragon Storm play on Gold).
fn game_world(root: &Path, dir: &str, map: Option<&[u8]>) -> Result<GameWorld, String> {
    let campaign = Campaign::from_map_name(dir).ok_or_else(|| format!("{dir}: no campaign"))?;
    let product = campaign.product();
    let mount =
        ProductMount::open(product, root).map_err(|e| format!("{}: {e:?}", root.display()))?;
    let stack = sf2_data::layers::LayerStack::from_mount(&mount)
        .map_err(|e| format!("layer stack: {e}"))?;
    let bytes = map.ok_or_else(|| format!("{dir}: the map file is missing"))?;
    let map = sf2_map::Map::parse(bytes).map_err(|e| format!("{dir}: {e}"))?;
    let mut world =
        sf2_game::World::load(&map, &stack, product).map_err(|e| format!("{dir}: {e}"))?;
    // A new campaign starts with the human player's avatar (`SF2-WORLD-AVATAR`); where it stands
    // is open, so the origin is a stand-in.
    world.start_campaign(&stack, 26, Some([0.0, 0.0]));
    Ok(GameWorld::new(world))
}
