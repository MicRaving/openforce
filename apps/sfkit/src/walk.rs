// SPDX-License-Identifier: GPL-3.0-or-later
//! `campaign.walk`: the headless campaign walker (`sf-walk`, `docs/spec/CAMPAIGN-WALK.md`).
//!
//! The walker itself lives in the `sf-walk` crate, shared with the game app (which drives the
//! same planner and player in its own window, H15). This module is the command wrapper: it reads
//! the parameters, runs the walk and writes the report.

use std::path::PathBuf;

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};

use crate::commands::Context;

pub mod encode;

pub use sf_walk::{
    walk, walk_honest, walk_platform, walk_with, Assists, CampaignSpec, Catalogs, MapEnd,
    StartConfig, StepConfig,
};

fn fail(kind: ErrorKind, message: impl Into<String>) -> Error {
    Error::new(kind).context(message.into())
}

/// Assists: `{heal, teleport, smite, object_talk}`, each OFF unless named true (the honest
/// walk's default, CAMPAIGN-WALK-02: an assist is a finding, so it is never on by accident).
fn assists_param(params: &Value) -> Assists {
    let on = |k: &str| {
        params
            .get("assists")
            .and_then(|a| a.get(k))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    Assists {
        heal: on("heal"),
        teleport: on("teleport"),
        smite: on("smite"),
        object_talk: on("object_talk"),
    }
}

/// Whether the run is the honest player (H15): the default. Every assist off, the avatar played
/// through the player's real commands plus an `sf-ai` seat. `mode: "assisted"` (or naming an
/// assist, or `honest: false`) asks for the assisted walk instead; `params.honest` is kept for
/// callers that set it.
fn honest_param(params: &Value) -> bool {
    match params.get("mode").and_then(Value::as_str) {
        Some("assisted") => return false,
        Some("honest") => return true,
        _ => {}
    }
    if assists_param(params).enabled().is_empty() {
        params
            .get("honest")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    } else {
        params
            .get("honest")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

fn path_param(params: &Value, key: &str, env: &str) -> Option<PathBuf> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| crate::commands::env_path(env))
}

/// `campaign.walk {platform, ticks?, maps?, flags?, honest?, install?, corpus?, out?}`: walk from a
/// new game on `platform`, then through the portals, `maps` maps at most, `ticks` ticks per map;
/// `flags` are global flag names set true at the start ([`walk_with`]); `honest` (H15) plays the
/// avatar through the player's real commands with every assist off ([`walk_honest`]).
pub fn run(ctx: &Context, params: &Value) -> R<Value> {
    let platform = params
        .get("platform")
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
        .ok_or_else(|| {
            fail(
                ErrorKind::Schema,
                "campaign.walk needs `platform` (table 2052)",
            )
        })?;
    let ticks = params
        .get("ticks")
        .and_then(Value::as_u64)
        .unwrap_or(30_000);
    let maps = params.get("maps").and_then(Value::as_u64).unwrap_or(1);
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
    let cat = Catalogs::load(&install, &corpus)?;
    let flags: Vec<String> = params
        .get("flags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let report = if honest_param(params) {
        walk_honest(&cat, platform, ticks, maps, &flags)?
    } else {
        walk_with(&cat, platform, ticks, maps, assists_param(params), &flags)?
    };
    if let Some(out) = params.get("out").and_then(Value::as_str) {
        let dir = crate::commands::run_dir_for(ctx, params, &format!("walk-{platform}"))?;
        let text = serde_json::to_string_pretty(&report)
            .map_err(|e| fail(ErrorKind::Internal, e.to_string()))?;
        dir.write(out, text.as_bytes())?;
    }
    Ok(report)
}

/// The three campaigns of the shipped game: the start platform and the platform ids that belong
/// to it (table 2052: the Order of Dawn's maps below 100, Breath of Winter's 101..115 and Shadow
/// of the Phoenix's 200..213).
const CAMPAIGNS: [(&str, u32, u32, u32); 3] = [
    ("The Order of Dawn", 63, 1, 78),
    ("Breath of Winter", 101, 101, 115),
    ("Shadow of the Phoenix", 201, 200, 213),
];

/// `campaign.sweep {ticks?, out?, honest?, mode?, assists?}`: every platform of the three
/// campaigns, in chain order, each from the state the platform before it left (the entry-state
/// assist, counted), and the per-platform reports. Honest by default; an assist named turns the
/// assisted walk on. `platforms` narrows the sweep to those platform ids.
pub fn run_sweep(ctx: &Context, params: &Value) -> R<Value> {
    let ticks = params.get("ticks").and_then(Value::as_u64).unwrap_or(6_000);
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail(ErrorKind::Schema, "no install (SPELLFORCE_INSTALL)"))?;
    let corpus = path_param(params, "corpus", "SPELLFORCE_CORPUS")
        .ok_or_else(|| fail(ErrorKind::Schema, "no corpus (SPELLFORCE_CORPUS)"))?;
    for (what, root) in [("install", &install), ("corpus", &corpus)] {
        if !root.is_dir() {
            return Ok(json!({
                "status": "skipped",
                "reason": format!("the {what} {} is not present", root.display()),
            }));
        }
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): a sweep with nothing named
    // walks every platform of the three campaigns (48 maps, minutes each) - the work itself. The
    // answer names what narrows a sweep, before the catalogues are loaded.
    if ["platforms", "campaigns", "ticks"]
        .iter()
        .all(|key| params.get(*key).is_none_or(Value::is_null))
    {
        return Err(fail(
            ErrorKind::Schema,
            "campaign.sweep: name the sweep (platforms, campaigns, ticks) - a parameterless call \
             would walk all 48 campaign platforms",
        ));
    }
    let cat = Catalogs::load(&install, &corpus)?;
    let flags: Vec<String> = params
        .get("flags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let only: Vec<u32> = params
        .get("platforms")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_u64)
                .filter_map(|p| u32::try_from(p).ok())
                .collect()
        })
        .unwrap_or_default();
    let honest = honest_param(params);
    let expected_level = params
        .get("expected_level")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let assists = if honest {
        Assists::default()
    } else {
        assists_param(params)
    };
    let mut campaigns: Vec<CampaignSpec> = CAMPAIGNS
        .iter()
        .filter(|(_, start, _, _)| {
            params
                .get("campaigns")
                .and_then(Value::as_array)
                .is_none_or(|a| {
                    a.iter()
                        .filter_map(Value::as_u64)
                        .any(|p| p == u64::from(*start))
                })
        })
        .map(|(name, start, first, last)| CampaignSpec {
            name,
            start: *start,
            first: *first,
            last: *last,
        })
        .collect();
    if !only.is_empty() {
        // A narrowed sweep keeps one campaign per requested platform: its own chain order from
        // that platform, so each row stands alone.
        campaigns = only
            .iter()
            .map(|p| CampaignSpec {
                name: "one platform",
                start: *p,
                first: *p,
                last: *p,
            })
            .collect();
    }
    let report = sf_walk::sweep(
        &cat,
        &campaigns,
        ticks,
        assists,
        honest,
        &flags,
        expected_level,
    )?;
    if let Some(out) = params.get("out").and_then(Value::as_str) {
        let dir = crate::commands::run_dir_for(ctx, params, "walk-sweep")?;
        let text = serde_json::to_string_pretty(&report)
            .map_err(|e| fail(ErrorKind::Internal, e.to_string()))?;
        dir.write(out, text.as_bytes())?;
    }
    Ok(report)
}

