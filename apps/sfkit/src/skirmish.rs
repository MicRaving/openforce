// SPDX-License-Identifier: GPL-3.0-or-later
//! `skirmish.run`: computer players against each other on a shipped multiplayer map, headless
//! (lane ai-r38, H14, `docs/spec/AI-02.md`).
//!
//! The match is built as a free game builds it: the map's world (the walker's
//! [`crate::walk::Catalogs::build_world`]), one avatar per seat of the map's seat list (the
//! `0x35` marker group, the same list the free-game screen offers) with the starter plan board,
//! and an [`sf_ai::Skirmish`] that plays every seat through the player's commands. The run reports
//! the winner, the time, the buildings, the armies and the causes. Deterministic: the match seed
//! seeds the sim's one stream and nothing reads a clock.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sf_ai::{Difficulty, SeatSetup, Skirmish};
use sf_core::error::{Error, ErrorKind, R};
use sf_game::rts::PlanKit;
use sf_game::{AvatarChoice, Cell, GridPlanner, StarterKit, World};

use crate::commands::Context;
use crate::walk::Catalogs;

fn fail(kind: ErrorKind, message: impl Into<String>) -> Error {
    Error::new(kind).context(message.into())
}

/// What a match needs besides the walker's catalogues: the plan board and the hero template.
pub struct Kit {
    pub cat: Catalogs,
    pub plans: Option<PlanKit>,
    /// The multiplayer heroes (`figure_template\predefined\pdm_*.des`): sheet, kit (equipment,
    /// spells, rune board) and the six-race plan board, by stem.
    pub heroes: Vec<Hero>,
}

fn starter_doc(vfs: &sf_io::vfs::Vfs, rel: &str) -> Option<sf_assets::DesDocument> {
    [
        format!("figure_template/{rel}.des"),
        format!("figure_templates/{rel}.des"),
    ]
    .iter()
    .find_map(|p| vfs.read_virtual(p).ok())
    .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
}