/// `campaign.inspect {platform, ticks?, npc?, flag?, chest?}`: the world and script state a
/// platform starts with (after `ticks`), for classifying a stall: the placed figures and their
/// flags, the map objects' script ids, the buildings, the chests' rolled items, the player's
/// inventory, the transitions that set a flag, and the machines of one NPC. Read-only; no walk.
pub fn run_inspect(_ctx: &Context, params: &Value) -> R<Value> {
    let platform = params
        .get("platform")
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
        .ok_or_else(|| fail(ErrorKind::Schema, "campaign.inspect needs `platform`"))?;
    let ticks = params.get("ticks").and_then(Value::as_u64).unwrap_or(0);
    let npc = params
        .get("npc")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let flag = params.get("flag").and_then(Value::as_str);
    let chest = params
        .get("chest")
        .and_then(Value::as_u64)
        .and_then(|c| u16::try_from(c).ok());
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail(ErrorKind::Schema, "no install (SPELLFORCE_INSTALL)"))?;
    let corpus = path_param(params, "corpus", "SPELLFORCE_CORPUS")
        .ok_or_else(|| fail(ErrorKind::Schema, "no corpus (SPELLFORCE_CORPUS)"))?;
    let cat = Catalogs::load(&install, &corpus)?;
    let map = cat.map_of(platform).ok_or_else(|| {
        fail(
            ErrorKind::Io,
            format!("platform {platform} has no map file"),
        )
    })?;
    let (mut world, doc) = cat.build_world(&map)?;
    let avatar = cat.place_new_avatar(&mut world, &doc)?;
    let chests = sf_walk::plan::chests_of(&doc, world.loot.catalog.as_ref());
    let mut run = sf_walk::MapRun::start(
        &cat,
        map,
        world,
        avatar,
        None,
        StartConfig {
            assists: Assists::default(),
            chests: chests.clone(),
            honest: false,
        },
    )?;
    for _ in 0..ticks {
        run.tick();
    }
    let w = &run.world;
    let figures: Vec<Value> = w
        .figures()
        .filter(|(_, f)| npc.is_none_or(|n| f.npc_id == n))
        .map(|(slot, f)| {
            json!({
                "slot": slot,
                "npc": f.npc_id,
                "unit": f.unit_id,
                "level": f.level,
                "owner": f.owner,
                "task": f.job.task,
                "flags": format!("{:#x}", f.flags),
                "cell": [f.cell.x, f.cell.y],
                "dead": f.has_flag(sf_game::figure::figure_flags::DEAD),
                "dialog": f.has_flag(sf_game::figure::figure_flags::HAS_DIALOG),
            })
        })
        .collect();
    let objects: Vec<Value> = w
        .map_objects
        .iter()
        .filter(|o| npc.is_none_or(|n| o.script_id == n))
        .map(|o| {
            json!({
                "id": o.id,
                "script_id": o.script_id,
                "kind": o.kind,
                "cell": [o.cell.x, o.cell.y],
                "talk": w.talk_object(o.id).is_some(),
            })
        })
        .collect();
    let buildings: Vec<Value> = w
        .buildings
        .iter()
        .map(|(i, b)| {
            json!({
                "index": i,
                "owner": b.owner,
                "kind": b.kind,
                "cell": [b.cell.x, b.cell.y],
            })
        })
        .collect();
    let chests_json: Vec<Value> = chests
        .iter()
        .filter(|c| chest.is_none_or(|h| h == c.handle))
        .map(|c| {
            json!({
                "handle": c.handle,
                "object": c.object,
                "cell": [c.cell.x, c.cell.y],
                "items": w.loot.chest_items(c.handle),
            })
        })
        .collect();
    let inventory: Vec<Value> = w
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .map(|bag| {
            bag.entries
                .iter()
                .map(|e| json!({"slot": e.slot, "item": e.item, "count": e.count}))
                .collect()
        })
        .unwrap_or_default();
    let model = run.api.model();
    let mut setters = Vec::new();
    let mut waiters = Vec::new();
    if let Some(name) = flag {
        for machine in &model.machines {
            for sid in &machine.states {
                let Some(state) = model.states.get(*sid) else {
                    continue;
                };
                for tid in &state.transitions {
                    let Some(t) = model.transitions.get(*tid) else {
                        continue;
                    };
                    let sets: Vec<String> = t
                        .actions
                        .iter()
                        .filter_map(|a| model.node(*a))
                        .filter(|n| n.class == "CGdsDbVariableSet")
                        .filter(|n| n.arg(0).text().is_some_and(|v| v.contains(name)))
                        .map(|n| {
                            format!(
                                "{}={}",
                                n.arg(0).text().unwrap_or(""),
                                n.arg(2).num().unwrap_or(0.0)
                            )
                        })
                        .collect();
                    if !sets.is_empty() {
                        setters.push(json!({
                            "machine": machine.name,
                            "state": state.name,
                            "current": machine.current == Some(*sid),
                            "transition": t.name,
                            "sets": sets,
                        }));
                    }
                    let waits: Vec<String> = t
                        .conditions
                        .iter()
                        .filter_map(|c| model.node(*c))
                        .filter(|n| {
                            n.class == "CGdsDbVariable"
                                && n.arg(0).text().is_some_and(|v| v.contains(name))
                        })
                        .map(|n| {
                            format!(
                                "{}({}, IsEqual={}, cache={:?})",
                                n.arg(0).text().unwrap_or(""),
                                n.arg(2).num().unwrap_or(0.0),
                                n.arg(3).num().unwrap_or(0.0),
                                n.cache
                            )
                        })
                        .collect();
                    if !waits.is_empty() {
                        waiters.push(json!({
                            "machine": machine.name,
                            "state": state.name,
                            "current": machine.current == Some(*sid),
                            "transition": t.name,
                            "waits": waits,
                        }));
                    }
                }
            }
        }
    }
    let machines: Vec<Value> = model
        .machines
        .iter()
        .filter(|m| npc.is_none_or(|n| m.name == format!("_NPC_{n}")))
        .map(|m| {
            let current = m.current.and_then(|s| model.states.get(s));
            let transitions: Vec<String> = current
                .into_iter()
                .flat_map(|s| s.transitions.iter())
                .filter_map(|t| model.transitions.get(*t))
                .filter(|t| !t.removed)
                .map(|t| t.name.clone())
                .collect();
            json!({
                "machine": m.name,
                "npc": m.npc_id,
                "state": current.map(|s| s.name.clone()),
                "transitions": transitions,
            })
        })
        .collect();
    Ok(json!({
        "platform": platform,
        "title": cat.campaign.map_title(platform),
        "ticks": ticks,
        "avatar": w.figure(avatar).map(|f| json!({"cell": [f.cell.x, f.cell.y], "level": f.level})),
        "hero_xp": w.xp.hero(sf_game::avatar::HERO_OWNER).map(|p| json!({
            "level": p.level,
            "xp": p.xp,
            "stat_points": p.stat_points,
            "ability_points": p.ability_points,
        })),
        "script_xp": run.api.experience(),
        "figures": figures,
        "objects": objects,
        "buildings": buildings,
        "chests": chests_json,
        "inventory": inventory,
        "flag_setters": setters,
        "flag_waiters": waiters,
        "machines": machines,
        "errors": run.api.errors(),
    }))
}