impl Kit {
    pub fn load(install: &Path, corpus: &Path) -> R<Kit> {
        let cat = Catalogs::load(install, corpus)?;
        let mut vfs = sf_io::vfs::Vfs::new();
        let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
            .map_err(|e| fail(ErrorKind::Io, format!("{}: {e}", install.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
            .collect();
        sf_io::pak::sort_mount_order(&mut paks);
        for pak in &paks {
            vfs.add_pak("", pak)?;
        }
        let plans = starter_doc(&vfs, "starterkit/sk_all")
            .map(|d| PlanKit::from_des(&d))
            .filter(|k| !k.is_empty());
        // The multiplayer heroes (`pdm_01`..`pdm_10`): each carries its own six-race plan board
        // and rune board, as a multiplayer player starts.
        let mut heroes = Vec::new();
        for n in 1..=10 {
            let stem = format!("pdm_{n:02}");
            if let Some(doc) = starter_doc(&vfs, &format!("predefined/{stem}")) {
                if let Some(choice) = AvatarChoice::from_template(&doc) {
                    heroes.push(Hero {
                        stem,
                        choice,
                        kit: StarterKit::from_des(&doc),
                        plans: PlanKit::from_des(&doc),
                    });
                }
            }
        }
        Ok(Kit { cat, plans, heroes })
    }
}

/// A multiplayer hero template.
pub struct Hero {
    pub stem: String,
    pub choice: AvatarChoice,
    pub kit: StarterKit,
    pub plans: PlanKit,
}

/// A seat of a multiplayer map: the `0x35` prefix's seats (the free-game screen's list,
/// UI-01-66; a version-4 versus map's per-player start points, MAP-01-15), the race from the
/// label.
#[derive(Clone, Debug)]
pub struct MapSeat {
    pub race: u8,
    pub cell: Cell,
    pub label: u16,
}

pub fn seats_of(doc: &sf_map::MapDocument) -> Vec<MapSeat> {
    doc.views
        .lightmap
        .as_ref()
        .and_then(|l| l.markers.as_ref())
        .map(|m| {
            m.seats()
                .into_iter()
                .map(|k| MapSeat {
                    race: sf_ui::freegame::race_of_label(k.label_id).unwrap_or(1),
                    cell: Cell::new(k.x, k.y),
                    label: k.label_id,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn inspect(kit: &Kit, map: &Path) -> R<Value> {
    let (world, doc) = kit.cat.build_world(map)?;
    let seats = seats_of(&doc);
    let mut out_seats = Vec::new();
    for s in &seats {
        let mut near: Vec<(u16, u16, Option<u8>, u16, u16)> = world
            .rts
            .monuments
            .values()
            .map(|m| {
                (
                    sf_game::buildings::engine_distance(m.cell, s.cell),
                    m.kind,
                    m.race(),
                    m.cell.x,
                    m.cell.y,
                )
            })
            .collect();
        near.sort_unstable();
        near.truncate(5);
        let mut deposits = Vec::new();
        for r in [
            sf_game::rts::Resource::Tree,
            sf_game::rts::Resource::Stone,
            sf_game::rts::Resource::Iron,
        ] {
            let mut d: Vec<u16> = world
                .rts
                .objects
                .resources
                .values()
                .filter(|o| sf_game::rts::Resource::of_type(o.kind) == Some(r))
                .map(|o| sf_game::buildings::engine_distance(o.cell, s.cell))
                .collect();
            d.sort_unstable();
            d.truncate(3);
            deposits.push(json!({"resource": format!("{r:?}"), "nearest": d}));
        }
        out_seats.push(json!({
            "deposits": deposits,
            "race": s.race, "cell": [s.cell.x, s.cell.y], "label": s.label,
            "sector": world.grid.sector(s.cell),
            "monuments": near.iter().map(|(d,k,r,x,y)| json!({"d":d,"kind":k,"race":r,"cell":[x,y]})).collect::<Vec<_>>(),
        }));
    }
    let neutrals = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.owner == 0)
        .count();
    let mut plans = Vec::new();
    if let (Some(pk), Some(cat)) = (
        kit.heroes.first().map(|h| &h.plans),
        world.rts.catalog.as_ref(),
    ) {
        let mut w = World::new(world.grid.clone(), kit.cat.jobs.clone());
        w.rts.catalog = world.rts.catalog.clone();
        w.apply_plan_kit(1, pk);
        // The six shipped races and every mod race the race table names (RACE-NEW).
        for race in cat.race_defs.keys().copied().filter(|r| *r != 0) {
            let b: Vec<Value> = w
                .building_plans(1, race)
                .iter()
                .map(|k| {
                    let def = cat.buildings.get(k);
                    json!({
                        "kind": k,
                        "work": format!("{:?}", sf_game::rts::construction::workplace(*k).map(|w| w.work)),
                        "requires": def.map(|d| d.requires),
                        "cost": def.map(|d| d.cost.clone()),
                        "workers": def.map(|d| d.max_workers),
                    })
                })
                .collect();
            let u: Vec<Value> = w
                .unit_plans(1, race)
                .iter()
                .map(|u| {
                    let def = cat.army.get(u);
                    json!({"unit": u, "cost": def.map(|d| d.cost.clone()), "requires": def.map(|d| d.requires.clone())})
                })
                .collect();
            plans.push(json!({"race": race, "buildings": b, "units": u}));
        }
    }
    Ok(json!({
        "map": map.display().to_string(),
        "side": world.grid.size(),
        "seats": out_seats,
        "monuments": world.rts.monuments.len(),
        "deposits": world.rts.objects.resources.len(),
        "neutral_figures": neutrals,
        "heroes": kit.heroes.iter().map(|h| h.stem.clone()).collect::<Vec<_>>(),
        "plans": plans,
    }))
}

fn path_param(params: &Value, key: &str, env: &str) -> Option<PathBuf> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(env).map(PathBuf::from))
}

pub fn run(_ctx: &Context, params: &Value) -> R<Value> {
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail(ErrorKind::Schema, "no install (SPELLFORCE_INSTALL)"))?;
    let corpus = path_param(params, "corpus", "SPELLFORCE_CORPUS")
        .ok_or_else(|| fail(ErrorKind::Schema, "no corpus (SPELLFORCE_CORPUS)"))?;
    // A parameterless probe is a reach, not a job (`crate::probe`): a root that is not there is
    // a stated skip, the shape `mods.*` and the censuses use, instead of loading the catalogues
    // (and failing on the first missing file) in a parameterless call.
    for (what, root) in [("install", &install), ("corpus", &corpus)] {
        if !root.is_dir() {
            return Ok(json!({
                "status": "skipped",
                "reason": format!("the {what} {} is not present", root.display()),
            }));
        }
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): a match with nothing named
    // would play a whole game (36,000 ticks) - the work itself. The answer names the
    // parameters a match takes, before the catalogues are loaded.
    if params.get("map").is_none()
        && params.get("ticks").is_none()
        && params.get("seeds").is_none()
        && params.get("seed").is_none()
        && params.get("inspect").and_then(Value::as_bool) != Some(true)
    {
        return Err(fail(
            ErrorKind::Schema,
            "skirmish.run: name the match (map, ticks, seed/seeds) or pass inspect: true; a \
             parameterless call would play a whole game",
        ));
    }
    let kit = Kit::load(&install, &corpus)?;
    let map = params
        .get("map")
        .and_then(Value::as_str)
        .unwrap_or("map/lan/The_Pit.map");
    // A loose file first (the install, the corpus, the path as given); else the map by name from
    // a `map.ofpak` (the install's, the corpus's, the setup's game folder), unpacked once into
    // the cache (`sf_mod::MapSources`).
    let mut roots = vec![install.clone(), corpus.clone()];
    if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
        roots.push(gamedata.root().to_path_buf());
    }
    let map = [install.join(map), corpus.join(map), PathBuf::from(map)]
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| sf_mod::MapSources::new(&roots).find(map))
        .ok_or_else(|| fail(ErrorKind::Schema, format!("no map {map}")))?;
    if params.get("inspect").and_then(Value::as_bool) == Some(true) {
        return inspect(&kit, &map);
    }
    let difficulties: Vec<Difficulty> = match params.get("seats").and_then(Value::as_array) {
        Some(a) => a
            .iter()
            .map(|v| {
                v.as_str().and_then(Difficulty::parse).ok_or_else(|| {
                    fail(
                        ErrorKind::Schema,
                        format!("seat {v}: not easy, medium, hard or extreme"),
                    )
                })
            })
            .collect::<R<Vec<_>>>()?,
        None => vec![Difficulty::Hard, Difficulty::Hard],
    };
    let ticks = params
        .get("ticks")
        .and_then(Value::as_u64)
        .unwrap_or(36_000);
    let seeds: Vec<u64> = match params.get("seeds").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).collect(),
        None => vec![params.get("seed").and_then(Value::as_u64).unwrap_or(1)],
    };
    // Which map seats play (indices into the seat list); default the first N.
    let places: Option<Vec<usize>> = params.get("places").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_u64)
            .filter_map(|n| usize::try_from(n).ok())
            .collect()
    });
    // A race per seat, in seat order (null: the map's): the trolls have no multiplayer seat, so
    // a troll seat is forced (r68). The seat plays the monuments of that race nearest it.
    // Also `OPENFORCE_SKIRMISH_RACES=4,-` (comma-separated, `-` for the map's) for a caller that
    // cannot pass `races`.
    let races: Vec<Option<u8>> = params
        .get("races")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect()
        })
        .or_else(|| {
            std::env::var("OPENFORCE_SKIRMISH_RACES").ok().map(|s| {
                s.split(',')
                    .map(|t| t.trim().parse::<u8>().ok().filter(|r| *r != 0))
                    .collect()
            })
        })
        .unwrap_or_default();
    let rotate = params
        .get("rotate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let log = params.get("log").and_then(Value::as_bool).unwrap_or(false);
    // What the seats know of the enemy (AI-01-17b): fair (default) or faithful.
    let knowledge = match params.get("knowledge").and_then(Value::as_str) {
        Some(text) => sf_ai::Knowledge::parse(text).ok_or_else(|| {
            fail(
                ErrorKind::Schema,
                format!("knowledge {text}: not fair or faithful"),
            )
        })?,
        None => sf_ai::Knowledge::Fair,
    };
    let mut matches = Vec::new();
    for (n, seed) in seeds.iter().enumerate() {
        // Rotating swaps the seats between matches, so no difficulty keeps the better start.
        let mut diffs = difficulties.clone();
        if rotate && !diffs.is_empty() {
            let k = n % diffs.len();
            diffs.rotate_left(k);
        }
        let spec = MatchSpec {
            map: map.clone(),
            difficulties: diffs,
            places: places.clone(),
            races: races.clone(),
            seed: *seed,
            ticks,
            log,
            knowledge,
        };
        let result = play_match(&kit, &spec)?;
        eprintln!(
            "skirmish: seed {seed}: {}",
            result.get("summary").and_then(Value::as_str).unwrap_or("")
        );
        matches.push(result);
    }
    Ok(json!({ "map": map.display().to_string(), "matches": matches }))
}

/// One match to play.
pub struct MatchSpec {
    pub map: PathBuf,
    /// The difficulty of each seat in seat order (owners 1, 2, ...).
    pub difficulties: Vec<Difficulty>,
    pub places: Option<Vec<usize>>,
    /// A forced race per seat (seat order; `None` or missing: the map's).
    pub races: Vec<Option<u8>>,
    pub seed: u64,
    pub ticks: u64,
    pub log: bool,
    /// What the seats know of the enemy (`Game.AiKnowledge`): fair (their own fog, default) or
    /// faithful (the engine's global influence layer, AI-01-17b).
    pub knowledge: sf_ai::Knowledge,
}

/// Build a match: the map's world, one avatar per seat with its hero template's plans and rune
/// board, and the computer players.
pub fn build_match(kit: &Kit, spec: &MatchSpec) -> R<(World, Skirmish, Vec<SeatSetup>)> {
    let (mut world, doc) = kit.cat.build_world(&spec.map)?;
    let seats = seats_of(&doc);
    if seats.len() < spec.difficulties.len() {
        return Err(fail(
            ErrorKind::Schema,
            format!("the map has {} seats", seats.len()),
        ));
    }
    let places: Vec<usize> = spec
        .places
        .clone()
        .unwrap_or_else(|| (0..spec.difficulties.len()).collect());
    let mut skirmish = Skirmish::with_knowledge(spec.seed, spec.knowledge);
    let mut setups = Vec::new();
    for (n, difficulty) in spec.difficulties.iter().enumerate() {
        let Some(seat) = places.get(n).and_then(|p| seats.get(*p)) else {
            return Err(fail(ErrorKind::Schema, "a place names no seat"));
        };
        let owner = u16::try_from(n + 1).unwrap_or(1);
        // The hero template: drawn from the seed, so matches vary.
        let pick = usize::try_from((spec.seed.wrapping_mul(31) + n as u64 * 7) % 10).unwrap_or(0);
        let hero = kit
            .heroes
            .get(pick % kit.heroes.len().max(1))
            .ok_or_else(|| fail(ErrorKind::Schema, "no multiplayer hero template"))?;
        // The seat's cell is its bindstone's: the avatar stands on the first free cell by it.
        let occupied = world.occupants(u16::MAX);
        let at = sf_game::spells::spiral()
            .iter()
            .take(400)
            .filter_map(|(dx, dy)| {
                let x = u16::try_from(i32::from(seat.cell.x) + i32::from(*dx)).ok()?;
                let y = u16::try_from(i32::from(seat.cell.y) + i32::from(*dy)).ok()?;
                Some(Cell::new(x, y))
            })
            .find(|c| world.grid.passable(*c) && !occupied.contains_key(c))
            .unwrap_or(seat.cell);
        let mut avatar = kit.cat.units.build_avatar(&hero.choice, &hero.kit, at);
        avatar.owner = owner;
        avatar.cell = at;
        avatar.destination = at;
        let slot = world
            .free_slot()
            .ok_or_else(|| fail(ErrorKind::Schema, "no free figure slot"))?;
        world.insert(slot, avatar);
        world.start_idle(slot);
        world.apply_plan_kit(owner, &hero.plans);
        world.start_rune_board(owner, &hero.kit.runeboard);
        // A seat whose label names no race plays the race of the nearest race monument (the
        // free game's player builds where he claims).
        let race = if let Some(forced) = spec.races.get(n).copied().flatten() {
            force_home_race(&mut world, seat.cell, at, forced);
            forced
        } else if sf_ui::freegame::race_of_label(seat.label).is_some() {
            seat.race
        } else {
            world
                .rts
                .monuments
                .values()
                .filter(|m| sector_near(&world, m.cell) == world.grid.sector(at))
                .filter_map(|m| {
                    m.race()
                        .map(|r| (sf_game::buildings::engine_distance(m.cell, seat.cell), r))
                })
                .min()
                .map_or(seat.race, |(_, r)| r)
        };
        let setup = SeatSetup {
            owner,
            race,
            home: seat.cell,
            difficulty: *difficulty,
            control_avatar: true,
        };
        // The lobby shows every seat of the map: the others are where enemies may start.
        let others: Vec<Cell> = seats
            .iter()
            .filter(|s| s.cell != seat.cell)
            .map(|s| s.cell)
            .collect();
        skirmish.add_seat(&world, setup.clone(), others);
        setups.push(setup);
    }
    skirmish.start(&mut world);
    Ok((world, skirmish, setups))
}

/// A forced race (the harness only, r68): the race monument nearest the seat in its walk sector
/// becomes that race's monument (the engine's kinds, `objects::monument_race`), so the seat can
/// claim and build it - the trolls have no multiplayer seat of their own.
fn force_home_race(world: &mut World, seat: Cell, at: Cell, race: u8) {
    let Some(kind) =
        (0x303u16..=0x308).find(|k| sf_game::rts::objects::monument_race(*k) == Some(race))
    else {
        return;
    };
    let sector = world.grid.sector(at);
    let nearest = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| m.race().is_some())
        .filter(|(_, m)| sector_near(world, m.cell) == sector)
        .map(|(id, m)| (sf_game::buildings::engine_distance(m.cell, seat), *id))
        .min()
        .map(|(_, id)| id);
    if let Some(m) = nearest.and_then(|id| world.rts.monuments.get_mut(&id)) {
        m.kind = kind;
    }
}

/// The walk sector by a cell (a monument blocks its own cell).
fn sector_near(world: &World, cell: Cell) -> u16 {
    sf_game::spells::spiral()
        .iter()
        .take(81)
        .filter_map(|(dx, dy)| {
            let x = u16::try_from(i32::from(cell.x) + i32::from(*dx)).ok()?;
            let y = u16::try_from(i32::from(cell.y) + i32::from(*dy)).ok()?;
            Some(Cell::new(x, y))
        })
        .find(|c| world.grid.passable(*c))
        .map_or(0, |c| world.grid.sector(c))
}

/// Where a seat's gatherers work (r68, the owner's "workers cluster at far resources"): for every
/// worker of `owner` bound to a deposit (a tree, stone or ore it walks to or works), the distance
/// from its anchor - its hut, or the home monument for a plain gatherer - to that deposit; and how
/// many workers share their deposit with another worker of the seat.
pub fn worker_spread(world: &World, owner: u16, home: Cell) -> Value {
    let anchor_home = world
        .rts
        .monuments
        .values()
        .filter(|m| m.owner == owner)
        .map(|m| m.cell)
        .min_by_key(|c| (sf_game::buildings::engine_distance(*c, home), c.x, c.y))
        .unwrap_or(home);
    let mut rows: Vec<(u16, u16, bool)> = Vec::new();
    let mut trees: Vec<u16> = Vec::new();
    for (i, f) in world.figures() {
        if f.is_free() || f.owner != owner || f.has_flag(sf_game::figure::figure_flags::DEAD) {
            continue;
        }
        // On the walk to its deposit or at work (a carrier's stored target is stale).
        let Some(chain) = sf_game::rts::workers::Chain::of_job(f.job.id)
            .filter(|c| f.job.id == c.walk || f.job.id == c.work)
        else {
            continue;
        };
        let Some(target) = world.rts.workers.get(&i).map(|d| d.target) else {
            continue;
        };
        let Some(obj) = world.rts.objects.resources.get(&target) else {
            continue;
        };
        let hut = world.rts.records.get(&f.building).map(|r| r.cell);
        let anchor = hut.unwrap_or(anchor_home);
        let d = sf_game::buildings::engine_distance(anchor, obj.cell);
        rows.push((target, d, hut.is_some()));
        if chain.resource == sf_game::rts::Resource::Tree {
            trees.push(d);
        }
    }
    let shared = rows
        .iter()
        .filter(|(t, _, _)| rows.iter().filter(|(u, _, _)| u == t).count() > 1)
        .count();
    let mean = |hut: Option<bool>| -> Value {
        let ds: Vec<u32> = rows
            .iter()
            .filter(|(_, _, h)| hut.is_none_or(|x| x == *h))
            .map(|(_, d, _)| u32::from(*d))
            .collect();
        if ds.is_empty() {
            Value::Null
        } else {
            json!((ds.iter().sum::<u32>() as f64 / ds.len() as f64 * 10.0).round() / 10.0)
        }
    };
    json!({
        "bound": rows.len(),
        "shared": shared,
        "mean": mean(None),
        "mean_hut": mean(Some(true)),
        "mean_plain": mean(Some(false)),
        "max": rows.iter().map(|(_, d, _)| *d).max(),
        "mean_tree": if trees.is_empty() {
            Value::Null
        } else {
            json!(
                (f64::from(trees.iter().map(|d| u32::from(*d)).sum::<u32>())
                    / trees.len() as f64
                    * 10.0)
                    .round()
                    / 10.0
            )
        },
    })
}

fn standing_json(s: &sf_ai::referee::Standing) -> Value {
    json!({
        "owner": s.owner, "avatar": s.avatar_alive, "workers": s.workers,
        "soldiers": s.soldiers, "heroes": s.heroes, "buildings": s.buildings, "sites": s.sites,
        "monuments": s.monuments, "bindstones": s.bindstones, "army": s.army_strength,
        "stock": s.stock, "defeated": s.defeated, "score": s.score(),
    })
}

/// Play one match and report it.
pub fn play_match(kit: &Kit, spec: &MatchSpec) -> R<Value> {
    let (mut world, mut skirmish, setups) = build_match(kit, spec)?;
    let mut timeline = Vec::new();
    let mut deaths: std::collections::BTreeMap<u16, (u32, u32)> = Default::default();
    let mut alive_before: std::collections::BTreeMap<u16, u16> = Default::default();
    let mut winner: Option<u16> = None;
    let mut defeated_at: std::collections::BTreeMap<u16, u64> = Default::default();
    for _ in 0..spec.ticks {
        skirmish.before_tick(&mut world);
        world.step(&mut GridPlanner);
        // Deaths per owner: (worker or soldier, avatar).
        if world.tick % 10 == 0 {
            let now: std::collections::BTreeMap<u16, u16> = world
                .figures()
                .filter(|(_, f)| {
                    !f.is_free() && f.owner != 0 && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
                .map(|(i, f)| (i, f.owner))
                .collect();
            for (i, owner) in &alive_before {
                if !now.contains_key(i) || now.get(i) != Some(owner) {
                    deaths.entry(*owner).or_default().0 += 1;
                }
            }
            alive_before = now;
        }
        if world.tick % 600 == 0 {
            let row: Vec<Value> = setups
                .iter()
                .map(|s| {
                    let mut v = standing_json(&sf_ai::referee::standing(&world, s.owner, s.race));
                    if let Some(o) = v.as_object_mut() {
                        o.insert("gatherers".into(), worker_spread(&world, s.owner, s.home));
                    }
                    v
                })
                .collect();
            timeline.push(json!({"tick": world.tick, "seats": row}));
        }
        for s in &setups {
            if !defeated_at.contains_key(&s.owner) && sf_ai::referee::defeated(&world, s.owner) {
                defeated_at.insert(s.owner, world.tick);
            }
        }
        let standing: Vec<u16> = setups
            .iter()
            .map(|s| s.owner)
            .filter(|o| !defeated_at.contains_key(o))
            .collect();
        if standing.len() <= 1 && setups.len() > 1 {
            winner = standing.first().copied();
            break;
        }
    }
    let finals: Vec<sf_ai::referee::Standing> = setups
        .iter()
        .map(|s| sf_ai::referee::standing(&world, s.owner, s.race))
        .collect();
    let by_score = finals
        .iter()
        .filter(|s| !s.defeated)
        .max_by_key(|s| (s.score(), std::cmp::Reverse(s.owner)))
        .map(|s| s.owner);
    let decided = winner.is_some();
    let winner = winner.or(by_score);
    let seats: Vec<Value> = setups
        .iter()
        .zip(&finals)
        .map(|(setup, f)| {
            let seat = skirmish.seat(setup.owner);
            let notes: Vec<Value> = seat
                .map(|s| {
                    let n = &s.brain.notes;
                    let keep = if spec.log { n.len() } else { 40.min(n.len()) };
                    n.iter()
                        .take(keep)
                        .map(|(t, s)| json!(format!("{t}: {s}")))
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "owner": setup.owner, "race": setup.race, "difficulty": setup.difficulty.name(),
                "home": [setup.home.x, setup.home.y],
                "final": standing_json(f),
                "gatherers": worker_spread(&world, setup.owner, setup.home),
                "losses": deaths.get(&setup.owner).map_or(0, |d| d.0),
                "defeated_at": defeated_at.get(&setup.owner),
                "steps": seat.map(|s| s.stats.steps), "commands": seat.map(|s| s.stats.commands),
                "refused": seat.map(|s| s.stats.refused), "over_budget": seat.map(|s| s.stats.over_budget),
                "by_kind": seat.map(|s| json!(s.stats.by_kind)),
                "waves": seat.map(|s| s.brain.waves),
                "notes": notes,
            })
        })
        .collect();
    let win_diff = winner
        .and_then(|w| setups.iter().find(|s| s.owner == w))
        .map(|s| s.difficulty.name());
    let summary = format!(
        "winner {} ({}) {} at tick {} ({}:{:02} game time); {}",
        winner.map_or("none".to_string(), |w| w.to_string()),
        win_diff.unwrap_or("-"),
        if decided { "by defeat" } else { "on score" },
        world.tick,
        world.tick / 600,
        (world.tick / 10) % 60,
        finals
            .iter()
            .zip(&setups)
            .map(|(f, s)| format!(
                "{}#{} b{} s{} w{} m{} {}",
                s.difficulty.name(),
                s.owner,
                f.buildings,
                f.soldiers,
                f.workers,
                f.monuments + f.bindstones,
                if f.defeated {
                    "out"
                } else if f.avatar_alive {
                    "hero"
                } else {
                    "no-hero"
                }
            ))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(json!({
        "seed": spec.seed,
        "summary": summary,
        "winner": winner,
        "winner_difficulty": win_diff,
        "decided": decided,
        "ticks": world.tick,
        "seats": seats,
        "timeline": timeline,
    }))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// The install and corpus, or `None` (the corpus tests skip without them).
    fn kit() -> Option<Kit> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from)?;
        let corpus = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)?;
        Kit::load(&install, &corpus).ok()
    }

    #[test]
    fn computer_seats_claim_and_build_and_a_seed_replays_its_match() {
        let Some(kit) = kit() else {
            eprintln!("skipped: no SPELLFORCE_INSTALL / SPELLFORCE_CORPUS");
            return;
        };
        let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
        let spec = |seed| MatchSpec {
            map: install.join("map/lan/The_Pit.map"),
            difficulties: vec![Difficulty::Hard, Difficulty::Medium],
            places: None,
            races: Vec::new(),
            seed,
            ticks: 4000,
            log: false,
            knowledge: sf_ai::Knowledge::default(),
        };
        let a = play_match(&kit, &spec(3)).unwrap();
        let b = play_match(&kit, &spec(3)).unwrap();
        assert_eq!(a["summary"], b["summary"], "a seed replays its match");
        assert_eq!(a["timeline"], b["timeline"]);
        for seat in a["seats"].as_array().unwrap() {
            let f = &seat["final"];
            assert!(f["monuments"].as_u64().unwrap() >= 1, "claimed: {f}");
            assert!(f["workers"].as_u64().unwrap() > 12, "queued workers: {f}");
            assert!(
                f["buildings"].as_u64().unwrap() + f["sites"].as_u64().unwrap() >= 1,
                "built: {f}"
            );
        }
    }
}
