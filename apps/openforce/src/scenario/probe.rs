// SPDX-License-Identifier: GPL-3.0-or-later
//! What a scenario can read and aim at: the state snapshot behind `expect` / `wait_until`, the
//! resolution of a target to a window pixel, and the fixtures (`setup`).
//!
//! Everything here only **reads** the shell (the fixtures are the one exception, and are named
//! as such in the log). Aiming uses the game's own projection (`screen_of`, `screen_of_cell`)
//! and the UI's own rectangle tables, so a click lands where the player's pointer would.

// The snapshot is built from `serde_json::Value`s this module made as objects: `value["key"] = ..`
// inserts into an object and cannot panic (`docs/PLAN.md` B.4: game crates may relax this lint).
#![allow(clippy::indexing_slicing)]

use super::script::{Cmp, Cond, Setup, Target, Who};
use crate::ingame::CellFace;
use crate::play::{Game, SelectedObject};
use crate::shell::Shell;
use serde_json::{json, Value};
use sf_game::figure::figure_flags;
use sf_game::{AvatarChoice, Cell, StarterKit};
use std::collections::BTreeSet;

/// The figures `let` has named.
pub type Vars = std::collections::BTreeMap<String, u16>;

const CANVAS: (f32, f32) = (sf_ui::CANVAS_WIDTH as f32, sf_ui::CANVAS_HEIGHT as f32);

/// The centre of a canvas rectangle, as a window pixel.
fn canvas_area_centre(area: (i32, i32, u32, u32), viewport: (u32, u32)) -> (f32, f32) {
    let cx = area.0 as f32 + area.2 as f32 / 2.0;
    let cy = area.1 as f32 + area.3 as f32 / 2.0;
    canvas_to_window((cx, cy), viewport)
}

pub fn canvas_to_window(at: (f32, f32), viewport: (u32, u32)) -> (f32, f32) {
    (
        at.0 * viewport.0 as f32 / CANVAS.0,
        at.1 * viewport.1 as f32 / CANVAS.1,
    )
}

/// The stagger's words (SPELL-01-35): per kind of damage the rolls, the throws and the throws the
/// formula expects, and what the thrown figures were doing.
fn stagger_probe(log: &sf_game::handlers::StaggerLog) -> Value {
    let kind = |c: &sf_game::handlers::StaggerCount| json!({"rolls": c.rolls, "thrown": c.thrown, "expected": (c.expected + 50) / 101});
    let [blade, arrow, spell, lasting] = &log.by_damage;
    json!({
        "blade": kind(blade),
        "arrow": kind(arrow),
        "spell": kind(spell),
        "lasting": kind(lasting),
        "aims": log.aims,
        "casts": log.casts,
        "others": log.others,
    })
}

fn cell_json(c: Cell) -> Value {
    json!([c.x, c.y])
}

/// The name of a strategy activity (AI-01-05..-10) for the scenario probe.
fn activity_name(activity: &sf_game::ai::Activity) -> &'static str {
    match activity {
        sf_game::ai::Activity::None => "None",
        sf_game::ai::Activity::Idle { .. } => "Idle",
        sf_game::ai::Activity::Stroll { .. } => "Stroll",
        sf_game::ai::Activity::Attack { .. } => "Attack",
        sf_game::ai::Activity::Scout(_) => "Scout",
        sf_game::ai::Activity::Goto { .. } => "Goto",
        sf_game::ai::Activity::Lookout(_) => "Lookout",
    }
}

/// A map object as the scenario sees it (`object.X.Y`): its table row, and whether the cells
/// around it can be walked. The scripts' `ChangeObject` (a gate opening or closing) shows here
/// and in `route`.
fn object_json(world: &sf_game::World, cell: Cell) -> Value {
    let Some(o) = world.map_objects.at(cell) else {
        return json!({"exists": false});
    };
    let flags = world.grid.flags(cell);
    json!({
        "exists": true,
        "id": o.id,
        "kind": o.kind,
        "angle": o.angle,
        "script": o.script_id,
        // The anchor's own bits: a closed gate's rotation point is a blocked cell.
        "blocked": flags & sf_game::map::cell_flags::BLOCKED != 0,
        "passable": world.grid.passable(cell),
        "sector": world.grid.sector(cell),
        // The ground's height there (the scene's units), for a `view` camera of the object.
        "ground": f32::from(world.grid.height(cell)) * sf_render::std_camera::HEIGHT_UNIT,
    })
}

/// Why a standing figure's drawn centre picks no body (the step fails either way, TST-14; only
/// the words differ). `cap` is how far the pick's ray travels at that pixel, `distance` where it
/// meets the figure's drawn mesh uncapped, `limit` the pick's own reach: a body past a cap
/// shorter than that reach stands behind the terrain the frame draws in front of it
/// (INPUT-01-36b), which is a fixture's mistake and no disagreement of hit volume and body.
fn centre_miss(slot: u16, cap: f32, distance: Option<f32>, limit: f32) -> String {
    let head = format!("figure {slot} is not what a click at its drawn centre picks:");
    match distance {
        Some(at) if at > cap && cap < limit => format!(
            "{head} the terrain stands in front of it (the pick stops at {cap:.2} m, the body is \
             at {at:.2} m; INPUT-01-36b)"
        ),
        Some(at) if at > cap => format!(
            "{head} it is beyond the pick's reach of {limit:.0} m (the body is at {at:.2} m)"
        ),
        _ => format!(
            "{head} the pick meets no body there (the hit volume and the drawn body disagree)"
        ),
    }
}

/// Where a click on the figure lands.
///
/// A **standing** figure is clicked where it is drawn: the body's own centre
/// ([`Game::screen_of`]). A centre that names **no body at all** fails the step - a hit volume
/// that no longer covers the drawn body has to fail a scenario, not be papered over by a
/// neighbouring pixel (INPUT-01-36; the hole the old 40-px spiral hid, TST-14). Where the ray
/// through the centre meets nothing of the drawn mesh, the centre is the air inside the body's
/// box, no part of it: the pixel asked is then the drawn surface's own next to it
/// ([`Game::body_surface_point`], INPUT-01-36c), and it fails the same way. A centre covered
/// by a **nearer body** (a formation's front row over the row behind it) is no defect: the click
/// takes the nearer body, as the rule says, so the harness aims at the part of the figure's posed
/// body the screen shows.
///
/// A **corpse** is the exception: its bind-pose centre can be a pixel in the air above the lying
/// body, so the harness tries the drawn body's screen rectangle (lowest part first - a body
/// falling through its die movie keeps its feet) and then a 4-px spiral out to 40 px; the pixel it
/// finds is one a player can click.
fn aim_at_figure(game: &Game, slot: u16, viewport: (u32, u32)) -> Result<(f32, f32), String> {
    let picks = |at: (f32, f32)| {
        !game.pixel_over_ui(at, viewport) && game.pick_names_figure(at, viewport, slot)
    };
    let centre = game
        .screen_of(slot, viewport)
        .ok_or_else(|| format!("figure {slot} is behind the camera (no screen position)"))?;
    if picks(centre) {
        return Ok(centre);
    }
    let corpse = game
        .figure(slot)
        .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD));
    if !corpse && !game.pixel_over_ui(centre, viewport) && !game.picks_a_body(centre, viewport) {
        let (cap, distance) = game.pick_reach(slot, centre, viewport);
        // The ray misses the drawn body altogether: the middle of its box is in the air. The body
        // itself is asked then, at its surface next to that middle.
        let surface = match distance {
            None => game.body_surface_point(slot, viewport),
            Some(_) => None,
        };
        let Some(at) = surface else {
            return Err(centre_miss(slot, cap, distance, game.pick_limit()));
        };
        if picks(at) {
            return Ok(at);
        }
        if !game.pixel_over_ui(at, viewport) && !game.picks_a_body(at, viewport) {
            let (cap, distance) = game.pick_reach(slot, at, viewport);
            return Err(centre_miss(slot, cap, distance, game.pick_limit()));
        }
    }
    let (w, h) = (viewport.0 as f32, viewport.1 as f32);
    // The drawn body's own screen rectangle first (a lying corpse): a grid inside it, nearest
    // the centre first.
    if let Some((x0, y0, x1, y1)) = game.figure_body_rect(slot, viewport) {
        let mut points: Vec<(f32, f32)> = Vec::new();
        let mut y = y0.max(0.0);
        while y <= y1.min(h) {
            let mut x = x0.max(0.0);
            while x <= x1.min(w) {
                points.push((x, y));
                x += 4.0;
            }
            y += 4.0;
        }
        // The lowest part of the drawn body first, nearest its middle column: a body that is
        // still settling (a corpse falling through its die movie) keeps its feet where they
        // are while the upper body swings, so a click at the feet keeps picking it frame by
        // frame.
        let foot = (centre.0.clamp(x0, x1), y1);
        points.sort_by(|a, b| {
            let da = (a.0 - foot.0).hypot(a.1 - foot.1);
            let db = (b.0 - foot.0).hypot(b.1 - foot.1);
            da.total_cmp(&db)
        });
        if let Some(at) = points.into_iter().find(|at| picks(*at)) {
            return Ok(at);
        }
    }
    if !corpse {
        return Err(format!(
            "figure {slot} has no clickable pixel on its drawn body (another body covers every \
             part of it)"
        ));
    }
    for ring in 1..=10u16 {
        let r = f32::from(ring) * 4.0;
        for step in 0..16u16 {
            let a = f32::from(step) * std::f32::consts::TAU / 16.0;
            let at = (centre.0 + a.cos() * r, centre.1 + a.sin() * r);
            if at.0 < 0.0 || at.1 < 0.0 || at.0 >= w || at.1 >= h {
                continue;
            }
            if picks(at) {
                return Ok(at);
            }
        }
    }
    Err(format!(
        "corpse {slot} has no clickable pixel near its drawn body"
    ))
}

/// A 4-px grid over the figure's drawn body, asking the game's own pick at each pixel
/// (`pickmap.N`): the drawn centre and what the pick names there, the posed mesh's window
/// rectangle, and how many of the sampled pixels name this figure and how many name any body at
/// all, with the bounds of the ones that name it. The hit volume against the drawn bounds, so a
/// scenario can say whether a player's click on the visible body would take it - the body's
/// centre alone says nothing about the rest of the drawn pixels (TST-14 asks only about the
/// centre).
fn pickmap_json(game: &Game, slot: u16, viewport: (u32, u32)) -> Value {
    let centre = game.screen_of(slot, viewport);
    let body = game.figure_body_rect(slot, viewport);
    let (cap, reach) = centre.map_or((0.0, None), |at| game.pick_reach(slot, at, viewport));
    let (w, h) = (viewport.0 as f32, viewport.1 as f32);
    let mut samples = 0u32;
    let mut self_hits = 0u32;
    let mut any_hits = 0u32;
    let mut self_rect: Option<(f32, f32, f32, f32)> = None;
    if let Some((x0, y0, x1, y1)) = body {
        let mut y = y0.max(0.0);
        while y <= y1.min(h) {
            let mut x = x0.max(0.0);
            while x <= x1.min(w) {
                samples += 1;
                let at = (x, y);
                if game.picks_a_body(at, viewport) {
                    any_hits += 1;
                }
                if game.pick_names_figure(at, viewport, slot) {
                    self_hits += 1;
                    self_rect = Some(self_rect.map_or((x, y, x, y), |(a, b, c, d)| {
                        (a.min(x), b.min(y), c.max(x), d.max(y))
                    }));
                }
                x += 4.0;
            }
            y += 4.0;
        }
    }
    json!({
        "slot": slot,
        "screen": centre.map(|(x, y)| json!([x, y])),
        "centre": centre.and_then(|at| game.pick_name(at, viewport)),
        "ui": centre.is_some_and(|at| game.pixel_over_ui(at, viewport)),
        "body": body.map(|(x0, y0, x1, y1)| json!([x0, y0, x1, y1])),
        "step": 4,
        "samples": samples,
        "self_hits": self_hits,
        "any_hits": any_hits,
        // The pick's reach at the drawn centre and where the ray meets this figure's drawn mesh
        // (`cap` shorter than `distance`: the terrain the frame draws stands in front of it).
        "cap": (cap * 100.0).round() / 100.0,
        "distance": reach.map(|d| (d * 100.0).round() / 100.0),
        // Where the pixels that name this figure lie: its hit volume as the drawn pixels see it.
        "self": self_rect.map(|(x0, y0, x1, y1)| json!([x0, y0, x1, y1])),
    })
}

/// The effect clock's observation for [`effect_clock_back_max`] (TST-07): 0 = nothing seen yet.
static FX_CLOCK_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FX_CLOCK_PLATFORM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FX_CLOCK_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FX_CLOCK_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FX_CLOCK_BACK_MAX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Start the effect clock's observation afresh (`setup clock_watch`): a scenario that has passed
/// a known hand-over (the cloak's freeze hands the effects back from its own clock to the sim
/// tick, measured by `render.effects.clock_back_max`) watches the stretch after it for a rewind
/// a player could see.
pub fn reset_effect_clock_watch() {
    FX_CLOCK_SEEN.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// The effect clock's largest backward step the probe has seen, in ticks (TST-07). Statics keep
/// the last observation across reads (a scenario's `watch` reads every tick); a change of platform
/// or a tick that went backwards (a load) restarts the measurement, because the new map's or the
/// reloaded world's clock is another clock and its first frame is no hand-over of ours.
fn effect_clock_back_max(world: &sf_game::World, tick: u64) -> f64 {
    use std::sync::atomic::Ordering;
    let clock = crate::effects_view::last_frame_clock();
    let restart = FX_CLOCK_SEEN.load(Ordering::Relaxed) == 0
        || FX_CLOCK_PLATFORM.load(Ordering::Relaxed) != world.platform
        || tick < FX_CLOCK_TICK.load(Ordering::Relaxed);
    if restart {
        FX_CLOCK_SEEN.store(1, Ordering::Relaxed);
        FX_CLOCK_PLATFORM.store(world.platform, Ordering::Relaxed);
        FX_CLOCK_TICK.store(tick, Ordering::Relaxed);
        FX_CLOCK_LAST.store(clock.to_bits(), Ordering::Relaxed);
        FX_CLOCK_BACK_MAX.store(0, Ordering::Relaxed);
        return 0.0;
    }
    let last = f64::from_bits(FX_CLOCK_LAST.load(Ordering::Relaxed));
    if clock < last {
        let back = last - clock;
        if back > f64::from_bits(FX_CLOCK_BACK_MAX.load(Ordering::Relaxed)) {
            FX_CLOCK_BACK_MAX.store(back.to_bits(), Ordering::Relaxed);
        }
    }
    FX_CLOCK_LAST.store(clock.to_bits(), Ordering::Relaxed);
    FX_CLOCK_TICK.store(tick, Ordering::Relaxed);
    f64::from_bits(FX_CLOCK_BACK_MAX.load(Ordering::Relaxed))
}

/// `army.len()` when every figure of `army` stands within 3 cells of `rally`, else 0.
fn mustered(army: &[(u16, Cell)], rally: Option<Cell>) -> usize {
    let gathered = rally.is_some_and(|r| {
        army.iter()
            .all(|(_, c)| sf_game::buildings::engine_distance(*c, r) <= 3)
    });
    if gathered {
        army.len()
    } else {
        0
    }
}

fn figure_json(game: &Game, slot: u16) -> Value {
    let world = game.world_ref();
    let Some(f) = world.figure(slot).filter(|f| !f.is_free()) else {
        return json!({"exists": false});
    };
    let hero_cell = world.figure(game.hero()).map(|h| h.cell);
    // Where and how the frame drew it (FIG-JOB-T7): the facing in degrees from +x (0..360),
    // its distance from the nearest of the eight step directions, and the point in cells.
    let motion = game.motion_of(slot);
    let heading = motion.map(|m| m.heading().to_degrees().rem_euclid(360.0));
    let off45 = heading.map(|h| {
        let r = h.rem_euclid(45.0);
        r.min(45.0 - r)
    });
    let drawn = motion.map(|m| game.drawn_point(slot, m.position()));
    // The model the scene dressed the figure with, so a scenario names the exact file a bare
    // `sql_item` stem resolved to (RTS-01-07, round 26).
    let live = game.live_scene();
    let body_mesh = live
        .figures
        .iter()
        .find(|l| l.index == slot)
        .and_then(|l| l.model)
        .and_then(|m| live.models.get(m))
        .map(|m| m.name.clone());
    json!({
        "exists": true,
        // The figure's own slot, so a scenario ties a probe row to it without the literal
        // (`expect render.effects.loot.0.slot == @figure.$m.slot`).
        "slot": slot,
        "npc": f.npc_id,
        "heading": heading,
        "off45": off45,
        "drawn": drawn,
        "on_blocked": world.grid.flags(f.cell) & sf_game::map::cell_flags::BLOCKED != 0,
        // The engine's no-way flag: set when a walk plan failed, cleared on the next job.
        "no_way": f.has_flag(figure_flags::NO_WAY_TO_TARGET),
        "waiting": f.has_flag(figure_flags::WALK_JOB_WAIT),
        "swapping": f.has_flag(figure_flags::IS_SWAPPING),
        // The close-up walk is steering around an obstacle (ours, third_person_walk).
        "evading": slot == game.hero() && game.walk_evading(),
        "owner": f.owner,
        "unit": f.unit_id,
        "cell": cell_json(f.cell),
        "level": f.level,
        "armor": f.stats.armor.max(),
        "life": f.stats.life.current(),
        "life_max": f.stats.life.max(),
        "dead": f.has_flag(figure_flags::DEAD),
        // Inside a monument, in no cell: a production, or the avatar in its bindstone.
        "waiting": f.has_flag(figure_flags::RESERVED_ONLY),
        "has_loot": f.has_flag(figure_flags::HAS_LOOT),
        // Whether the hero's player may loot the figure now (no enemy near, LOOT-01).
        "loot_ok": crate::looting::check(world, game.hero(), slot).is_ok(),
        "worker": world.is_worker(slot),
        "role": world.worker_role(slot),
        "building": f.building,
        "body": f.equipment.get(sf_game::rts::workers::BODY_SLOT).copied().unwrap_or(0),
        // The owner's body-mesh variant and the player record's clan byte it comes from
        // (RTS-01-133/139): 0 `_cold`, 1 `_warm`, 2 `_warm2`, 3 `_cold2`.
        "colour": world.body_colour(f.owner),
        "team": world.player_clan_byte(f.owner),
        // The model the figure is drawn with (its body mesh, plus the head for a hero).
        "body_mesh": body_mesh,
        // The tools in the figure's hands (equipment slots 1 and 3, 0x006FD783): the item ids.
        "hand": f.equipment.get(1).copied().unwrap_or(0),
        "ranged": f.equipment.get(3).copied().unwrap_or(0),
        "job": f.job.id.0,
        // The action the job record runs (0x006B30A0): 10000 the right-hand blow, 0x2711 the
        // left-hand blow, 0x2712 the shot; figure flag 0x4000000 is the left-next hand bit.
        "action_type": f.job.action_type,
        "left_next": f.has_flag(figure_flags::HIT_LEFT_HAND_NEXT),
        // The current job's flags word (job record +4; SFSF `CGdFigureJobFlags`: 0x20 RUN, 0x40
        // WAR, 0x80 CHECK_BATTLE). The WAR bit draws the war idle (`idlewar`, 0x007DB5F0),
        // lights21.
        "job_flags": f.job.flags,
        // The figure kind of the current job record (record +523 + 2, 0x006C4DD0): 10 = the
        // avatar, 9 = a rune hero, 11 = a unit-table figure (FIG-STAT-T5). The sim marks the
        // avatar with it at creation.
        "kind": f.job.task,
        // The manual attack or cast order in force (COMBAT-01-14): what the battle check resumes
        // while the ordered chain runs. Null once the idle that ends the chain cleared it — the
        // round-35 "the last attack/spell repeats forever" check.
        "manual": f.manual.map(|m| json!({"target": m.target, "action": m.action, "sub": m.sub})),
        // The lines of the spells the figure carries (SPELL-01-08's figure list): the auras'
        // proof in the spells_r62 scenario.
        "spell_lines": world
            .handlers
            .spell_table
            .on_figure(slot)
            .iter()
            .filter_map(|i| world.handlers.spell_table.get(*i).map(|s| s.line))
            .collect::<Vec<u16>>(),
        // The pending order and the Shift queue behind the current one (INPUT-01-21): the job
        // ids, oldest first, so a scenario sees FIFO order and the clear on a fresh click.
        "next_job": f.next_job.id.0,
        // The current job's target (0 none, 1 figure, 2 building, 3 object): a scenario proves
        // a named figure got the order on a named building by `job == 141` plus this record
        // (INPUT-01-04: next.job = 141, target kind 2).
        "job_target": {
            "kind": f.job.target.kind,
            "index": f.job.target.index,
            "x": f.job.target.x,
            "y": f.job.target.y,
        },
        // The cell the walking job walks to (`job record +30`), so a scenario sees the order's
        // own cell next to where the figure then stands (PATH-01-07, FIG-JOB-07).
        "walk_to": [f.job.walk_to.0, f.job.walk_to.1],
        "pathing_mode": f.job.pathing_mode,
        "queued": f.order_queue.len(),
        "queued_jobs": f.order_queue.iter().map(|r| r.id.0).collect::<Vec<_>>(),
        // The engine's activity (0x006FE704 refuses some of them as spell targets).
        "activity": f.activity,
        // The good the figure carries home (`+421`, RTS-01-12).
        "good": f.good,
        "distance": hero_cell.map(|h| crate::looting::octile(h, f.cell)),
        "selected": game.selection().contains(&slot),
        // The fade of the figure in the last drawn frame and the effects it carries of its own
        // (EFFECT-02-14): the alpha its attachments, worn effects and talk mark take - the same
        // value its node fades by - and how many of those instances drew. Null when that frame
        // neither faded the figure nor drew an effect of its own on it. `aura` names the
        // `Aura2`/`Aura2Titan` floor ring's test-effect row (2013, 2016, 2017) and the scale it
        // is drawn at (0.45, 0.9).
        "fade": crate::effects_view::figure_fx(slot).map(|f| f.alpha),
        "fx": crate::effects_view::figure_fx(slot).map(|f| json!({
            "own": f.own,
            "drawn": f.drawn,
            "aura": f.aura.map(|a| json!({
                "row": a.row,
                "scale": (f64::from(a.scale) * 1000.0).round() / 1000.0,
            })),
        })),
        // The drawn pose: the clip, whether a crossfade is running, the eased heading.
        "clip": game.pose_of(slot).map(|p| format!("{:?}", p.0)),
        "clip_time": game.pose_time(slot),
        // Which variant of the clip (a second death, a talk gesture) and the figure's own size and
        // shade (FIG-JOB-60, RENDER-06-VAR; 0 with the variety of figures off).
        "clip_variant": game.pose_variant(slot),
        "look": game.look_of(slot).map(|(bits, grow)| json!({
            "bits": bits,
            "grow": (f64::from(grow) * 10000.0).round() / 10000.0,
        })),
        // Whether the clip's library plays it looped (RACE-01-39): the elf's sawmill `Work(5)` is
        // looped, the human's stretched; a scenario tells the two races apart by it.
        "clip_loops": game.pose_clip_looped(slot),
        // The ground one walk cycle spans for this figure's library, in cells (FIG-JOB-T8):
        // 1.3 cells for the human walk, 0.7 for a skeleton's, and so on. Null unless a walk
        // clip is playing.
        "walk_cycle": game.pose_walk_cycle(slot),
        "animset": game.pose_animset(slot),
        "blending": game.pose_of(slot).is_some_and(|p| p.1),
        "yaw": game.pose_of(slot).and_then(|p| p.2),
        // The corpse's rest pose (FIG-JOB-14): the seeded fall bearing and roll (1/1024 turn),
        // the slide (1/1024 cell), how far the settle has got (percent) and whether it rests.
        "rest_fall": f.corpse.map(|c| c.fall),
        "rest_roll": f.corpse.map(|c| c.roll),
        "rest_yaw": f.corpse.map(|c| c.yaw),
        "rest_slide": f.corpse.map(|c| c.slide),
        "rest_settle": f.corpse.map(|c| u32::from(c.settle(world.tick)) * 100 / 1024),
        "resting": f.corpse.is_some_and(|c| c.settled(world.tick)),
    })
}

/// The detail portrait's frame (round 25, portrait25b; UI-01-241): the figure and
/// the clip its picture was posed in, the model-unit rows the engine's fixed window shows, and the
/// rows the figure's ink occupies in the picture (row 0 is its top edge) with the top's share of
/// the height. The camera reads no bone (0x00A33120), so a swinging figure's ink moves down inside
/// an unchanged frame.
fn portrait_json(ui: Option<&super::super::ingame::GameUi>) -> Value {
    let round3 = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let Some(ui) = ui else {
        return json!({"figure": null, "clip": null, "shown": null, "ink": null,
                      "ink_share": null, "height": null});
    };
    let frame = ui.detail_frame();
    json!({
        "figure": ui.detail_clip().map(|(s, _)| s),
        "clip": ui.detail_clip().map(|(_, c)| format!("{c:?}")),
        "shown": frame
            .as_ref()
            .and_then(|f| f.shown)
            .map(|(b, t)| [round3(b), round3(t)]),
        "ink": frame.as_ref().map(|f| [f.ink.0, f.ink.1]),
        "ink_share": frame.as_ref().map(|f| round3(f.top_share())),
        "height": frame.as_ref().map(|f| f.height),
    })
}

/// The settings as `{Section: {Key: value}}`.
fn settings_json(s: &sf_ui::Settings) -> Value {
    let mut root = serde_json::Map::new();
    for spec in &sf_ui::options::SPECS {
        let section = root
            .entry(spec.section.to_string())
            .or_insert_with(|| json!({}));
        section[spec.key] = json!(s.value(spec));
    }
    // The window size the resolution index stands for (the file keeps it as plain numbers too).
    let (w, h) = s.window_size();
    root["Graphic"]["WindowWidth"] = json!(w);
    root["Graphic"]["WindowHeight"] = json!(h);
    // The key bindings (INPUT-02-KEYS), by action name: the text values in the file.
    let mut keys = serde_json::Map::new();
    for info in sf_ui::ACTIONS {
        if let Some(text) = s.get_str("Keys", info.name) {
            keys.insert(info.name.to_string(), json!(text));
        }
    }
    root.insert("Keys".to_string(), Value::Object(keys));
    // The mods' stored options (MOD-OPT-01): `"<id>.<key>=<value>;"` pairs, from the file's text.
    let stored: Vec<String> = s
        .to_text()
        .lines()
        .filter_map(|l| l.strip_prefix("Mods."))
        .map(|l| l.replace(' ', ""))
        .collect();
    root.insert("mods_stored".to_string(), json!(stored.join(";")));
    Value::Object(root)
}

/// The figures the last frame's scene holds, the body mesh each one resolved to, and the owner
/// colour variant that picked it (RTS-01-133/139; the probe's `render.effects.bodies`). A
/// scenario reads the four owner teams side by side and asserts the exact stem and variant per
/// player number.
fn bodies_json(game: &Game, world: &sf_game::World) -> Value {
    let live = game.live_scene();
    let rows: Vec<Value> = live
        .figures
        .iter()
        .filter_map(|f| {
            let model = f.model.and_then(|m| live.models.get(m))?;
            let figure = world.figure(f.index);
            Some(json!({
                "slot": f.index,
                "unit": figure.map_or(0, |g| g.unit_id),
                "npc": figure.map_or(0, |g| g.npc_id),
                "owner": figure.map_or(0, |g| g.owner),
                "team": figure.map_or(u8::MAX, |g| world.player_clan_byte(g.owner)),
                "colour": figure.map_or(0, |g| world.body_colour(g.owner)),
                "mesh": model.name.clone(),
            }))
        })
        .collect();
    // Each body mesh once with how many figures drew it, so a scenario can assert one exact
    // stem per owner rather than a suffix class.
    let mut names = serde_json::Map::new();
    for row in &rows {
        if let Some(mesh) = row["mesh"].as_str() {
            let n = names.get(mesh).and_then(Value::as_u64).unwrap_or(0) + 1;
            names.insert(mesh.to_string(), json!(n));
        }
    }
    json!({
        "names": Value::Object(names),
        "list": rows,
    })
}

/// The water node's submeshes and the shading each material carries (the probe's
/// `render.water.submeshes`): 1 the sea, 2 a lake's first pass, 3 its second pass, 0 not water.
/// A submesh whose material is missing reads `body` -1 and `material` past the list's length.
fn water_submeshes(shell: &Shell) -> Value {
    use sf_render::scene::{Shading, WaterBody};
    let Some(game) = shell.game() else {
        return Value::Null;
    };
    let scene = &game.live_scene().scene;
    let mut out = Vec::new();
    for node in scene.nodes.iter().filter(|n| n.label == "water") {
        let Some(mesh) = scene.meshes.get(node.mesh) else {
            continue;
        };
        for (s, sm) in mesh.submeshes.iter().enumerate() {
            let body = scene.materials.get(sm.material).map(|m| match m.shading {
                Shading::Water(WaterBody::Sea) => 1,
                Shading::Water(WaterBody::Lake) => 2,
                Shading::Water(WaterBody::LakeSecond) => 3,
                _ => 0,
            });
            out.push(json!({
                "s": s,
                "material": sm.material,
                "indices": sm.index_count,
                "body": body.unwrap_or(-1),
            }));
        }
    }
    json!({"materials": scene.materials.len(), "list": out})
}

/// The textures the last scene build holds, per class (lane hdload30): the files, the largest
/// side each class reached, and the pieces of the environment's own art with their sizes.
fn texture_classes_json() -> Value {
    let note = sf_render::live::texture_classes();
    let classes: Vec<Value> = note
        .classes
        .iter()
        .map(|c| {
            json!({
                "class": c.class,
                "files": c.files,
                "max_side": c.max_side,
            })
        })
        .collect();
    json!({
        "classes": classes,
        "environment": note.environment,
        "from_hd": note.from_hd,
        "normal_mapped": note.normal_mapped,
    })
}

/// What the live terrain is drawn from (MAP-01-22): the two ground arrays as the
/// renderer holds them, and per layer the files of its two stages with side and form.
fn ground_json() -> Value {
    let arrays: serde_json::Map<String, Value> = sf_render::gpu::ground_arrays()
        .into_iter()
        .map(|a| {
            let shape = json!({
                "layers": a.layers, "slices": a.slices, "side": a.side, "mips": a.mips,
                "form": a.form, "mib": a.bytes as f64 / 1_048_576.0,
            });
            (a.stage.to_string(), shape)
        })
        .collect();
    let files: Vec<Value> = sf_render::live::ground_files()
        .into_iter()
        .map(|f| json!({"ground": f.ground, "base": f.base, "second": f.detail}))
        .collect();
    json!({"arrays": arrays, "files": files, "light": ground_light_json()})
}

/// What lights the ground (RENDER-01-75): the frame's light and, for flat open
/// ground at its angle, the factor each light multiplies the encoded texture by; the display
/// gamma is the engine's 1.0 and ours applies none.
fn ground_light_json() -> Value {
    use sf_render::lighting::{flat_ground_factor, ground_match_scale, LightingMode};
    let Some(l) = sf_render::gpu::ground_light_state() else {
        return Value::Null;
    };
    json!({
        "mode": format!("{:?}", l.mode), "angle": l.angle,
        "map_sun": l.map_sun, "map_sky": l.map_sky, "ratio": l.ratio,
        "brightness": l.brightness, "ambient": l.ambient, "directed": l.directed,
        "cap": l.cap, "tone": l.tone,
        "flat_original": flat_ground_factor(l.angle, LightingMode::Original),
        "flat_modern": flat_ground_factor(l.angle, LightingMode::Modern),
        "match_scale": ground_match_scale(l.angle),
    })
}

/// The PNG count and the newest file's age in seconds of the screenshot folder.
fn screenshots_json(dir: Option<std::path::PathBuf>) -> Value {
    let ages: Vec<u64> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .filter_map(|e| e.metadata().ok()?.modified().ok()?.elapsed().ok())
        .map(|d| d.as_secs())
        .collect();
    json!({"count": ages.len(), "newest_age_s": ages.iter().min()})
}

/// The avatar's probe tree alone (the `hero.*` paths): a `watch` of hero values every tick must
/// not build the whole world snapshot (`root_json`), which made avatarjump20's watch steps 170
/// of its 186 s (flaky29/avatarjump-scn).
fn hero_tree(shell: &Shell, viewport: (u32, u32)) -> Option<Value> {
    let game = shell.game()?;
    let world = game.world_ref();
    let hero = game.hero();
    let mut tree = figure_json(game, hero);
    tree["slot"] = json!(hero);
    // The name the HUD, the dialog speaker and the save window show for the avatar.
    tree["name"] = json!(game.ui().map(|u| u.hero_name()).unwrap_or(""));
    // Where the hero's feet are on the window (for reading the captures).
    tree["screen"] = json!(game.screen_of(hero, viewport).map(|(x, y)| [x, y]));
    tree["mana"] = json!(world.figure(hero).map_or(0, |f| f.stats.mana.current()));
    // How far the drawn hero is from the line its close-up walk was ordered along (cells, -1
    // when no guided walk is under way): the walk follows the camera when this is 0.
    tree["off_line"] = json!(game.walk_off_line().unwrap_or(-1.0));
    // The cell the frame's walk line aims at (CAM-01-14): the timeline's leg aim, null when no
    // guided walk is under way.
    tree["walk_goal"] = json!(game.walk_goal().map(|c| [c.x, c.y]));
    // The line the frame draws the hero on (origin, direction, goal) and whether the game still
    // holds one; `drawn_step` is the drawn body's step since the previous tick (cells), with
    // `drawn_step_max` and `drawn_jumps` over the whole run: the close-up walk's jump probe.
    tree["walk_line"] = json!(game
        .walk_line()
        .map(|(origin, dir, goal)| json!({"origin": origin, "dir": dir, "goal": goal})));
    tree["walk_line_stored"] = json!(game.walk_line_stored());
    let steps = game.hero_steps();
    tree["drawn_step"] = json!(steps.step);
    tree["drawn_step_max"] = json!(steps.max);
    tree["drawn_jumps"] = json!(steps.jumps);
    // How far off its motion curve the avatar is drawn: about 0 after a walk that ended by
    // itself; a released walk stands with what it had.
    tree["pull"] = json!(game.hero_pull());
    tree["mana_max"] = json!(world.figure(hero).map_or(0, |f| f.stats.mana.max()));
    tree["level"] = json!(world.figure(hero).map_or(0, |f| f.level));
    // The hero's experience total (the respawn penalty's subject, CAMPAIGN-01-16).
    tree["xp"] = json!(world
        .figure(hero)
        .and_then(|f| world.xp.hero(f.owner))
        .map(|p| p.xp));
    tree["copper"] = json!(world.figure(hero).map_or(0, |f| world.loot.copper(f.owner)));
    tree["set_bonus"] = json!(world.figure(hero).map_or(0, |f| f.set_bonus));
    tree["charisma"] = json!(world
        .figure(hero)
        .map_or(0, |f| f.stats.get(sf_game::AttributeId::Charisma).base));
    // The quickstart's stats (Intelligence and Wisdom, 15 each) and the ability slots
    // `[school, spec, level]` of the hero's hero record (Black Magic is school 7, Death spec 1).
    tree["intelligence"] = json!(world
        .figure(hero)
        .map_or(0, |f| f.stats.get(sf_game::AttributeId::Intelligence).base));
    tree["wisdom"] = json!(world
        .figure(hero)
        .map_or(0, |f| f.stats.get(sf_game::AttributeId::Wisdom).base));
    tree["abilities"] = json!(world
        .figure(hero)
        .and_then(|f| world.xp.abilities(f.owner))
        .map(|slots| {
            slots
                .iter()
                .filter(|s| s[0] != 0)
                .map(|s| json!([s[0], s[1], s[2]]))
                .collect::<Vec<_>>()
        }));
    Some(tree)
}

fn root_json(shell: &Shell, frame: u64, viewport: (u32, u32)) -> Value {
    let mut root = json!({
        "phase": shell.phase().name(),
        "frame": frame,
        "viewport": [viewport.0, viewport.1],
    });
    // The updater's pending marker as the game shows it (owner 2026-11-28): the tag and the
    // menu banner's line (`setup pending_update TAG` fills it).
    root["update"] = json!({
        "tag": shell.pending_tag().unwrap_or_default(),
        "banner": shell.pending_banner().unwrap_or_default(),
    });
    // The save-failed message of a session's end, shown over the menu until a click
    // (PLAY-01-12): empty when there is none.
    root["menu_notice"] = json!(shell.menu_notice_text().unwrap_or_default());
    // The debug screenshot chords' folder (`screenshots` next to the run's settings file): how many
    // PNGs it holds and how old the newest is (a reused run folder keeps older ones).
    root["screenshots"] = screenshots_json(shell.screenshot_dir());
    // The free-game lobby's choices (UI-01-66): the drop-downs and the table the Start button
    // would hand over.
    root["lobby"] = match shell.free_game_panel() {
        Some(p) => json!({
            "stage": p.is_stage(),
            // The ready-made hero picked for the free game (UI-01-327: no hero-choice page).
            "hero_template": p.template().unwrap_or_default(),
            "map": p.maps().get(p.selected()).map_or("", |m| m.stem.as_str()),
            "maps": p.map_count(),
            "difficulty": p.difficulty(),
            "levels": (0..p.slots().len()).map(|i| p.seat_level(i)).collect::<Vec<_>>(),
            "open": format!("{:?}", p.open_combo()),
            "human_seat": p.human_seat(),
            "slots": p.slots().iter().map(|k| format!("{k:?}")).collect::<Vec<_>>(),
            // The Race column (FACTION-02-4): whether it shows and each seat's race.
            "races_offered": p.races_offered(),
            "races": (0..p.slots().len()).map(|i| p.seat_race(i)).collect::<Vec<_>>(),
        }),
        None => Value::Null,
    };
    // The options dialog and the settings: in the menu and in the game.
    root["settings"] = settings_json(shell.settings());
    // The running cutscene movie (video-r50): how many pictures it has put on screen. A first
    // play converts the AV1 + Opus pair before the first picture, so a scenario waits for this.
    // `av_*` is the picture-to-audio offset of the pacing (video21: the drift probe, in ms); it
    // stays readable after the movie ended.
    let av = shell.video_av_offset();
    let audio = shell.video_audio_probe().map_or(
        Value::Null,
        |(state, ms)| json!({ "state": state, "ms": ms }),
    );
    root["video"] = match (shell.video_shown(), av) {
        (Some(shown), Some((mean, mean_abs, max_abs, samples))) => json!({
            "shown": shown,
            "av_offset_ms": mean,
            "av_mean_abs_ms": mean_abs,
            "av_max_abs_ms": max_abs,
            "av_samples": samples,
            "audio": audio,
        }),
        (None, Some((mean, mean_abs, max_abs, samples))) => json!({
            "shown": Value::Null,
            "av_offset_ms": mean,
            "av_mean_abs_ms": mean_abs,
            "av_max_abs_ms": max_abs,
            "av_samples": samples,
        }),
        _ => Value::Null,
    };
    root["custom"] = shell.custom_probe().unwrap_or(Value::Null);
    root["statistics"] = shell.statistics_probe();
    // The creation screen's hint bar `<>HintExtPreLoad` (UI-01-21): the extended tooltip of the
    // control under the pointer, empty while nothing is hovered or the screen is not up.
    root["creator"] = json!({ "hint": shell.creator_hint() });
    // The same for every menu page and the options window, with the text's chunk-2059 ids.
    let (hint, hint_ids) = shell.hint_probe();
    root["hint"] = json!({ "text": hint, "ids": hint_ids });
    root["variant"] = shell.variant_probe();
    root["settings_file"] = shell
        .settings_on_disk()
        .map_or(Value::Null, |s| settings_json(&s));
    let (mismatches, verifying) = crate::ingame::hud_mismatch_pixels();
    let repaints = crate::ingame::repaint_stats();
    root["hud"] = json!({
        "mismatches": mismatches,
        "verify": verifying,
        // What the HUD's repaints did so far (item 9, hudreg19): idle play must not repaint zones
        // on every frame.
        "repaints": {
            "frames": repaints.frames,
            "full": repaints.full,
            "unchanged": repaints.unchanged,
            "partial": repaints.partial,
            "minimap_zone": repaints.minimap_zone,
            "minimap_bases": repaints.minimap_bases,
            "zones": repaints.zones,
        },
        // The last pointer sweep (`setup hud_sweep`): null before one ran.
        "sweep": match crate::ingame::last_sweep() {
            Some((mismatches, frames, hovers)) => json!({
                "mismatches": mismatches,
                "frames": frames,
                "quest_hovers": hovers,
            }),
            None => Value::Null,
        },
    });
    root["options"] = match shell.options_window() {
        Some(w) => json!({
            "open": true,
            "page": w.page(),
            "mode": w.mode(),
            "open_row": w.open_row(),
            "confirming": w.confirming(),
            "restart_note": w.restart_note(),
            // The active mods that count under the values now in the settings file (MOD-OPT-01):
            // a switch a player set on the Mods tab makes its mod count at once.
            "mods_counted": shell.mods_counted_ids(),
            // Model quality asks for a figure detail the converted figures do not have (O5-42).
            "figure_note": sf_ui::options_levels::figure_conversion_pending(w.working()),
            "value": settings_json(w.working()),
            // The Controls page's own state (INPUT-02-KEYS).
            "rebinding": w.rebinding(),
            "keys": w.keys().dump(),
            // The Mods tab's sections, scroll and tooltip (ours, MOD-OPT-01).
            "mods_scroll": w.mods_probe().0,
            "mods_sections": w.mods_probe().1,
            "mods_folded": w.mods_probe().2,
            "tip": w.hover_tip().is_some(),
        }),
        None => json!({"open": false}),
    };
    // The mounted mod sources, one per id (`sf_mod::Inventory` merged the mods folder with the
    // list): a scenario asserts a mod is mounted exactly once and from which source (the folder
    // wins over a package of the same id).
    let sources = shell.mod_sources_probe();
    let mut mounted: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (id, _, _) in &sources {
        *mounted.entry(id.clone()).or_default() += 1;
    }
    root["mods"] = json!({
        "sources": sources
            .iter()
            .map(|(id, path, package)| json!({ "id": id, "path": path, "package": package }))
            .collect::<Vec<_>>(),
        "mounted": mounted,
        // The Mods tab's own sections: one per mounted mod, with its heading and options.
        "sections": shell
            .mod_entries()
            .iter()
            .map(|entry| json!({
                "id": entry.id,
                "name": entry.name,
                "version": entry.version,
                "options": entry.options.iter().map(|o| o.label.clone()).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    });
    // The menu screens' worst event and frame time, ms (J6's click-latency check): the boot
    // warm-up frames are excluded (the shell only starts counting once it is over).
    root["frame"] = json!({"recent_max_ms": shell.recent_frame_max_ms(), "recent_event_max_ms": shell.recent_event_max_ms()});
    // The drag sweep's counters (kb-r63c item 2): the presses its drag steps sent and the
    // presses the character window took. Equal numbers mean no press was lost on the way in.
    root["input"] = json!({
        "drag_presses_sent": super::driver::drag_presses_sent(),
        "charwin_presses": crate::ingame::charwin_presses(),
    });
    let (menu_event_ms, menu_frame_ms) = shell.menu_click_max();
    root["menu"] = json!({
        // The game's cursor is on this menu screen's frame (UI-01-301).
        "cursor": shell.menu_cursor_shown(),
        "max_event_ms": menu_event_ms,
        "max_frame_ms": menu_frame_ms,
        // J6's structural check: a menu screen built on the window thread (0 for a click series
        // once the warmer has run).
        "window_builds": shell.menu_window_builds(),
        // Whether the boot warm-up (the worker's screens and save rows) has finished (J6): the
        // scenario waits for this instead of a fixed number of seconds under load.
        "warm": shell.menu_warm_done(),
        // The latest mouse release: the phase it led to and the ms to enter it and to draw its
        // first frame (menuperf-r59), and the longest frame in the 1.5 s after it.
        "click_phase": shell.click_probe().entered.as_ref().map(|e| e.0.clone()),
        "click_enter_ms": shell.click_probe().entered.as_ref().map(|e| e.1),
        "click_visible_ms": shell.click_probe().visible,
        "click_max_frame_ms": shell.click_probe().max_frame_ms,
    });
    // The between-maps overlay (CAMPAIGN-01-06): whether it is up, the destination it names and
    // the bar's percentage.
    let bar = shell.travel_bar();
    root["loading"] = json!({
        "travel": bar.is_some(),
        "map": bar.map(|(map, _)| map),
        "progress": bar.map(|(_, progress)| progress),
        // The mod's loading-screen mesh for the map this load builds (DOC-05, SFSF's
        // `sfsf/screens.json`), e.g. `ui_mainmenu_bg_loading_sf1addon02.msb`; `null` when no mod
        // names this map and the slot's campaign picture stands.
        "backdrop": shell.mod_loading_screen(),
    });
    // The cloaked map change (CAMPAIGN-01-20 draft): the leg the cloak is in (`""` when the
    // cloak of that run is off), and whether the frame the shell presented last came from the
    // running game - the freeze's close-up or the morph's pull back out - not the plain
    // loading screen (the no-flash rule, round 63).
    root["cloak"] = json!(shell.cloak_probe());
    root["cloak_game_frame"] = json!(shell.presented_game_frame());
    root["cloak_flash_frames"] = json!(shell.cloak_flash_frames());
    // The load phases of the last build, ms: the review's phase table (`print load_phases`).
    root["load_phases"] = serde_json::Value::Array(
        shell
            .load_phases()
            .into_iter()
            .map(|(name, ms)| json!({"name": name, "ms": ms}))
            .collect(),
    );
    // The last cloaked map change's wall cost, ms: the pan's and the whole presented
    // transition's (`print cloak_cost`; the load's own rows are `load_phases`).
    let (pan_ms, total_ms) = shell.cloak_cost();
    root["cloak_cost"] = json!({"pan_ms": pan_ms, "total_ms": total_ms});
    // The cues the shell played (the scenario log prints them) and the files it could not find.
    let played = shell.sounds_played();
    let from = played.len().saturating_sub(32);
    let sources = shell.sound_sources();
    let sources_from = sources.len().saturating_sub(32);
    root["sound"] = json!({
        "played": played.get(from..).unwrap_or(&[]),
        "sources": sources.get(sources_from..).unwrap_or(&[]),
        "opus_loads": sources.iter().filter(|s| s.ends_with(":opus")).count(),
        "mp3_loads": sources.iter().filter(|s| s.ends_with(":mp3")).count(),
        "steps": shell.steps_played(),
        // How often each footstep cue was asked for (SOUND-01-47): `of_step_normal_snow` ...
        "step_cues": shell.step_cues(),
        "missing": shell.sound_notes(),
        "voice_cap": shell.sound_voice_cap(),
        "flat_voice_cap": shell.sound_flat_voice_cap(),
        "speaker_type": shell.sound_output_layout().map(|s| s.label()),
        // The two voice pools and the 3-D play gate (`SOUND-01-30`, `SOUND-01-31`): how many
        // voices each pool holds, and what the gate and the pools did - a play past a cue's own
        // `FallOffMax` is not started (`gate_far`), a farther play of a sound already sounding is
        // dropped (`suppressed`), a 3-D pool that is full ends its oldest entry (`stolen_3d`) and
        // a 2-D pool that is full drops the play (`dropped_2d`).
        "pool": {
            "voices_3d": shell.sound_pool_counts().map(|(world, _)| world),
            "voices_2d": shell.sound_pool_counts().map(|(_, flat)| flat),
            "steals_3d": shell.sound_voice_stats().map(|s| s.stolen_world),
            "gate_far": shell.sound_voice_stats().map(|s| s.inaudible),
            "suppressed": shell.sound_voice_stats().map(|s| s.suppressed),
            "dropped_2d": shell.sound_voice_stats().map(|s| s.dropped_flat),
            "refused": shell.sound_voice_stats().map(|s| s.refused),
        },
        // The stream record's volume chain (`SOUND-01-29`): the four factors and the audible
        // product, so a scenario can read which option reached the music.
        "stream": shell.sound_stream().map(|v| json!({
            "volume": v.volume,
            "second": v.second,
            "second_target": v.second_target,
            "base": v.base,
            "global": v.global,
            "speech": v.speech,
            "gain": v.gain(),
        })),
        // The terrain category the world-ambience one-shots would use, its row count and the
        // weight table the category was picked from (SOUND-01-9): the placement, visible even
        // where no playback can be heard.
        "ambience_category": shell.sound_ambience_category(),
        "ambience_rows": shell.sound_ambience_rows(),
        "ambience_weights": shell
            .sound_ambience_weights()
            .into_iter()
            .map(|(category, weight)| json!([category, weight]))
            .collect::<Vec<_>>(),
        // The engine's one-shot nodes (`SOUND-01-26`): the blocks that roll (one per landscape),
        // how many rows they have, the category's share in percent, and every onset so far,
        // `[world tick, cue]` - the proof the LCG's probability test actually fired.
        "ambience_nodes": shell.sound_ambience_nodes(),
        "ambience_sources": shell.sound_ambience_sources(),
        "ambience_share": shell.sound_ambience_share(),
        "ambience_onsets": shell
            .sound_ambience_onsets()
            .into_iter()
            .map(|(tick, cue)| json!([tick, cue]))
            .collect::<Vec<_>>(),
        // The cues the effects' `AddSound` named (SOUND-01-16): a spell's one-shots and the
        // placed objects' loops, `[world tick, cue]`, as they started.
        "effect_onsets": shell
            .sound_effect_onsets()
            .into_iter()
            .map(|(tick, cue)| json!([tick, cue]))
            .collect::<Vec<_>>(),
        // The names alone of those cues, each once (a loop such as the burning house's
        // `object_house_burn` is asserted by name).
        "effect_cues": shell
            .sound_effect_onsets()
            .into_iter()
            .map(|(_, cue)| cue)
            .collect::<std::collections::BTreeSet<_>>(),
        // The mod voices' lines (SOUND-01-MODS), `[world tick, figure, cue]`: the proof the
        // ScoutVoices/AttackVoices triggers fired and the quiet time held.
        "voices": shell
            .sound_voice_lines()
            .into_iter()
            .map(|(tick, figure, cue)| json!([tick, figure, cue]))
            .collect::<Vec<_>>(),
        // The message ids of the lines spoken (the `a_<%04d>_...` name's id, SOUND-01-MSG):
        // `[101, 103]` for a selection and a work order, so a scenario can assert which line
        // played without pinning the take the speech player rolls.
        "voice_messages": shell
            .sound_voice_lines()
            .into_iter()
            .filter_map(|(_, _, cue)| {
                cue.split('_')
                    .nth(1)
                    .and_then(|id| id.parse::<u16>().ok())
            })
            .collect::<Vec<_>>(),
    });
    // The read audit (`OPENFORCE_READ_AUDIT`, `docs/TESTING.md`): the names the shared resolvers
    // were asked for and could not answer. A packed-install scenario asserts `reads.misses`
    // empty for the families the loose reference resolves. Zeroes when the audit is off.
    {
        let audit = sf_io::audit::snapshot(64);
        let areas: serde_json::Map<String, Value> = audit
            .areas
            .iter()
            .map(|(k, (h, m))| (k.clone(), json!({"hits": h, "misses": m})))
            .collect();
        root["reads"] = json!({
            "on": sf_io::audit::enabled(),
            "hits": audit.hits,
            "misses": audit.misses,
            "first_misses": audit.first_misses,
            "areas": areas,
            "layers": audit.layers,
        });
    }
    root["music"] = json!({
        "track": shell.music_track(),
        "fight": shell.fight_music(),
        "fight_track": shell.fight_music_track(),
        // The location region the avatar stands in (`[OpenerId, LoopId]` or null):
        // `SndSetAvatarPosition`/`SndGetLocationTrack` (SOUND-01-28). Null without a mixer.
        "region": shell.music_region(),
    });
    // The folders the save, load and import lists read (harness-r68, WP-11): the run's own save
    // root and what lies beside it. A scenario states `expect saves.machine == false`: its lists
    // read no folder of the machine's own - neither OpenForce's own save root
    // (`saves::save_root(None, None)`) nor the original's `Documents\SpellForce`, the root
    // included, by the same `same_or_inside` the delete path uses. `machine` is null when nothing
    // recorded the folders (a run that was not a scenario, or one whose lists fell back to the
    // machine's).
    root["saves"] = match crate::scenario::save_read() {
        Some((root_dir, sources)) => {
            let root_reads_machine =
                crate::scenario::reads_machine_folder(std::path::Path::new(&root_dir));
            let machine = root_reads_machine
                || sources
                    .iter()
                    .any(|s| crate::scenario::reads_machine_folder(std::path::Path::new(s)));
            json!({"root": root_dir, "sources": sources, "machine": machine})
        }
        None => json!({"root": "", "sources": [], "machine": null}),
    };
    // The save/load window, while it is up.
    root["saveload"] = match shell.save_load_window() {
        Some(w) => json!({
            "open": true,
            "count": w.entries().len(),
            "players": w.entries().iter().map(|e| e.player.to_lowercase()).collect::<std::collections::BTreeSet<_>>().len(),
            "selected": w.selected(),
            "scroll": w.scroll_top(),
            "name": w.name,
            // Whether the selected save carries its screenshot, and the popup button drawn
            // pressed (hud-r64).
            "frame": w
                .selected()
                .and_then(|i| w.entries().get(i))
                .is_some_and(|e| e.frame.is_some()),
            "pressed": w.pressed_button().map(|b| format!("{b:?}")),
            // The last save screenshot was read from the bare scene, before the HUD (r66).
            "scene_only": sf_render::thumbnail_before_ui(),
            // The question the popup's confirm box asks (r65 shell item 2); null when it is down.
            "question": w.question(),
            // The rows in list order: `[label, is_char, timestamp]` (a scenario picks its own
            // save by label; row 0 is the folder's first file, not the newest).
            "rows": w
                .entries()
                .iter()
                .map(|r| json!([r.label, r.is_char, r.timestamp]))
                .collect::<Vec<_>>(),
            // The mod-mismatch warning of the selected save (`lbHeaderModDesync`, UI-01-64):
            // empty when the save was played under this game's mods and rules.
            "warning": w
                .selected()
                .and_then(|i| w.row_warning(i))
                .map(|lines| lines.join(" | "))
                .unwrap_or_default(),
        }),
        None => json!({"open": false, "count": 0, "selected": null, "name": "", "warning": ""}),
    };
    // The tuning the running world was built with (`docs/MODS.md` 6.2): what a save of it records.
    root["tuning"] = match shell.game() {
        Some(g) => json!({
            "mods": g.world_ref().mods,
            "mods_hash": g.world_ref().mods_hash,
            "rules_hash": format!("{:016x}", g.world_ref().rules.hash()),
        }),
        None => json!({"mods": [], "mods_hash": "", "rules_hash": ""}),
    };
    // The campaign screen's heroes (menus3-r41).
    let (hero, index, count, confirming, rows, list) = shell.pregame_probe();
    root["pregame"] = json!({
        "hero": hero,
        "index": index,
        "heroes": count,
        "confirm": confirming,
        "rows": rows,
        "list": list,
        "import": shell.pregame_import_open(),
        // The panel's picked row (none until the player picks one), whether the Accept takes it,
        // and the items the 3-D figure beside the list wears.
        "import_row": shell.pregame_import_row().map(|r| r.0),
        "import_accept": shell.pregame_import_row().is_some_and(|r| r.1),
        "figure_worn": shell.shown_hero_equipment(),
        "figure_head": shell.shown_hero_look().map(|l| l.head),
        "figure_female": shell.shown_hero_look().map(|l| l.female),
    });
    // The Custom Campaigns list is open (`click button CustomCampaigns` builds it on the warmer;
    // the screen is up when this is true).
    root["custom_list"] = json!(shell.custom_screen().is_some());
    root["custom_rows"] = match shell.custom_screen() {
        Some(c) => json!(c.rows().iter().map(|r| r.name.clone()).collect::<Vec<_>>()),
        None => json!([]),
    };
    // The legacy (unconverted) entries of the list and their banner (MOD-02-55).
    root["custom_legacy"] = match shell.custom_screen() {
        Some(c) => json!(c
            .rows()
            .iter()
            .filter(|r| r.legacy)
            .map(|r| r.name.clone())
            .collect::<Vec<_>>()),
        None => json!([]),
    };
    // The selected row's detail texts (the badge is its author line, the banner its description).
    root["custom_detail"] = match shell
        .custom_screen()
        .and_then(|c| c.selected().and_then(|i| c.rows().get(i)))
    {
        Some(row) => json!({
            "name": row.name,
            // What the detail panel's author label shows: the badge for a legacy entry.
            "author": if row.legacy {
                sf_ui::own_text::tr(sf_ui::custom::NOT_CONVERTED)
            } else {
                row.author.clone()
            },
            "description": row.description,
            "legacy": row.legacy,
        }),
        None => Value::Null,
    };
    root["mods_runtime"] = shell.mods_runtime_probe();
    let Some(game) = shell.game() else {
        return root;
    };
    root["settings_game"] = game.settings_probe();
    // The sf-ai computer players (AI-02): per seat its difficulty, attacks and standing.
    root["computer"] = Value::Array(
        game.computer()
            .map(|ai| {
                ai.seats
                    .iter()
                    .map(|seat| {
                        let st = sf_ai::referee::standing(
                            game.world_ref(),
                            seat.setup.owner,
                            seat.setup.race,
                        );
                        json!({
                            "owner": seat.setup.owner,
                            "race": seat.setup.race,
                            "home": [seat.setup.home.x, seat.setup.home.y],
                            "difficulty": seat.setup.difficulty.name(),
                            // The race's AI profile as the seat holds it, with the parameters it
                            // resolved to (AI-02-40/-41): what a mod's ai/profiles.json changed.
                            "profile": json!({
                                "automatic": seat.brain.profile.is_automatic(),
                                "fingerprint": format!("{:016x}", seat.brain.profile.fingerprint()),
                                "defence": seat.brain.params.defence.name(),
                                "attack_margin": (f64::from(seat.brain.params.attack_margin) * 100.0)
                                    .round() / 100.0,
                                "first_raid_wait": seat.brain.params.first_raid_wait,
                                "home_crew": seat.brain.params.home_crew,
                                "build_order": seat.brain.profile.build_order(),
                                "army": seat
                                    .brain
                                    .profile
                                    .army
                                    .iter()
                                    .flatten()
                                    .map(|w| json!([w.unit, w.weight]))
                                    .collect::<Vec<_>>(),
                            }),
                            "waves": seat.brain.waves,
                            "guard": seat.brain.guard.len(),
                            // The figures the home guard sent (ours, AI-02-38): a review can name
                            // them and centre its camera on them.
                            "guard_figures": seat.brain.guard.clone(),
                            // The army's body as its last step saw it (the figures the guard and
                            // the mustering pick choose from), and its rally point.
                            "army": seat
                                .brain
                                .army_seen
                                .iter()
                                .map(|(f, c)| json!([f, c.x, c.y]))
                                .collect::<Vec<_>>(),
                            "rally": seat.brain.rally.map(|c| json!([c.x, c.y])),
                            // The army's size when all of it stands within 3 cells of the rally,
                            // else 0: a review that needs the army gathered waits for it.
                            "mustered": mustered(&seat.brain.army_seen, seat.brain.rally),
                            // The seat's soldiers (no workers, no avatar) whose fight is on the
                            // player's hero: the raid's answer, however it began - the home
                            // guard's order or a soldier's own battle check.
                            "on_hero": game
                                .world_ref()
                                .figures()
                                .filter(|(i, f)| {
                                    f.owner == seat.setup.owner
                                        && !f.is_free()
                                        && !game.world_ref().is_worker(*i)
                                        && Some(*i) != game.world_ref().avatar_of(seat.setup.owner)
                                        && f.job.target.kind == 1
                                        && f.job.target.index == game.hero()
                                })
                                .count(),
                            // The seat's avatar (its cell, job, `on_blocked` and `no_way`): a
                            // review can see it stand beside its rune stone and walk off.
                            "avatar": game
                                .world_ref()
                                .avatar_of(seat.setup.owner)
                                .map(|slot| figure_json(game, slot)),
                            // The seat's board: the building and unit plans its race reads
                            // (`World::building_plans`, `World::unit_plans`).
                            "plans": game
                                .world_ref()
                                .building_plans(seat.setup.owner, seat.setup.race),
                            "unit_plans": game
                                .world_ref()
                                .unit_plans(seat.setup.owner, seat.setup.race),
                            // The seat's own diagnostic notes (the last 40).
                            "notes": seat
                                .brain
                                .notes
                                .iter()
                                .rev()
                                .take(40)
                                .rev()
                                .map(|(tick, note)| json!([tick, note]))
                                .collect::<Vec<_>>(),
                            "workers": st.workers,
                            "soldiers": st.soldiers,
                            "buildings": st.buildings,
                            "monuments": st.monuments,
                            "defeated": st.defeated,
                            // The seat's live army unit ids (what kinds it has trained/fielded).
                            "units": game
                                .world_ref()
                                .figures()
                                .filter(|(_, f)| {
                                    f.owner == seat.setup.owner
                                        && f.unit_id != 0
                                        && game.world_ref().is_army_figure(f)
                                        && !f.has_flag(
                                            sf_game::figure::figure_flags::DEAD
                                                | sf_game::figure::figure_flags::RESERVED_ONLY,
                                        )
                                })
                                .map(|(_, f)| f.unit_id)
                                .collect::<Vec<u16>>(),
                            // How many different unit kinds that is.
                            "unit_kinds": game
                                .world_ref()
                                .figures()
                                .filter(|(_, f)| {
                                    f.owner == seat.setup.owner
                                        && f.unit_id != 0
                                        && game.world_ref().is_army_figure(f)
                                        && !f.has_flag(
                                            sf_game::figure::figure_flags::DEAD
                                                | sf_game::figure::figure_flags::RESERVED_ONLY,
                                        )
                                })
                                .map(|(_, f)| f.unit_id)
                                .collect::<std::collections::BTreeSet<u16>>()
                                .len(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    );
    let world = game.world_ref();
    // The campaign strategy AI's clans and their groups (AI-01-05..-10): the review scenarios
    // need to see a wave form and move, which only this state tells.
    root["ai_clans"] = Value::Array(
        world
            .ai
            .clans
            .iter()
            .map(|(id, clan)| {
                let detail = match &clan.goal.detail {
                    sf_game::ai::GoalDetail::Agressive(a) => json!({
                        "goal": "Agressive",
                        "configured": a.configured,
                        "ready": a.ready,
                        "scouts_since": a.scouts_since,
                        "last_wave": a.last_wave,
                        "min_crew": a.min_crew,
                        "attack_wait": a.attack_wait,
                        "attack_size": a.attack_size,
                    }),
                    sf_game::ai::GoalDetail::Defensive(d) => json!({
                        "goal": "Defensive",
                        "ready_since": d.ready_since,
                        "last_attack": d.last_attack,
                    }),
                    _ => Value::Null,
                };
                json!({
                    "clan": id,
                    "enemy": clan.enemy,
                    "goal": format!("{:?}", clan.goal.kind),
                    "detail": detail,
                    "home": [clan.home.cell.x, clan.home.cell.y],
                    "groups": clan
                        .goal
                        .groups
                        .values()
                        .map(|g| {
                            let formation = world.formation(g.formation);
                            json!({
                                "kind": g.kind,
                                "members": g.members.iter().copied().collect::<Vec<u16>>(),
                                "activity": activity_name(&g.activity),
                                "activity_target": match &g.activity {
                                    sf_game::ai::Activity::Attack { preset, .. } => {
                                        Some([preset.x, preset.y])
                                    }
                                    _ => None,
                                },
                                "status": g.status,
                                "result": g.result,
                                "leader": g.leader,
                                "leader_cell": world.figure(g.leader).map(|f| [f.cell.x, f.cell.y]),
                                "leader_cell_sector": world
                                    .figure(g.leader)
                                    .map(|f| world.grid.sector(f.cell)),
                                "leader_alarmed": world.figure(g.leader)
                                    .is_some_and(|f| f.ai_flags & sf_game::ai::ai_flags::ALARMED != 0),
                                "formation": g.formation,
                                "formation_leader": formation.map(|f| [f.leader.0, f.leader.1]),
                                "formation_target": formation.map(|f| [f.target.0, f.target.1]),
                            })
                        })
                        .collect::<Vec<_>>(),
                })
            })
            .collect(),
    );
    let hero = game.hero();
    let player = world.figure(hero).map_or(1, |f| f.owner);
    // Each clan's goal by its number in the scripts (`ChangeGoal{Clan, Goal}`, AI-01-15).
    root["ai_goal"] = Value::Object(
        world
            .ai
            .clans
            .iter()
            .map(|(id, clan)| (id.to_string(), json!(clan.goal.kind.number())))
            .collect(),
    );
    // The pool leader's alarm per clan (AI-01-10): the campaign wave arm's own gate, for the
    // review scenarios that wait for a camp to come awake.
    root["ai_alarm"] = Value::Object(
        world
            .ai
            .clans
            .iter()
            .map(|(id, clan)| {
                let leader = clan
                    .goal
                    .groups
                    .get(&clan.goal.pool)
                    .map_or(0, |p| p.leader);
                (
                    id.to_string(),
                    json!(world
                        .figure(leader)
                        .is_some_and(|f| f.ai_flags & sf_game::ai::ai_flags::ALARMED != 0)),
                )
            })
            .collect(),
    );
    // The influence peak's inputs for the review (AI-01-45): the avatar's block and the sectors
    // the peak's corner test compares.
    if let Some(f) = world.figure(hero) {
        let corner = Cell::new((f.cell.x >> 3) << 3, (f.cell.y >> 3) << 3);
        root["wave_debug"] = json!({
            "hero": hero,
            "hero_owner": f.owner,
            "hero_clan": f.clan,
            "hero_cell": [f.cell.x, f.cell.y],
            "hero_cell_sector": world.grid.sector(f.cell),
            "hero_block": [corner.x, corner.y],
            "hero_block_sector": world.grid.sector(corner),
            "hero_dead": f.has_flag(sf_game::figure::figure_flags::DEAD),
            "map_size": world.grid.size(),
            "player_figures": world
                .figures()
                .filter(|(_, g)| g.owner != 0)
                .map(|(slot, g)| {
                    let corner = Cell::new((g.cell.x >> 3) << 3, (g.cell.y >> 3) << 3);
                    json!([slot, g.cell.x, g.cell.y, corner.x, corner.y, world.grid.sector(corner)])
                })
                .collect::<Vec<_>>(),
            "player_clans": world.player_clans,
        });
    }
    let (monument, building) = game.rts_selected();
    let ui = game.ui();
    let equipment_placeholders: Vec<bool> = (0..7)
        .filter_map(|slot| ui.and_then(|u| u.equipment_placeholder(world, hero, slot)))
        .collect();
    let alive_monsters = world
        .figures()
        .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && hostile(world, hero, f))
        .count();
    let stock = world.rts.stocks.get(player);
    let by_kind = |complete_only: bool| {
        let mut m = serde_json::Map::new();
        for r in world.rts.records.values().filter(|r| r.owner == player) {
            if complete_only && !r.is_complete() {
                continue;
            }
            let n = m
                .get(&r.kind.to_string())
                .and_then(Value::as_u64)
                .unwrap_or(0);
            m.insert(r.kind.to_string(), json!(n + 1));
        }
        Value::Object(m)
    };
    let workers = world
        .figures()
        .filter(|(i, f)| {
            f.owner == player && !f.has_flag(figure_flags::DEAD) && world.is_worker(*i)
        })
        .count();
    let claimed = world
        .rts
        .monuments
        .values()
        .filter(|m| m.owner == player && !m.is_bindstone())
        .count();
    // The bindstones apart: the start stone is the player's from the game's start (CAMPAIGN-01-15).
    let bindstones = world
        .rts
        .monuments
        .values()
        .filter(|m| m.owner == player && m.is_bindstone())
        .count();
    // Cells on which two or more of the player's live figures stand (PATH-01-T5: none).
    let overlaps = {
        let mut cells: Vec<(u16, u16)> = world
            .figures()
            .filter(|(_, f)| {
                f.owner == player
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            })
            .map(|(_, f)| (f.cell.x, f.cell.y))
            .collect();
        cells.sort_unstable();
        let all = cells.len();
        cells.dedup();
        all - cells.len()
    };
    let swaps = world
        .figures()
        .filter(|(_, f)| f.owner == player && f.has_flag(figure_flags::IS_SWAPPING))
        .count();
    let waits = world
        .figures()
        .filter(|(_, f)| f.owner == player && f.has_flag(figure_flags::WALK_JOB_WAIT))
        .count();
    let walking = world
        .figures()
        .filter(|(i, f)| {
            f.owner == player
                && world.is_worker(*i)
                && sf_render::figure_motion::is_walk_job(f.job.id)
        })
        .count();
    root["tick"] = json!(game.tick());
    // The world's state hash (ours, simcore-r46; PERF-02): two runs of the same scenario and the
    // same command stream must report the same value at the same tick, whatever thread ran the
    // sim. `game.sim_hash()` is `World::state_hash`, the value the smoke's determinism pass uses.
    root["sim_hash"] = json!(format!("{:016x}", game.world_ref().state_hash()));
    // The weather's own line (RENDER-09, `print weather`): the renderer's live frame.
    root["weather"] = json!(sf_render::live_window::weather_probe());
    // The world's own scheduler (WORLD-01-03), whether or not the run draws it.
    let tick = world.tick as u32;
    root["sim_weather"] = json!({
        "kind": world.weather.slot,
        "blend": world.weather.ramp(tick),
        "next_in": world.weather.next_roll_step.saturating_sub(tick),
    });
    let mut object_rows: Vec<String> = world
        .map_objects
        .iter()
        .map(|o| {
            format!(
                "{}:{}@{},{}/{} s{}",
                o.id, o.kind, o.cell.x, o.cell.y, o.angle, o.script_id
            )
        })
        .collect();
    object_rows.sort();
    // The rows a save or a map dump writes of that table (`sf_gamesave::objsave::live`: every
    // row the world's object table holds, as the engine's writer 0x0071DB20 walks it), same
    // format: what a dump's round trip must give back.
    let mut dumped_rows: Vec<String> = sf_gamesave::objsave::live(world)
        .into_iter()
        .map(|(id, (kind, cell, angle))| {
            let script = world.map_objects.object(id).map_or(0, |o| o.script_id);
            format!("{id}:{kind}@{},{}/{angle} s{script}", cell.x, cell.y)
        })
        .collect();
    dumped_rows.sort();
    // The two halves of that table across a map change: the trees of the tree list that grow
    // (RTS-01-16: a tree entered again on the map's return is one of them) and every other row,
    // which a dump's round trip gives back as it was.
    let growing: std::collections::BTreeSet<String> = world
        .rts
        .objects
        .trees
        .iter()
        .filter(|t| t.object != 0)
        .map(|t| format!("{}:", t.object))
        .collect();
    let (young_rows, standing_rows): (Vec<String>, Vec<String>) =
        dumped_rows.iter().cloned().partition(|row| {
            row.split_inclusive(':')
                .next()
                .is_some_and(|id| growing.contains(id))
        });
    // The map the game runs and the campaign state of it (CAMPAIGN-01): the platform the map's
    // scripts run as, the portal objects and the player's bind points and the active one.
    root["map"] = json!({
        "stem": game
            .map_path()
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
        "path": game.map_path().to_string_lossy(),
        "platform": world.platform,
        // The free game's engine difficulty byte (RACE-01-18) and whether the world is one.
        "free_game": world.is_free_game(),
        // The computer players the world records (a free game's seats).
        "computers": world.computer_seats().len(),
        "difficulty": world.difficulty,
        // The free game's latched outcome once the end check spoke ("won" / "lost", null while
        // the game goes on): FREEGAME-01-07, the message is posted once and the world runs on.
        "outcome": shell.free_outcome().map(|o| o.name()),
        // Every map object as `id:kind@x,y/angle s<script>` (portalfx20): the id-to-type mapping
        // a map state holds, compared across a portal and a load of the same moment.
        "objects": object_rows,
        "objects_dumped": dumped_rows,
        "objects_standing": standing_rows,
        "young_trees": young_rows,
    });
    // The scripts' own effects that still run (`SetEffect`, portalfx20): `fig<slot>`,
    // `obj<script id>` or `at<x>,<y>` with the effect number, sorted - the scripted torches'
    // effect is this table's object row.
    root["script_effects"] = json!(game
        .script()
        .map(|api| {
            let cut = api.cutscene();
            let live = |list: &[sf_scriptapi::cutscene::FigureEffect]| -> Vec<u32> {
                list.iter()
                    .filter(|e| e.stopped.is_none())
                    .map(|e| e.number)
                    .collect()
            };
            let mut rows: Vec<String> = Vec::new();
            for (slot, list) in &cut.effects {
                rows.extend(live(list).into_iter().map(|n| format!("fig{slot}:{n}")));
            }
            for (npc, list) in &cut.object_effects {
                rows.extend(live(list).into_iter().map(|n| format!("obj{npc}:{n}")));
            }
            for ((x, y), list) in &cut.world_effects {
                rows.extend(live(list).into_iter().map(|n| format!("at{x},{y}:{n}")));
            }
            rows.sort();
            rows
        })
        .unwrap_or_default());
    root["portals"] = json!(world
        .portals
        .iter()
        .map(|p| json!({"cell": [p.cell.x, p.cell.y], "id": p.portal_id}))
        .collect::<Vec<_>>());
    root["bind"] = json!({
        "count": world.bind_points.len(),
        "last": world.active_bind_point().map(|p| json!([p.x, p.y])),
        "platform": world.active_bind_point().map(|p| p.platform),
        "list": world.bind_points.iter().map(|p| json!([p.platform, p.x, p.y])).collect::<Vec<_>>(),
        // The other clans' lists (RTS-01-33): a clan that takes a bindstone gains its own.
        "others": world
            .foreign_bind_points
            .iter()
            .map(|(o, l)| json!({"owner": o, "count": l.len()}))
            .collect::<Vec<_>>(),
    });
    // The bind-point travel window (CUiTravel, CAMPAIGN-01-14): whether it is up and what it
    // lists.
    root["travel"] = match ui.and_then(|u| u.travel_window()) {
        Some(w) => json!({
            "open": true,
            "count": w.rows().len(),
            "selected": w.selected(),
            "scroll": w.scroll(),
            "rows": w.rows().iter().map(|r| json!({
                "platform": r.platform,
                "cell": [r.x, r.y],
                "label": r.label,
                "active": r.active,
                "quest": r.quest,
            })).collect::<Vec<_>>(),
        }),
        None => json!({"open": false, "count": 0, "selected": null, "rows": []}),
    };
    // The map's bindstone specials (the map's own plus a script's `AddBindPoint`, CAMPAIGN-01-17)
    // and the bindstone the last `AddBindPoint` created.
    let stones = game.bindstones();
    root["bindstone"] = json!({
        "count": stones.len(),
        "list": stones.iter().map(|(o, c)| json!({"object": o, "cell": [c.x, c.y]})).collect::<Vec<_>>(),
        "last": stones.last().map(|(_, c)| json!([c.x, c.y])),
    });
    // The map's chests with their loot state (LOOT-01, SCRIPT-02-13): a rolled, empty chest is
    // open (its lid plays the `_open` clip once).
    root["chests"] = json!(ui
        .map(|u| {
            u.chests()
                .iter()
                .map(|c| {
                    let items = world.loot.chest_items(c.handle);
                    let index = u.chests().iter().position(|x| x.handle == c.handle);
                    json!({
                        "handle": c.handle,
                        "object": c.object,
                        "cell": [c.cell.x, c.cell.y],
                        "items": c.items.len(),
                        "rolled": c.rolled,
                        "stored": items.map(<[u16]>::len),
                        // The render lane's LootTreasure shimmer on it - the production
                        // predicate (`glowing_chests`, all the time - LOOT-01-10; r63c world).
                        "glow": crate::looting::glowing_chests(u.chests(), world)
                            .contains(&c.cell),
                        "open": items.is_some_and(<[u16]>::is_empty),
                        // The pick at the chest's own pixel returns that chest (what a click does).
                        "target": index.is_some_and(|i| game.chest_clickable(i, viewport)),
                        // In reach and no enemy near: a click opens the loot window now.
                        "openable": crate::looting::chest_openable(world, hero, c.cell),
                        // The chest's lid in the scene (SCRIPT-02-13): opened only by the open event.
                        "lid": game.lid_open(c.cell),
                        // The map object's id while the chest's script still holds a dialog
                        // (a locked chest is talked to, not looted; r69 chests).
                        "dialog": index.and_then(|i| game.chest_dialog_object(i)),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default());
    // The map's buildings and whether their kind ships a looped movie (RENDER-01-31): the
    // scenario's frame proof picks a crane/saw/ramp from this.
    root["buildings"] = json!(world
        .buildings
        .iter()
        .map(|(index, b)| json!({
            "index": index,
            "kind": b.kind,
            "cell": [b.cell.x, b.cell.y],
            "animated": game.building_animated(b.kind),
        }))
        .collect::<Vec<_>>());
    // A building by its anchor cell (`building_at.X.Y`): the sim's record (a torn-down one has
    // no owner and is left out) and whether the drawn table holds it. A cell no building stands
    // on reads null, so a scenario can prove a burnt-down building stays gone.
    let mut building_at = serde_json::Map::new();
    let mut put_building = |cell: Cell, entry: Value| {
        let column = building_at
            .entry(cell.x.to_string())
            .or_insert_with(|| json!({}));
        if let Some(column) = column.as_object_mut() {
            let slot = column
                .entry(cell.y.to_string())
                .or_insert_with(|| json!({}));
            if let (Some(slot), Some(entry)) = (slot.as_object_mut(), entry.as_object()) {
                for (k, v) in entry {
                    slot.insert(k.clone(), v.clone());
                }
            }
        }
    };
    for (index, r) in &world.rts.records {
        if r.owner == sf_game::buildings::NO_OWNER {
            continue;
        }
        put_building(
            r.cell,
            json!({"index": index, "kind": r.kind, "owner": r.owner, "health": r.health}),
        );
    }
    for (index, b) in world.buildings.iter() {
        put_building(b.cell, json!({"drawn": index, "kind": b.kind}));
    }
    root["building_at"] = Value::Object(building_at);
    // The standing buildings of every owner by kind (`building_kinds.115`), so a scenario can
    // count a kind down after a fall (a cell nothing stands on reads as no value at all).
    let mut building_kinds = serde_json::Map::new();
    for r in world
        .rts
        .records
        .values()
        .filter(|r| r.owner != sf_game::buildings::NO_OWNER)
    {
        let n = building_kinds
            .get(&r.kind.to_string())
            .and_then(Value::as_u64)
            .unwrap_or(0);
        building_kinds.insert(r.kind.to_string(), json!(n + 1));
    }
    root["building_kinds"] = Value::Object(building_kinds);
    // The player's companions: every live figure of the player other than the avatar that is not
    // a worker (CAMPAIGN-01-12), with its master and the hero slot it was summoned from. The count
    // is its own value so a scenario can assert "nothing came along" (r63 item 3).
    let companions = world
        .figures()
        .filter(|(i, f)| {
            f.owner == player && *i != hero && !f.is_free() && !f.has_flag(figure_flags::DEAD)
        })
        .filter(|(i, _)| !world.is_worker(*i))
        .map(|(i, f)| {
            json!({
                "slot": i,
                "cell": [f.cell.x, f.cell.y],
                "unit": f.unit_id,
                "kind": f.job.task,
                "master": f.master,
                "follows": f.has_flag(figure_flags::FOLLOW),
                "hero": world.heroes.summoned.iter().find_map(|((o, s), fig)| {
                    (*o == player && *fig == i).then_some(*s)
                }),
                "life": f.stats.life.current(),
                "distance": world.figure(hero).map(|h| crate::looting::octile(h.cell, f.cell)),
            })
        })
        .collect::<Vec<_>>();
    root["companion_count"] = json!(companions.len());
    // The figures in the middle of a blow (job 40) and how many of them the pose pass draws in
    // their idle, which only a library without any strike does (FIG-JOB-T4a).
    let blows: Vec<(u16, String)> = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.job.id.0 == 40)
        .filter_map(|(i, f)| Some((f.unit_id, format!("{:?}", game.pose_of(i)?.0))))
        .collect();
    root["blows"] = json!({
        "count": blows.len(),
        "idle": blows.iter().filter(|(_, clip)| clip == "Idle").count(),
        "drawn": blows.iter().map(|(unit, clip)| format!("{unit} {clip}")).collect::<Vec<_>>(),
    });
    root["companions"] = json!(companions);
    // The player's summoned creatures (a spell's pets, SPELL-01-27): what the spells_r62
    // scenario reads to prove a summon follows its caster and cannot be selected.
    root["summons"] = json!(world
        .figures()
        .filter(|(i, f)| {
            f.owner == player
                && *i != hero
                && f.job.task == sf_game::figure::KIND_PET
                && !f.is_free()
                && !f.has_flag(figure_flags::DEAD)
        })
        .map(|(i, f)| json!({
            "slot": i,
            "master": f.master,
            "follows": f.has_flag(figure_flags::FOLLOW),
            "life": f.stats.life.current(),
            // How far the pet keeps from the avatar (summon_r68: it follows its caster).
            "distance": world.figure(hero).map(|h| crate::looting::octile(h.cell, f.cell)),
            "screen": game.screen_of(i, viewport).map(|(x, y)| [x, y]),
        }))
        .collect::<Vec<_>>());
    // The casters of the player's side: the avatar first, then each summoned hero in its slot
    // order, with its spell bar, the spell lines it carries and its mana (SPELL-01-28/29).
    let casters: Vec<(u16, u8)> = std::iter::once((hero, 0u8))
        .chain((0..sf_game::heroes::HERO_SLOTS).filter_map(|s| {
            world
                .summoned_hero(player, s as u8)
                .map(|f| (f, s as u8 + 1))
        }))
        .collect();
    root["casters"] = json!(casters
        .iter()
        .map(|(slot, character)| {
            let lines: Vec<u16> = world
                .handlers
                .spell_table
                .on_figure(*slot)
                .iter()
                .filter_map(|i| world.handlers.spell_table.get(*i).map(|s| s.line))
                .collect();
            json!({
                "figure": slot,
                "character": character,
                "spells": world.spellbook(*slot),
                "lines": lines,
                "mana": world.figure(*slot).map_or(0, |f| f.stats.mana.current()),
                "dead": world.figure(*slot).is_none_or(|f| f.has_flag(figure_flags::DEAD)),
            })
        })
        .collect::<Vec<_>>());
    // The live figures that carry an npc id, by that id (the scripts' resolver key,
    // SCRIPT-01-39): a scenario that waits for a spawned figure (the Bone Temple's Belial,
    // CUTSCENE-01-14) addresses `npc.<id>.exists` / `.alive` / `.life`.
    root["npc"] = json!(world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.npc_id != 0)
        .map(|(i, f)| {
            (
                f.npc_id.to_string(),
                json!({
                    "exists": !f.has_flag(figure_flags::DEAD),
                    "alive": !f.has_flag(figure_flags::DEAD),
                    "life": f.stats.life.current(),
                    "slot": i,
                    "cell": [f.cell.x, f.cell.y],
                }),
            )
        })
        .collect::<serde_json::Map<String, serde_json::Value>>());
    root["post_mortem"] = json!(game.post_mortem().is_some());
    // The in-game menu (Escape's window): a dialog's Escape must never open it.
    root["game_menu"] = json!(game.menu_open());
    root["cutscene"] = json!(game.in_cutscene());
    // The player's game speed (CORE-01-15): the chosen one and the one the frame ran at.
    root["game_speed"] = json!({"chosen": game.chosen_speed(), "running": game.running_speed()});
    root["hero"] = hero_tree(shell, viewport).unwrap_or(Value::Null);
    root["selection"] = json!(game.selection());
    // The figure rings this frame draws (FIG-STAT-T9, 0x00887F30): slot, the drawn select
    // extent in percent of a cell, the radius in thousandths of a world unit (a base titan 900,
    // a human 500) and whether the ring is the hover's.
    root["figure_rings"] = json!(game
        .figure_ring_probe()
        .into_iter()
        .map(|(slot, extent, radius_mu, hover)| json!({
            "slot": slot,
            "extent": extent,
            "radius": radius_mu as f64 / 1000.0,
            "radius_mu": radius_mu,
            "hover": hover,
        }))
        .collect::<Vec<_>>());
    // The keyboard's control groups (INPUT-01-13) and where the view is centred.
    root["ctrl_groups"] = json!((0..6)
        .map(|n| game.control_group(n).to_vec())
        .collect::<Vec<_>>());
    root["ctrl_group_key"] = json!(game
        .last_group_key()
        .map(|(slot, effect)| format!("{}:{effect:?}", slot + 1)));
    // The dialog and merchant marks over the figures near the avatar (DIALOG-01-07): which
    // figure and which effect ("Dialog", "DialogImportant" or "Merchant").
    let marks = game.talk_marks();
    root["talk_marks"] = json!({
        "count": marks.len(),
        "marks": marks
            .iter()
            .map(|(slot, kind)| json!({"slot": slot, "kind": kind}))
            .collect::<Vec<_>>(),
    });
    // The fog of war's cloak (FOG-01): on, drawn by this camera, what it hides.
    root["fog"] = game.fog_probe();
    // The developer menu (ours, docs/DEVMENU.md): open, the chosen row and its value.
    root["devmenu"] = game.devmenu_probe();
    let (cam_x, cam_y) = game.camera_cell();
    // How far the view's centre is from the avatar, in cells (H15's recording: the camera must
    // follow the avatar). Chebyshev, the cell metric the walk grid uses.
    let hero_cell = game.hero_cell().map(|c| (c.x, c.y));
    let hero_cells = hero_cell.map(|(hx, hy)| {
        (i32::from(hx) - cam_x)
            .abs()
            .max((i32::from(hy) - cam_y).abs())
    });
    root["dialog_camera"] = game.dialog_shot_probe();
    root["camera"] = json!({
        "cell": [cam_x, cam_y],
        "x": cam_x,
        "y": cam_y,
        "hero": hero_cell,
        "hero_cells": hero_cells,
        "third_person": game.camera_third_person(),
        "step": game.camera_step(),
        // Auto-north turns the yaw towards zero unless the user drags the view (CAM-01-04).
        "yaw": game.camera_yaw(),
        "rotating": game.camera_rotating(),
        // The view the last frame drew (the cutscene's or dialog's own while one owns it) and
        // whether a scripted cutscene camera is active (CUTSCENE-01).
        "eye": game.view_pose().0,
        "forward": game.view_pose().1,
        "scripted": game.cutscene_camera_active(),
        // The scripted lens `SetViewAngles(fx, fy)` set, radians (CAM-01-08); null without one.
        "angles": game.view_angles(),
    });
    // The strategy AI's attack groups and whether their members are inside the window (round 25
    // follow-up): a review capture of a wave must show the wave, so the scenario checks this
    // before each capture. `screen_of` is the frame's own body-centre projection; a member behind
    // pinned, the game's own otherwise; a member outside the viewport is not inside.
    {
        let (w, h) = (viewport.0 as f32, viewport.1 as f32);
        let mut groups = Vec::new();
        let mut attacks = 0u32;
        let mut all = true;
        let mut first_member = 0u16;
        for (clan, c) in &world.ai.clans {
            for g in c.goal.groups.values() {
                if !matches!(g.activity, sf_game::ai::Activity::Attack { .. }) {
                    continue;
                }
                attacks += 1;
                let mut members = Vec::new();
                for &m in &g.members {
                    let cell = world.figure(m).map(|f| [f.cell.x, f.cell.y]);
                    // A pinned capture camera (a scenario view step) is what the PNG shows; the
                    // game's own camera is only the fallback when no view is pinned.
                    let screen = if sf_render::scenario_camera().is_some() {
                        game.scenario_screen_of(m, viewport)
                    } else {
                        game.screen_of(m, viewport)
                    };
                    let inside =
                        screen.is_some_and(|(x, y)| x >= 0.0 && y >= 0.0 && x < w && y < h);
                    if first_member == 0 {
                        first_member = m;
                    }
                    if !inside {
                        all = false;
                    }
                    members.push(json!({
                        "figure": m,
                        "cell": cell,
                        "screen": screen,
                        "in_view": inside,
                    }));
                }
                groups.push(json!({"clan": clan, "leader": g.leader, "members": members}));
            }
        }
        root["ai_wave_view"] = json!({
            "attacks": attacks,
            "first_member": first_member,
            "all_in_view": attacks > 0 && all,
            "game_camera": [cam_x, cam_y],
            "third_person": game.camera_third_person(),
            "viewport": [viewport.0, viewport.1],
            "groups": groups,
        });
    }
    // The honest campaign player (H15), when one runs: what it last did (the recording's probe).
    root["aiwalk"] = match game.aiwalk() {
        Some(a) => json!({
            "casts": a.casts(),
            "retreats": a.retreats(),
            "note": a.last_note,
        }),
        None => Value::Null,
    };
    // Where the selected figures stand: how many distinct cells and how far the farthest is from
    // the group's centre (the group walk scenarios, FORMATION-01).
    {
        let cells: Vec<Cell> = game
            .selection()
            .iter()
            .filter_map(|s| world.figure(*s))
            .map(|f| f.cell)
            .collect();
        let n = cells.len().max(1) as i32;
        let (sx, sy) = cells.iter().fold((0i32, 0i32), |a, c| {
            (a.0 + i32::from(c.x), a.1 + i32::from(c.y))
        });
        let (cx, cy) = (sx / n, sy / n);
        let spread = cells
            .iter()
            .map(|c| (i32::from(c.x) - cx).abs().max((i32::from(c.y) - cy).abs()))
            .max()
            .unwrap_or(0);
        let distinct = cells
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        root["group"] = json!({
            "cells": cells.iter().map(|c| [c.x, c.y]).collect::<Vec<_>>(),
            "distinct": distinct,
            "centre": [cx, cy],
            "spread": spread,
            "walking": game
                .selection()
                .iter()
                .filter_map(|s| world.figure(*s))
                .filter(|f| f.job.id.0 == 38)
                .count(),
        });
    }
    // The formation of the selection (FORMATION-01): its kind, where it stands and walks, and how
    // many of its members stand on their slots; what the formation buttons show.
    {
        let sel = game.selection();
        let id = world.group_formation(sel).unwrap_or(0);
        let f = world.formation(id);
        let on_slots = f.map_or(0, |f| {
            f.members
                .keys()
                .filter(|m| {
                    world
                        .figure(**m)
                        .is_some_and(|fig| f.slot_cell(**m) == Some(fig.cell))
                })
                .count()
        });
        root["formation"] = json!({
            "count": world.formations.len(),
            "id": id,
            "kind": f.map_or(0, |f| f.kind),
            "members": f.map_or(0, |f| f.members.len()),
            "arrived": f.is_some_and(|f| f.arrived()),
            "active": f.is_some_and(|f| f.flags & 1 != 0),
            "leader": f.map_or(json!([0, 0]), |f| json!([f.leader.0, f.leader.1])),
            "target": f.map_or(json!([0, 0]), |f| json!([f.target.0, f.target.1])),
            // The saved quad route the leader follows (FORMATION-01-06): how many nodes are
            // still ahead of it, and which way its flag says they are kept.
            "route": f.map_or(0, |f| f.route.len()),
            "route_kept": f.is_some_and(|f| f.flags & 8 != 0),
            // The octagonal distance from the leader to its target, in cells: a walk toward the
            // target keeps it falling (a detour raises it).
            "to_target": f.map_or(0, |f| {
                sf_game::path::heuristic(
                    Cell::new(f.leader.0, f.leader.1),
                    Cell::new(f.target.0, f.target.1),
                )
            }),
            "on_slots": on_slots,
            // The members that are not standing on their slot, with where they stand and what
            // they are doing: a formation that arrives with members off their slots is visible
            // here (the member turn sends them back).
            "off_slots": f.map_or(Vec::new(), |f| {
                f.members
                    .keys()
                    .filter_map(|m| {
                        let fig = world.figure(*m)?;
                        let slot = f.slot_cell(*m)?;
                        (fig.cell != slot).then(|| {
                            json!({
                                "figure": m,
                                "at": [fig.cell.x, fig.cell.y],
                                "slot": [slot.x, slot.y],
                                "job": fig.job.id.0,
                                "no_way": fig.has_flag(
                                    sf_game::figure::figure_flags::NO_WAY_TO_TARGET),
                                "waiting": fig.has_flag(
                                    sf_game::figure::figure_flags::WALK_JOB_WAIT),
                            })
                        })
                    })
                    .collect::<Vec<_>>()
            }),
            "slots": f.map_or(Vec::new(), |f| f.members.keys()
                .filter_map(|m| f.slot_cell(*m))
                .map(|c| json!([c.x, c.y]))
                .collect()),
            "pace": world.formations.pace(),
            "buttons": match ui.map(|u| u.formation_buttons()) {
                Some(sf_ui::FormationUi::Offered) => "offered".to_string(),
                Some(sf_ui::FormationUi::Active(k)) => format!("active{k}"),
                _ => "hidden".to_string(),
            },
        });
    }
    root["selected"] = json!(game.selected());
    root["detail"] = json!({
        "selected": game.selected(),
        "level_row": game.ui().is_some_and(|u| u.detail_level_row(world, game.hero())),
    });
    root["hovered"] = json!(game.hovered());
    root["groups"] = json!({
        "count": game.group_count(),
        "active_figures": game.active_group_figures(),
    });
    root["armed_spell"] = json!(game.armed_spell());
    root["armed_slot"] = json!(game.armed_slot());
    // Who the armed spell is cast for (a hero chosen in the quick bar's hero column, UI-01-73).
    root["armed_caster"] = json!(game.armed_caster());
    root["spells"] = json!(game.hero_spells());
    // The command row's state: castable, the recast left (ms) and the red tooltip lines
    // (UI-01-44, SPELL-01-07).
    root["spell_bar"] = json!({
        "enabled": game
            .ui()
            .map(|u| u.spell_states().iter().map(|s| s.enabled).collect::<Vec<_>>()),
        "cooldown_ms": game.ui().map(|u| {
            u.spell_states()
                .iter()
                .map(|s| s.cooldown.map(|c| c.remaining_ms))
                .collect::<Vec<_>>()
        }),
        "alerts": game
            .ui()
            .map(|u| u.spell_states().iter().map(|s| s.alerts.clone()).collect::<Vec<_>>()),
    });
    // What the spell bars list for the pointed-at or selected figure (QUICKSPELL-01).
    root["bar"] = json!({
        "mode": match game.selected_bar_mode() {
            None => "none",
            Some(crate::play::targetbar::BarMode::Own) => "own",
            Some(crate::play::targetbar::BarMode::Target {
                filter: crate::ingame::BarFilter::Enemy,
                ..
            }) => "enemy",
            Some(crate::play::targetbar::BarMode::Target {
                filter: crate::ingame::BarFilter::Friend,
                ..
            }) => "friend",
            Some(crate::play::targetbar::BarMode::Object {
                filter: crate::ingame::BarFilter::Enemy,
            }) => "object_enemy",
            Some(crate::play::targetbar::BarMode::Object {
                filter: crate::ingame::BarFilter::Friend,
            }) => "object_friend",
        },
        "page": match game.bar_page() {
            crate::play::targetbar::BarPage::Action => "action",
            crate::play::targetbar::BarPage::Worker => "worker",
        },
        "listed": game.ui().map(|u| u.quick_listed()),
        // The first avatar cell's distance outside its spell's range (-1: painted plain).
        "reach": game
            .ui()
            .and_then(|u| u.quick_reach_first())
            .map_or(-1, i64::from),
        // Whether the caster sees the first avatar cell's target (the entry test's 0x100000
        // leg, QUICKSPELL-01-02b; null: the cell casts no look).
        "sight": game.ui().and_then(|u| u.quick_sight_first()),
        // The avatar column's attack cell: how far the target is out of the weapon's reach
        // (-1: no attack cell).
        "attack": game
            .ui()
            .and_then(|u| u.quick_attack_first())
            .map_or(-1, |a| i64::from(a.excess)),
    });
    // The tooltip the HUD drew last (the red requirement lines a disabled control carries).
    root["tip"] = match game.ui().and_then(|u| u.shown_tip()) {
        Some(t) => json!({
            "title": t.title,
            "body": t.body,
            "alerts": t.alerts,
            // The chunk-2059 texts in the title and the body, as `[0xaa]`.
            "ids": game.ui().map_or_else(String::new, |u| {
                crate::shell::id_list(&u.ext_ids_in(&format!("{}\n{}", t.title, t.body)))
            }),
        }),
        None => serde_json::Value::Null,
    };
    // The spell memory (the bar's items, slot by slot) and the spell book (SPELL-01-25).
    root["memory"] = json!(world.spell_memory(sf_game::avatar::HERO_OWNER, 0));
    root["known"] = json!(world.known_spell_items(sf_game::avatar::HERO_OWNER));
    root["monsters_alive"] = json!(alive_monsters);
    // The ten nearest figures other than the hero: what a scenario author can aim at.
    let hero_cell = world.figure(hero).map(|f| f.cell);
    let mut near: Vec<(u32, u16)> = world
        .figures()
        .filter(|(i, f)| *i != hero && !f.is_free())
        .filter_map(|(i, f)| Some((crate::looting::octile(hero_cell?, f.cell), i)))
        .collect();
    near.sort_unstable();
    root["near"] = Value::Array(
        near.into_iter()
            .take(10)
            .map(|(_, i)| {
                let mut f = figure_json(game, i);
                f["slot"] = json!(i);
                f
            })
            .collect(),
    );
    // The backpack's order (the sort button's result): each database page's rows by slot, and
    // whether the page order is the one the sort produces (ItemType1, ItemType2, name, item).
    let bag = world.loot.inventory(player).cloned().unwrap_or_default();
    let bag_page = |entry: &sf_game::loot::InventoryEntry| {
        if entry.page != 0 {
            return entry.page;
        }
        world
            .loot
            .catalog
            .as_ref()
            .and_then(|c| c.item(entry.item))
            .map_or(0, |row| row.page())
    };
    let mut bag_rows = bag.entries.clone();
    bag_rows.sort_by_key(|entry| (bag_page(entry), entry.slot));
    let bag_order: Vec<Value> = bag_rows
        .iter()
        .map(|entry| {
            let (kind, kind2) = world
                .loot
                .catalog
                .as_ref()
                .and_then(|c| c.item(entry.item))
                .map_or((0, 0), |row| (row.kind, row.kind2));
            json!([bag_page(entry), entry.slot, entry.item, kind, kind2])
        })
        .collect();
    // The page the sort button acts on (UI-01-56); every other page keeps its own order. The
    // order is the engine's own per-page sorter (UI-01-372, `sf_ui::itemsort::sort_inventory`):
    // sorting a copy leaves every entry's slot where it was exactly when the page is sorted.
    let sort_page = ui.and_then(|u| u.sort_page());
    let bag_sorted = match (sort_page, world.loot.catalog.as_ref()) {
        (Some(shown), Some(catalog)) => {
            let mut entries = bag.entries.clone();
            let before: Vec<u16> = entries.iter().map(|e| e.slot).collect();
            let page_of = |item: u16| catalog.item(item).map_or(0, |row| row.page());
            let sorted = sf_ui::itemsort::sort_inventory(&mut entries, shown, page_of, |item| {
                crate::ingame::sort_key(world, item)
            });
            sorted && entries.iter().map(|e| e.slot).eq(before.iter().copied())
        }
        _ => true,
    };
    let pressed = ui.map_or((None, None), |u| u.pressed_commands());
    // The cutscene screen's line and speaker portrait (CUTSCENE-01-05b): whether a line shows,
    // its speaker name and script id, the speaker's figure slot and whether the portrait
    // picture is rendered for the line's speaker.
    let cutscene_ui = json!({
        "line": ui.is_some_and(|u| u.cutscene_has_line()),
        "speaker": ui.map_or_else(String::new, |u| u.cutscene_speaker().to_string()),
        "npc": ui.and_then(|u| u.cutscene_line_npc()),
        "slot": ui.and_then(|u| u.cutscene_line_slot()),
        "portrait": ui.is_some_and(|u| u.cutscene_portrait_shown()),
    });
    root["ui"] = json!({
        "dialog": ui.is_some_and(|u| u.dialog_open()),
        "loot": ui.is_some_and(|u| u.loot_open()),
        "inventory": ui.is_some_and(|u| u.inventory_open()),
        // The top bar's hero button: a hash of the head it shows, null before the first picture.
        "hero_button_ink": ui.and_then(|u| u.hero_button_ink()),
        // The character the inventory window shows (UI-01-78).
        "inventory_subject": ui.map(|u| u.inventory_subject(world, hero)),
        "char_buttons": ui.map_or(0, |u| u.character_button_count()),
        // Whom the equipment page's 3-D view is dressed for, and whether that picture shows.
        "inventory_picture": ui.and_then(|u| u.inventory_picture()).map(|p| p.0),
        // The worn items the 3-D view was dressed for (the 16 first words of its cache key).
        "inventory_worn": ui.and_then(|u| u.inventory_hero_key().map(|k| k.iter().take(16).copied().collect::<Vec<u16>>())),
        // The sort button's face: pressed only while held with the pointer on it.
        "sort_pressed": ui.is_some_and(|u| u.sort_pressed()),
        "inventory_picture_shown": ui.and_then(|u| u.inventory_picture()).is_some_and(|p| p.1),
        // The waiting hero the pages show (its board place, SCRIPT-02-16) and the heroes'
        // worn sets (DB `0x7DA`, characters 1..): what the state-31 gate reads.
        "inventory_waiting": ui.and_then(|u| u.waiting_hero_place(world, hero)),
        // The item the inventory window's pick-up carries (UI-01-102, the two-click model).
        "carried": ui.and_then(|u| u.carried_item(world, hero)),
        // Whether the last paint drew the carried item at the pointer (UI-01-108).
        "carried_at_pointer": ui.and_then(|u| u.carried_at_pointer()),
        // The plans page's board page index (the pager arrows move it).
        "plan_page": ui.and_then(|u| u.plan_page()),
        "scroll_spell": ui.and_then(|u| u.scroll_spell_rect()),
        "scroll_roll": ui.and_then(|u| u.scroll_roll_rect()),
        // The character page's picker gate (UI-01-102): the unbought ability lines are listed
        // only while an ability point and a free slot exist; and how many attributes a respec
        // down arrow can take a point back from (the base above the creation floor).
        "learn_open": ui.map(|u| u.char_view(world, hero).learn_open),
        // The page's ability lines in order: [school, spec, owned, blocked].
        "ability_lines": ui.map(|u| {
            u.char_view(world, hero)
                .abilities
                .iter()
                .map(|a| json!([a.ability.0, a.ability.1, a.owned, a.blocked]))
                .collect::<Vec<_>>()
        }),
        // The page's listed ability rows against the window: how many read as no name (a
        // placeholder or an id) and how many lie outside the window's rectangle.
        "page_lines": ui.map(|u| {
            let view = u.char_view(world, hero);
            let win = sf_ui::charwin::window_area();
            let outside = |a: (i32, i32, u32, u32)| {
                a.0 < win.0
                    || a.1 < win.1
                    || a.0 + a.2 as i32 > win.0 + win.2 as i32
                    || a.1 + a.3 as i32 > win.1 + win.3 as i32
            };
            json!({
                "count": view.abilities.len(),
                "unnamed": view.abilities.iter().filter(|a| {
                    a.name.is_empty() || a.name.starts_with('<') || a.name.starts_with('#')
                }).count(),
                "outside": (0..view.abilities.len())
                    .filter(|n| outside(sf_ui::charwin::ability_row_area(*n)))
                    .count(),
            })
        }),
        // The new-ability picker: its state, the rows it draws and how many are unnamed or
        // outside the window.
        "picker": ui.and_then(|u| {
            let view = u.char_view(world, hero);
            let win = sf_ui::charwin::window_area();
            u.picker_rows(&view).map(|(open, school, spec, rows)| {
                json!({
                    "open": open,
                    "school": school,
                    "spec": spec,
                    "rows": rows.len(),
                    "names": rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(),
                    "unnamed": rows.iter().filter(|r| {
                        r.0.is_empty() || r.0.starts_with('<') || r.0.starts_with('#')
                    }).count(),
                    "outside": rows.iter().filter(|(_, a)| {
                        a.0 < win.0
                            || a.1 < win.1
                            || a.0 + a.2 as i32 > win.0 + win.2 as i32
                            || a.1 + a.3 as i32 > win.1 + win.3 as i32
                    }).count(),
                })
            })
        }),
        "lowerable": ui.map(
            |u| u.char_view(world, hero).lowerable_stats.iter().filter(|&&l| l).count(),
        ),
        // The quest book page's state (windows-r63: a click on a quest row opens the detail
        // view; the tabs switch).
        "quest_page": ui.and_then(|u| u.quest_page()).map(|p| format!("{p:?}")),
        "quest_tab": ui.and_then(|u| u.quest_tab()).map(|t| format!("{t:?}")),
        "quest_chosen": ui.and_then(|u| u.quest_chosen()),
        "quest_deleted": ui.map(|u| u.any_quest_deleted()),
        "quest_hover": ui.and_then(|u| u.quest_hover_step()),
        "quest_notice_text": ui.map(|u| u.quest_notice_text().to_string()),
        "quest_hover_title": ui.and_then(|u| {
            let step = u.quest_hover_step()?;
            u.questbook().quests.get(&step).map(|e| e.title.clone())
        }),
        // The title of the tooltip the last HUD paint drew.
        "tip_drawn": ui.and_then(|u| u.drawn_tip_title()),
        // All its lines, what it prints red in `[red ...]`.
        "tip_lines": ui.and_then(|u| u.drawn_tip_lines()),
        "heroes_equipment": world
            .figure(hero)
            .map(|f| f.owner)
            .map(|owner| {
                world
                    .heroes
                    .equipment
                    .iter()
                    .filter(|((p, c), _)| *p == owner && *c != 0)
                    .map(|((_, c), worn)| {
                        json!({"character": c, "worn": worn.iter().filter(|&&e| e != 0).collect::<Vec<_>>()})
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        "equipment_placeholders": equipment_placeholders,
        // The worn items' `SetID`s and the set the doll marks blue (three or more pieces,
        // 0x009BD7F0, ITEM-01-13), plus the auto-set button's gate (0x009AA210).
        "worn_sets": ui.map(|u| {
            let v = u.char_view(world, hero);
            v.worn_sets.to_vec()
        }),
        "completed_set": ui.and_then(|u| {
            let v = u.char_view(world, hero);
            sf_ui::charwin::completed_set(&v.worn, &v.worn_sets)
        }),
        "auto_set": ui.map(|u| {
            let v = u.char_view(world, hero);
            json!({
                "only": v.autoset_only,
                "stat_points": v.stat_points,
                "ability_points": v.ability_points,
                "area": [sf_ui::charwin::auto_set_area().0, sf_ui::charwin::auto_set_area().1],
                "held": u.held_name(),
            })
        }),
        // The equipment doll's seven slot rectangles in canvas pixels, in the engine's order
        // 0..6 (UI-01-39, the equipment page Init 0x009B43D0): slot 4 is the right-hand ring.
        "doll_slots": (0..7u8)
            .filter_map(sf_ui::charwin::doll_area)
            .map(|(x, y, w, h)| json!([x, y, w, h]))
            .collect::<Vec<_>>(),
        "bag_order": bag_order,
        // How many items the hero's backpack holds (a chest take is asserted by it).
        "bag_count": bag.entries.len(),
        // How many backpack entries are scroll placeholders (chunk 2003 category 11): a take
        // replaces every one (LOOT-01-11, 0x00627A70 -> 0x006236C0), so this stays 0.
        "bag_placeholders": world.loot.catalog.as_ref().map_or(0, |c| {
            bag.entries
                .iter()
                .filter(|e| c.scrolls.levels.contains_key(&e.item))
                .count()
        }),
        // How many rows of the open loot window are still placeholders: the window lists the
        // real scrolls (LOOT-01-16), so this is 0.
        "loot_placeholders": world.loot.catalog.as_ref().map_or(0, |c| {
            ui.map_or_else(Vec::new, |u| u.loot_items(world))
                .iter()
                .filter(|i| c.scrolls.levels.contains_key(i))
                .count()
        }),
        "bag_sorted": bag_sorted,
        // The worker quick-access buttons' two counters (available, selected) per race.
        "worker_slots": ui.map_or_else(Vec::new, |u| {
            u.worker_slots()
                .iter()
                .enumerate()
                .filter_map(|(slot, w)| {
                    w.map(|w| {
                        json!({
                            "slot": slot,
                            "race": w.race,
                            "available": w.available,
                            "selected": w.selected,
                        })
                    })
                })
                .collect::<Vec<_>>()
        }),
        "pointer_over_ui": ui.is_some_and(|u| u.pointer_over_ui()),
        "cursor": ui.and_then(|u| u.cursor_kind()).unwrap_or_default(),
        // Whether the cursor's own art actually draws this frame (the shipped picture loaded);
        // the OS cursor is hidden only then (UI-01-35).
        "cursor_drawn": ui.is_some_and(|u| u.cursor_drawn()),
        "loot_items": ui.map_or(0, |u| u.loot_items(world).len()),
        // The open loot window's rows as the window names them (LOOT-01-14).
        "loot_names": ui.map_or_else(Vec::new, |u| {
            u.loot_items(world)
                .iter()
                .map(|i| u.item_name(*i))
                .collect::<Vec<_>>()
        }),
        "loot_events": ui.map_or(0, |u| u.loot_log().len()),
        "hud_visible": ui.is_some_and(|u| !u.in_cutscene()),
        "cutscene": cutscene_ui,
        "world_tip": ui.and_then(|u| u.world_tip_title()),
        "world_tip_body": ui.and_then(|u| u.world_tip_body()),
        "notice": ui.and_then(|u| u.notice_text()).unwrap_or(""),
        // The in-game chat and player list (NET-02): whether the field is open, what it holds,
        // and whether the list's panel shows.
        "chat_open": game.chat_open(),
        "chat_channel": match game.chat_channel() {
            crate::play::mp::ChatChannel::All => "all",
            crate::play::mp::ChatChannel::Team => "team",
        },
        "chat_input": game.chat_line().unwrap_or(""),
        "player_list": game.player_list_shown(),
        // The minimap alerts (INPUT-02-KEYS' X signal, a script's SetMinimapAlert, a sighting).
        "map_alerts": ui.map_or(0, |u| u.map_alerts().len()),
        "portraits": ui.map_or(0, |u| u.selection_portraits()),
        // Each selection cell's and control-group button's 2-D picture mesh, `face` for a hero's
        // live face (0x00A48170, 0x009E6A40; UI-01-110), `head_crop` for a model's head crop (a
        // unit the UiTypes table lacks, ours) and null for a cell that draws nothing (TST-04: the
        // picture alone could not tell a null cell or a head crop from a face).
        "cell_pictures": ui.map_or_else(Vec::new, |u| {
            u.portrait_cell_faces()
                .into_iter()
                .map(|face| match face {
                    CellFace::Picture(p) => serde_json::json!(p.mesh()),
                    CellFace::Face => serde_json::json!("face"),
                    CellFace::HeadCrop => serde_json::json!("head_crop"),
                    CellFace::Empty => serde_json::Value::Null,
                })
                .collect::<Vec<_>>()
        }),
        // How much of each cell's rendered face (percent of its pixels) the figure covers; null
        // for a cell with a 2-D picture. A whole body in a head's cell covers a few percent.
        // The character window's doll: its ink's top and bottom and its two sides' brightness.
        "doll": ui.and_then(|u| u.doll_look()),
        "cell_ink": ui.map_or_else(Vec::new, |u| u.portrait_cell_ink()),
        // The single detail view's camera-row eye pull for the selected figure (0x00A32A10;
        // 0 without a row or for a hero), null without a selected figure's bust.
        "detail_eye_pull": ui
            .and_then(|u| u.detail_eye_pull())
            .map(|p| (f64::from(p) * 1000.0).round() / 1000.0),
        // Whether the detail view shows nothing of the selected figure (no row, no fixed
        // window: 0x00A32A10, UI-01-119), null without a selected figure's bust.
        "detail_empty": ui.and_then(|u| u.detail_empty()),
        // The clip the detail portrait was last posed in, and the figure it shows (round 25,
        // UIG-18): the figure's own drawn movie, so a fighting unit's portrait fights. Its frame
        // is the engine's fixed window (portrait25b; UI-01-241): `shown` are the
        // model units the picture shows, `ink` the figure's top and bottom row in it.
        "portrait": portrait_json(ui),
        // Whether the install's per-model camera table is loaded (data/camera.des).
        "camera_rows": sf_ui::modelcam::rows(),
        "group_pictures": (0..sf_ui::hud::CONTROL_GROUPS)
            .map(|i| ui.and_then(|u| u.group_picture(i)).map(|p| p.mesh()))
            .collect::<Vec<_>>(),
        // What each control-group button draws (TST-04): its 2-D picture mesh, `face` for a hero's
        // face, `head_crop` for a model's head crop, null for an empty slot.
        "group_faces": (0..sf_ui::hud::CONTROL_GROUPS)
            .map(|i| match ui.map(|u| u.group_face(i)) {
                Some(crate::ingame::ButtonFace::Picture(p)) => serde_json::json!(p.mesh()),
                Some(crate::ingame::ButtonFace::Face) => serde_json::json!("face"),
                Some(crate::ingame::ButtonFace::HeadCrop) => serde_json::json!("head_crop"),
                Some(crate::ingame::ButtonFace::Empty) | None => serde_json::Value::Null,
            })
            .collect::<Vec<_>>(),
        // The buttons the pointer holds down now (their pressed face shows): the RTS command
        // row's and the build menu's; null when none.
        "pressed": { "rts": pressed.0, "build": pressed.1 },
        // The selected building's worker slots (0x00A49760): [shown, filled], empty when the
        // building shows none.
        "worker_row": game
            .rts_view()
            .worker_row
            .map_or_else(Vec::new, |r| {
                vec![r.shown(), (0..r.shown()).filter(|i| r.filled(*i)).count()]
            }),
        // Which camera each selected figure's portrait frames by: [hero-class, female bit]
        // (0x00A33A10, 0x007D8790).
        "selection_classes": game.selection_classes(),
        // The hero quick-select buttons (UI-01-79): each place's figure and whether its face
        // matches the figure's live model (a stale face keeps the summoning outfit's shape).
        "hero_buttons": (0..sf_ui::hud::HERO_BUTTONS)
            .map(|i| {
                let fig = ui.and_then(|u| u.hero_button_fig(i));
                json!({
                    "fig": fig,
                    "fresh": ui.is_some_and(|u| u.hero_button_faces_fresh(game.live_scene())[i]),
                    // The live model's shape (vertices, indices) now, for reading what an outfit
                    // change does to it.
                    "model_shape": fig.and_then(|s| {
                        crate::ingame::bustanim::model_of(game.live_scene(), s)
                            .map(|m| [m.mesh.vertices.len(), m.mesh.indices.len()])
                    }),
                })
            })
            .collect::<Vec<_>>(),
        // The detail view's portrait status icons (UI-01-81): the selected figure's lasting buff
        // and debuff spell lines.
        "buffs": ui.map_or(0, |u| u.portrait_status(world, hero).0.len()),
        "debuffs": ui.map_or(0, |u| u.portrait_status(world, hero).1.len()),
        // The status icons as drawn (UI-01-81b, icons-r70): how many show, how many carry a
        // time-left bar, each bar's (left, total) ticks, and whether the extended icons are on.
        "status_icons": ui.map_or(0, |u| u.status_icons_drawn(world, hero).0),
        "status_bars": ui.map_or(0, |u| u.status_icons_drawn(world, hero).1),
        "status_clocks": ui.map(|u| u.status_icons_drawn(world, hero).2),
        "status_extended": ui.is_some_and(|u| u.extended_status()),
        // The six control-group indicators: each slot's live size and whether it is the
        // selection (INPUT-01-13).
        "control_groups": (0..sf_ui::hud::CONTROL_GROUPS)
            .map(|i| {
                json!({
                    "size": ui.map_or(0, |u| u.group_size(i)),
                    "active": ui.is_some_and(|u| u.group_is_active(i)),
                })
            })
            .collect::<Vec<_>>(),
        // The dialog's line and its offered answers (the number keys pick by index), and
        // whether the "ESC Exit" ending row shows (DIALOG-01-18).
        "dialog_line": ui.and_then(|u| u.dialog_view()).map(|v| v.text.clone()),
        "answers": ui
            .and_then(|u| u.dialog_view())
            .map(|v| v.options.iter().map(|o| o.line.text.clone()).collect::<Vec<_>>())
            .unwrap_or_default(),
        // Every turn the window started, in order: `tag@tick+length` (the stale-subtitle check
        // reads the first turns of a conversation).
        "dialog_turns": ui.map_or(String::new(), |u| u
            .shown_lines()
            .iter()
            .map(|l| format!("{:?}:{}@{}+{}", l.speaker, l.tag, l.started, l.length))
            .collect::<Vec<_>>()
            .join(",")),
        "esc_ends": ui.is_some_and(|u| u.dialog_view().is_some_and(|v| v.esc_ends)),
        // Whose turn the window shows: "hero", "npc" or null between lines (DIALOG-01-20).
        "dialog_speaker": ui
            .and_then(|u| u.dialog_view())
            .and_then(|v| v.speaker)
            .map(|s| if s == sf_ui::Speaker::Hero { "hero" } else { "npc" }),
        // The dialog's script id and whether a figure speaks (an object talk has none).
        "dialog_object": ui.is_some_and(|u| u.dialog_object_cell().is_some()),
    });
    // The in-game confirm box's question while it is up (`UI-01-370`), null when it is down.
    // More than twelve selected groups: the overflow arrow imgOverflow shows (0x00A48780).
    root["ui"]["overflow"] = json!(ui.is_some_and(|u| u.portraits_overflow()));
    root["ui"]["confirm"] = json!(ui.and_then(|u| u.confirm_text()));
    // The next-step line of the chosen quest (HINTS-01-04), as the page draws it; set apart from
    // the object above, which is at the json macro's recursion limit.
    // Whether the background read of the quest scripts is done: a scenario waits for this.
    root["ui"]["quest_maps_ready"] = json!(game.quest_maps_ready());
    root["ui"]["quest_line"] = json!(ui.and_then(|u| {
        let book = u.questbook();
        book.maps.as_ref()?.line(book, u.quest_chosen()?)
    }));
    // The script's info text in its box, and the tag it goes by (UI-01-361).
    let info = ui.and_then(|u| u.info());
    root["ui"]["info_text"] = json!(info.map_or("", |b| b.text.as_str()));
    root["ui"]["info_tag"] = json!(game.world_ref().info_text.shown.tag);
    root["ui"]["info_closes"] = json!(info.is_some_and(|b| b.closes));
    // The amounts of the delivery numbers in the air (UI-01-360).
    root["ui"]["deliveries"] = json!(game.delivery_numbers());
    // Whether the box beside the pointer covers the name over the pointed thing (UI-01-343).
    root["ui"]["world_tip_on_name"] = json!(ui.and_then(|u| u.world_tip_on_name()));
    root["minimap"] = ui.map_or(Value::Null, |u| u.minimap_probe(world, game.hero()));
    // The script host's map state (CAMPAIGN-01-09): the machine table's size, how many machines
    // are active and the quest book's states by quest id (`script.quest.424`).
    root["script"] = match game.script() {
        Some(api) => {
            let model = api.model();
            let mut quests = serde_json::Map::new();
            for row in api.quest_rows() {
                quests.insert(row.quest.to_string(), json!(row.state));
            }
            json!({
                "machines": model.machines.len(),
                "active": model.machines.iter().filter(|m| m.current.is_some()).count(),
                // The running machines and their states, for a scenario that walks a map's chain
                // (`script.states."_NPC_3358"` is e.g. `"Tutorial#3"`).
                "states": model
                    .machines
                    .iter()
                    .filter_map(|m| {
                        let state = m.current.and_then(|s| model.states.get(s))?;
                        Some((m.name.clone(), json!(state.name)))
                    })
                    .collect::<serde_json::Map<String, Value>>(),
                "quest": Value::Object(quests),
                // The player database's global script variables (`0x07F5` scope 0), by the
                // name the helper builds (`gf` flags, `gc` counters; CAMPAIGN-CHAIN).
                "flags": api.global_vars(),
                // Every transition of the running machine `_NPC_3358` (the tutorial) as a
                // scenario sees it: each condition with the answer it was last read with, so a
                // gate that waits can be read instead of guessed at.
                "gates": model
                    .machines
                    .iter()
                    .filter(|m| m.name == "_NPC_3358")
                    .filter_map(|m| m.current)
                    .filter_map(|s| model.states.get(s))
                    .flat_map(|s| s.transitions.iter())
                    .filter_map(|t| model.transitions.get(*t))
                    .map(|t| {
                        let conditions: Vec<Value> = t
                            .conditions
                            .iter()
                            .filter_map(|c| model.nodes.get(*c))
                            .map(|n| {
                                json!({
                                    "class": n.class,
                                    "negated": n.negated,
                                    "interval": n.interval,
                                    "cache": n.cache,
                                    "stamp": n.stamp,
                                    "args": n.args.iter().filter_map(|a| a.num()).collect::<Vec<f64>>(),
                                })
                            })
                            .collect();
                        json!({
                            "name": t.name,
                            "to": model.states.get(t.target).map_or("?", |s| s.name.as_str()),
                            "removed": t.removed,
                            "conditions": conditions,
                        })
                    })
                    .collect::<Vec<Value>>(),
                // The player-scoped rows (`pf` flags, `pc` counters), by name; `flags` above holds
                // only the global scope.
                "player_vars": api
                    .export_player_state()
                    .vars
                    .rows
                    .iter()
                    .filter(|r| r.player != 0)
                    .map(|r| (r.name.clone(), json!(r.int_value)))
                    .collect::<serde_json::Map<String, Value>>(),
            })
        }
        None => Value::Null,
    };
    // The platform dumps the campaign keeps (CAMPAIGN-01-08/-09): one per visited map, keyed by
    // the map's stem.
    let dump_stems = shell.dump_stems();
    root["dumps"] = json!({
        "count": dump_stems.len(),
        "stems": dump_stems,
    });
    // The map-object table at a cell, for a scenario that checks a script's object change
    // (`objects.157_426` is the gate's type, SCRIPT-02-06).
    let mut objects = serde_json::Map::new();
    for o in world.map_objects.iter() {
        objects.insert(format!("{}_{}", o.cell.x, o.cell.y), json!(o.kind));
    }
    root["objects"] = Value::Object(objects);
    // Their angles (the drawn node turns by it; a portal's door effect must turn the same way).
    let angles: serde_json::Map<String, Value> = world
        .map_objects
        .iter()
        .map(|o| (format!("{}_{}", o.cell.x, o.cell.y), json!(o.angle)))
        .collect();
    root["object_angle"] = Value::Object(angles);
    // The merchant window: the goods of the open merchant and the backpack by item (the items
    // are keys, so a scenario reads `trade.stock.1443` and `trade.bag.1443`).
    let owner = world.figure(hero).map_or(0, |f| f.owner);
    let bag: serde_json::Map<String, Value> = world
        .loot
        .inventory(owner)
        .map(|b| {
            let mut m = std::collections::BTreeMap::<u16, u32>::new();
            for e in &b.entries {
                *m.entry(e.item).or_default() += u32::from(e.count);
            }
            m.into_iter()
                .map(|(k, v)| (k.to_string(), json!(v)))
                .collect()
        })
        .unwrap_or_default();
    let goods: serde_json::Map<String, Value> = ui
        .and_then(|u| u.trade_merchant())
        .map(|m| {
            world
                .trade
                .goods(m)
                .map(|(i, n)| (i.to_string(), json!(n)))
                .collect()
        })
        .unwrap_or_default();
    root["trade"] = json!({
        "open": ui.is_some_and(|u| u.trade_open()),
        "merchant": ui.and_then(|u| u.trade_merchant()),
        "goods": ui.map_or(0, |u| u.trade_view().goods.len()),
        "backpack": ui.map_or(0, |u| u.trade_view().backpack.len()),
        "deals": ui.map_or(0, |u| u.trade_log().len()),
        "notice": ui.map_or(String::new(), |u| u.trade_view().notice.clone()),
        "stock": goods,
        "bag": bag,
        "cells": {
            "buy": trade_cells(ui, sf_ui::TradeSide::Merchant),
            "sell": trade_cells(ui, sf_ui::TradeSide::Backpack),
        },
    });
    root["scene"] = json!({
        "hidden_objects": game.hidden_objects(),
        "splashes": game.splashes_started(),
        "duplicate_buildings": game.doubled_buildings(),
    });
    // The scripts' effects on map objects by npc (a portal's door leaves, OBJECT-01-11): the name,
    // whether it was stopped, and the cell/angle the effects view draws it at (`null`: not drawn).
    let script_fx: Vec<Value> = game.script().map_or_else(Vec::new, |s| {
        s.cutscene()
            .object_effects
            .iter()
            .flat_map(|(npc, list)| {
                list.iter()
                    .map(move |e| (*npc, e.name.clone(), e.number, e.stopped.is_some()))
            })
            .map(|(npc, name, number, stopped)| {
                let at = game
                    .effect_object_anchor(npc)
                    .map(|(c, a)| json!([c.x, c.y, a]));
                json!({"npc": npc, "name": name, "number": number, "stopped": stopped, "at": at})
            })
            .collect()
    });
    root["script_fx"] = Value::Array(script_fx);
    // The towers' shooters (r68 tower-r68, RTS-01-13): each crew's cell against its tower's and
    // the point the frame drew it at. `off` counts the crews standing off their tower's cell
    // or drawn more than a tenth of a cell from it; `walking` those in a job other than the
    // tower's own (142, the cast chain 103/43/7/138 and the 42 between two shots).
    let crews: Vec<Value> = world
        .figures()
        .filter(|(_, f)| f.has_flag(figure_flags::TOWER) && !f.has_flag(figure_flags::DEAD))
        .map(|(slot, f)| {
            let home = world.rts.records.get(&f.building).map(|r| r.cell);
            let drawn = game
                .motion_of(slot)
                .map(|m| game.drawn_point(slot, m.position()));
            let slid = drawn.is_some_and(|d| {
                (d[0] - f32::from(f.cell.x)).abs() > 0.1 || (d[1] - f32::from(f.cell.y)).abs() > 0.1
            });
            json!({
                "slot": slot,
                "cell": cell_json(f.cell),
                "home": home.map(cell_json),
                "drawn": drawn,
                "job": f.job.id.0,
                "off": home != Some(f.cell) || slid,
                "walking": !matches!(f.job.id.0, 142 | 103 | 43 | 7 | 138 | 42),
            })
        })
        .collect();
    root["towers"] = json!({
        "crews": crews.len(),
        "off": crews.iter().filter(|c| c["off"] == true).count(),
        "walking": crews.iter().filter(|c| c["walking"] == true).count(),
        "list": crews,
    });
    // The shots released and the arrows flying (COMBAT-01-09).
    root["fx"] = json!({
        "shots": world.handlers.shots,
        // The rolls of weapon hits against a cast, the casts stopped and the mean percentage of
        // the rolls (FIG-JOB-31).
        "cast_rolls": world.handlers.cast_breaks.rolls,
        "casts_stopped": world.handlers.cast_breaks.stopped,
        "cast_percent_sum": world.handlers.cast_breaks.percent_sum,
        // The stagger's words by the kind of the damage, how many threw and how many the formula
        // expects (rounded), and what the figures were thrown out of (SPELL-01-35).
        "stagger": stagger_probe(&world.handlers.staggers),
        "arrows": world
            .visual_effects
            .iter()
            .filter(|(_, r)| r.kind == sf_game::effects::kind::PROJECTILE)
            .count(),
        // The sim's open effect records as (kind, line) (render-r65: which stages of a spell
        // the sim keeps alive, against what the render drew).
        "records": world
            .visual_effects
            .iter()
            .map(|(_, r)| json!([r.kind, r.line]))
            .collect::<Vec<_>>(),
        // The open records in full: the spell id and the figure or cell each hangs on (a
        // diagnostic for a cast nobody ordered: WHO made the record and on whom).
        "open": world
            .visual_effects
            .iter()
            .map(|(key, r)| {
                json!({
                    "key": key,
                    "kind": r.kind,
                    "line": r.line,
                    "spell": r.spell,
                    "slot": r.slot,
                    "source": format!("{:?}", r.source),
                    "target": format!("{:?}", r.target),
                    "length": r.length,
                })
            })
            .collect::<Vec<_>>(),
    });
    // The render tiers and the effects one frame drew (qa-reveal-r48's probe): which folder the
    // textures loaded from (HD / converted / the install's own file), and the effect instances,
    // draw runs and vertices of the last frame. The engine's own numbers: the curated counters
    // are the loader's, the effect counts are the built batch's.
    let (fx_instances, fx_runs, fx_vertices) = crate::effects_view::last_frame_counts();
    // The ground decals' draw order (render2-r64 item 6): how many the last frame drew and how
    // many times two decals drawn in consecutive frames swapped places since the start.
    let (decals_drawn, decal_flips) = sf_render::gpu::decal_order_stats();
    // The black-sheet cut-outs (render2-r64 item 2): drawn as coverage, or blended.
    let (sheets_covered, sheets_blended) = sf_render::gpu::sheet_draw_stats();
    root["render"] = json!({
        // The spell gushes on the wind list, alive or not (RENDER-04 §4): a shock wave's blast
        // pushes the plants and the rain (RND-02).
        "gushes": sf_render::wind::gush_count(),
        // The greatest push the drawn frames gave a plant 8 cells east of a blast's centre,
        // world units (the shader's own sum and cap; gush25: 0 while the radius was not in cells).
        "gush_push": (f64::from(sf_render::wind::gush_probe_peak()) * 1000.0).round() / 1000.0,
        "sheets": {"covered": sheets_covered, "blended": sheets_blended},
        "cloth_figures": cloth_figures(),
        // The water submeshes the last frame's draw list carried: lakes' first passes, the sea
        // and the lakes' second, darker pass (RENDER-01-67). `second` equals `first`
        // when the pass is drawn; the Modern water draws none.
        "water": {
            "first": sf_render::gpu::water_draw_stats().0,
            "sea": sf_render::gpu::water_draw_stats().1,
            "second": sf_render::gpu::water_draw_stats().2,
            "list": {
                "lake": sf_render::gpu::water_list_stats().0,
                "sea": sf_render::gpu::water_list_stats().1,
                "second": sf_render::gpu::water_list_stats().2,
            },
            "submeshes": water_submeshes(shell),
        },
        "decals": {"drawn": decals_drawn, "order_flips": decal_flips},
        // The post chain's switches (lane visao31): the AO and the bloom the process draws with
        // (a scenario's `ao on|off` / `bloom on|off` and the settings' rows land here), and the
        // opaque submeshes the AO depth prepass drew (0 = nothing to occlude).
        // Lighting Extreme's last frame (lane xlight34): the standing and moving lights, the
        // fire shadow maps, the grid's rebuilds and their CPU cost.
        "xlight": {
            "on": sf_render::xlight::last_stats().lights_on,
            "sun": sf_render::xlight::last_stats().sun_on,
            "fixed": sf_render::xlight::last_stats().fixed,
            "moving": sf_render::xlight::last_stats().moving,
            "shadowed": sf_render::xlight::last_stats().shadowed,
            "cells_rebuilt": sf_render::xlight::last_stats().cells_rebuilt,
            "cells_total": sf_render::xlight::last_stats().cells_total,
            "update_us": sf_render::xlight::last_stats().update_us,
            "longest_us": sf_render::xlight::last_stats().longest_us,
            "near_draws": sf_render::xlight::last_stats().near_draws,
            "point_draws": sf_render::xlight::last_stats().point_draws,
            "far_draws": sf_render::xlight::last_stats().far_draws,
            "exposure": sf_render::xscreen::last_exposure().0,
            "luminance": sf_render::xscreen::last_exposure().1,
            "night": sf_render::xtune::night(),
            "window_materials": sf_render::xwindows::materials().0,
            "materials": sf_render::xwindows::materials().1,
        },
        "post": {
            "ao": sf_render::quality::ao(),
            "bloom": sf_render::quality::bloom(),
            "aa": format!("{:?}", sf_render::quality::post_aa()),
            "sharpness": format!("{:?}", sf_render::quality::sharpness()),
            "ao_draws": sf_render::gpu::ao_draw_stats(),
        },
        // The opaque object and figure draws of the last main pass, back faces culled or two-sided
        // (world-r68, RENDER-01-29 4d).
        "cull": {"culled": sf_render::gpu::cull_draw_stats().0, "two_sided": sf_render::gpu::cull_draw_stats().1},
        // The precipitation pass of the last frame (RENDER-09, RND-05): the instance slots it
        // drew, its draw calls (`0` on a frame without drops) and the clock the drops were drawn at.
        "rain": {"slots": sf_render::gpu::precipitation_draw_stats().0, "draws": sf_render::gpu::precipitation_draw_stats().1, "clock": sf_render::gpu::precipitation_clock()},
        // The wind's ambient particle pass of the last frame (RENDER-04 V-07): the level's slot
        // count and the draws that carried it (0, 0 with the setting off).
        "ambient": {"slots": sf_render::gpu::ambient_draw_stats().0, "draws": sf_render::gpu::ambient_draw_stats().1,
            "sources": sf_render::gpu::ambient_gather()[0], "trees": sf_render::gpu::ambient_gather()[1],
            "fires": sf_render::gpu::ambient_gather()[2]},
        // The ground traces (TRACES-01, ours): the switch, the marks held and the frame's draws.
        "traces": {"enabled": sf_render::ground_marks::enabled(),
            "scorch": sf_render::ground_marks::last_stats().0[0],
            "blood": sf_render::ground_marks::last_stats().0[1],
            "prints": sf_render::ground_marks::last_stats().0[2],
            "draws": sf_render::ground_marks::last_stats().1},
        // The cut birds (BIRDS-01, restored content): the switch, the map's flocks and bird nodes,
        // and how many birds the last drawn frame placed (0 with the switch off).
        "birds": {"enabled": sf_render::birds::enabled(), "flocks": sf_render::birds::last_stats().flocks,
            "nodes": sf_render::birds::last_stats().birds, "shown": sf_render::birds::last_stats().shown},
        "hd_textures": sf_render::curated::hd_loads(),
        "converted_textures": sf_render::curated::converted_loads(),
        "ground": ground_json(),
        // The textures the last scene build holds, per class, with the largest side each class
        // reached and the environment's own art (lane hdload30): a capture's probe says whether
        // the HD copies reached the GPU at their size.
        "textures": texture_classes_json(),
        "raw_textures": sf_render::curated::raw_loads(),
        // The shadow light's steps over the last ten seconds of drawn frames (RENDER-01-71).
        "shadow_motion": shadow_motion_json(),
        // The UI sheets drawn from the HD folder or refused for their alpha (hdtex26).
        "ui_sheets": {"hd": sf_ui::hd_sheet_counts().0, "refused": sf_ui::hd_sheet_counts().1},
        "shadow_light": {
            "sun_elevation": sf_render::gpu::last_shadow_elevations().0,
            "shadow_elevation": sf_render::gpu::last_shadow_elevations().1,
        },
        "light_scales": {
            "key": sf_render::devtweak::last_applied_scales().0,
            "ambient": sf_render::devtweak::last_applied_scales().1,
        },
        "effects": {
            "instances": fx_instances,
            // The figures the last frame drew and the body mesh each one resolved to
            // (RTS-01-07, round 26): a bare `sql_item` stem takes the map's climate suffix
            // (`render.bodies.word`), so a scenario proves the map's word reached the dressing.
            "bodies": bodies_json(game, world),
            "runs": fx_runs,
            "vertices": fx_vertices,
            "lights": crate::effects_view::last_frame_lights().into_iter().map(|(p, r, c, n)| json!({"pos": p, "range": r, "colour": c, "draws": n})).collect::<Vec<_>>(),
            "light_summary": (crate::effects_view::light_summary_json()),
            "named": crate::effects_view::last_frame_effect_names(),
            // The model-file lookups the art made so far and how many missed (LOG-MISSES:
            // counts, not times - the load's probe volume, before/after the clip-candidate
            // logging came off the expected misses).
            "art_lookups": sf_render::art::model_lookup_counts(),
            // How each effect instance of the last frame is classed at Lighting Extreme and
            // what light it gives (the plight57 audit; collected only with OPENFORCE_FX_CENSUS).
            "classes": crate::effects_view::classes_json(),
            // The `kGdEffect*` types the last frame's records drew (a register row with no saved
            // name - the produced figure's appearance, kind 8 - shows only here).
            "kinds": crate::effects_view::last_frame_effect_kinds(),
            // Where the loot shimmer hung last frame (LOOT-01-10): the drawn root, the chest bone
            // it hangs on, the size it scales by and the rest the anchor copied from the drawn
            // pose. A corpse whose shimmer is off the body is a row whose chest disagrees with the
            // body's own drawn point - the owner's 2026-12-02 report.
            "loot": crate::effects_view::last_frame_loot()
                .into_iter()
                .map(|a| json!({
                    "slot": a.slot,
                    "root": a.root,
                    "chest": a.chest,
                    "size": a.size,
                    "rest_roll": a.rest_roll,
                    "rest_slide": a.rest_slide,
                }))
                .collect::<Vec<_>>(),
            // The figures a tint faded and the effects each carries of its own (EFFECT-02-14):
            // the alpha it gives them (`alpha`), how many attached, worn and talk-mark
            // instances it had (`own`) and how many of those drew (`drawn`) - a figure the fade
            // hides draws none of them - and its floor ring's row and drawn scale (`aura`).
            "figures": crate::effects_view::figures_json(),
            // The building sub-object effects drawn last frame (RENDER-01-47): each drawn
            // building of a kind with `AttachEffect` rows, the effect's name and its world
            // position - so a scenario proves the crystal stands in the building, not the fog.
            "subparts": crate::effects_view::last_frame_subparts()
                .into_iter()
                .map(|s| json!({
                    "kind": s.kind,
                    "cell": [s.cell.x, s.cell.y],
                    "name": s.name,
                    "pos": s.pos,
                    // The drawn turn about the vertical (degrees): the crystals' phase, the
                    // value a save/load comparison reads (moving23, RENDER-01-47).
                    "turn": s.turn,
                }))
                .collect::<Vec<_>>(),
            "tower_shot_lift": crate::effects_view::last_frame_tower_shot_lift(),
            // The mindbreaker orb's height over its cell's ground (EFFECT-02-10): the tower's
            // `Shoot` bone, 7.79 - never 0, which would be the grass at its foot.
            "orb_lift": crate::effects_view::last_frame_orb_lift(),
            // The height each talk mark's anchor uses over the figure's feet (RENDER-02-17): the
            // crown bone (the bone after `Head` in the figure's own skeleton, 0x008B6930) beside
            // the `Head` bone's own and the model box's height the anchor falls back to.
            "talk_mark": crate::effects_view::last_frame_talk_marks()
                .into_iter()
                .map(|m| json!({
                    "slot": m.slot,
                    "name": m.name,
                    "crown": m.crown,
                    "bone": m.bone,
                    "head": m.head,
                    "fallback": m.fallback,
                }))
                .collect::<Vec<_>>(),
            "world_halos": crate::effects_view::last_frame_world_halos(),
            "fall_smoke_offset": crate::effects_view::last_fall_smoke_offset(),
            // The clock the last effect frame ran at (sim ticks) and how far it lags the sim's
            // own tick (portalfx20: a cloaked portal arrival kept the freeze's clock for the
            // map's whole life - every effect stood still or never began). In play the lag is
            // the frame's fraction, under 1.
            "clock": crate::effects_view::last_frame_clock(),
            "clock_lag": game.tick() as f64 - crate::effects_view::last_frame_clock(),
            // The largest step **back** the effect clock has made since the probe first read it,
            // in ticks (TST-07). The cloak's morph leg hands the effects from the freeze's clock
            // (which ran a fraction past the world's tick) back to the sim tick: a fraction is
            // that hand-over's own, a whole tick would rewind every effect under the veil. The
            // measurement restarts on another platform or an earlier tick (another map's clock,
            // a load's earlier world - no hand-over of ours).
            "clock_back_max": effect_clock_back_max(world, game.tick()),
            // The instances that put a draw or a light into the world.
            "drawing": crate::effects_view::last_frame_drawing(),
            // Each drawn effect's mean offset from its own anchor, by saved name (portalfx20:
            // an effect evaluated before its begin stands untransformed on its anchor).
            "places": crate::effects_view::places_json(),
            // Every drawing instance as `name@cell` (+ its record kind/line), sorted: the
            // id-to-effect mapping a map state draws, compared across a portal and a load.
            "identity": crate::effects_view::identity_json(false),
            "identity_world": crate::effects_view::identity_json(true),
        },
    });
    // The player's first claimed monument: its queue and where its figures appear and walk to.
    let own = world
        .rts
        .monuments
        .values()
        .find(|m| m.owner == player && !m.is_bindstone());
    let parts = game.parts_state();
    let construction: Vec<Value> =
        game.construction_state()
            .into_iter()
            .map(|(i, fraction, scaffold)| {
                // Assembled in parts (DESTRUCT-01-BUILDUP): how many have come, of how many, and how
                // many are on their way; null when the building rises.
                let parts = parts.iter().find(|p| p.0 == i).map(
                    |(_, come, all, moving)| json!({"come": come, "all": all, "moving": moving}),
                );
                json!({
                    "parts": parts,
                "at": game.construction_at(i),
                    "building": i,
                    "risen": (fraction * 100.0).round() as u32,
                    "scaffold": scaffold,
                })
            })
            .collect();
    let scaffolds = construction
        .iter()
        .filter(|c| c["scaffold"] == json!(true))
        .count();
    let hunters = world
        .figures()
        .filter(|(_, f)| f.owner == player && !f.is_free() && matches!(f.job.task, 13 | 14))
        .count();
    let heroes = heroes_json(world, player);
    // The buildings under attack (RTS-01-32): every standing building's life and the ones
    // that fell, with their crew thrown out.
    let building_life: serde_json::Map<String, Value> = world
        .rts
        .records
        .iter()
        .map(|(i, r)| (i.to_string(), json!(r.health)))
        .collect();
    let build_menu = {
        let menu = game.build_menu_view();
        json!({
            "open": game.build_menu_open(),
            "tabs": menu.tabs,
            "race": menu.race,
            "entries": menu.entries.len(),
            "kinds": menu.entries.iter().map(|e| e.kind).collect::<Vec<_>>(),
            "tiers": menu.entries.iter().map(|e| e.tier).collect::<Vec<_>>(),
            "selected": menu.selected,
            "queued": menu.queued,
            // The queue row (bqueue21): each place in queue order with its state, how far the
            // site is built, its builders and the engine's builder places; `tab_queued` is the
            // count on each race button.
            "queue": menu
                .queue
                .iter()
                .map(|i| json!({
                    "kind": i.kind,
                    "state": if i.progress.is_some() { "building" } else { "waiting" },
                    "progress": i.progress,
                    "builders": i.builders,
                    "places": i.places,
                }))
                .collect::<Vec<_>>(),
            "queue_len": menu.queue.len(),
            "tab_queued": menu.tab_queued,
            "queue_hover": game.queue_hover_slot(),
            "scroll": menu.scroll,
            "max_scroll": menu.max_scroll(),
            // How many of each kind the menu's footer counts as built (the finished ones only).
            "built": menu
                .entries
                .iter()
                .filter(|e| e.built > 0)
                .map(|e| json!({"kind": e.kind, "built": e.built}))
                .collect::<Vec<_>>(),
        })
    };
    // The figures a placed building has taken (its crew), by building kind.
    let crews: serde_json::Map<String, Value> = {
        let mut m: std::collections::BTreeMap<u8, u32> = std::collections::BTreeMap::new();
        for (_, f) in world.figures() {
            if f.owner != player || f.building == 0 {
                continue;
            }
            if let Some(r) = world.rts.records.get(&f.building) {
                *m.entry(r.kind).or_default() += 1;
            }
        }
        m.into_iter()
            .map(|(k, v)| (k.to_string(), json!(v)))
            .collect()
    };
    // The lootable corpses and whether the player may open them now (the render lane's circle
    // and glow, LOOT-01-7; r63, item 13).
    root["corpses"] = json!(game
        .lootable_corpses()
        .iter()
        .map(|(slot, cell, openable)| json!({
            "slot": slot,
            "cell": [cell.x, cell.y],
            "openable": openable,
        }))
        .collect::<Vec<_>>());
    root["corpse_count"] = json!(game.lootable_corpses().len());
    root["heroes"] = heroes;
    root["sight"] = json!({
        "enabled": world.ai.enabled,
        "seen": world
            .figures()
            .map(|(i, _)| world.ai.sight.seen_by(i).len())
            .sum::<usize>(),
    });
    let selected_object_json = game.selected_object().map(|o| {
        let ring = game.object_ring(o);
        json!({
            "kind": match o {
                SelectedObject::Resource(_) => "resource",
                SelectedObject::Portal(_) => "portal",
            },
            "type": ring.map(|r| r.0),
            "cell": ring.map(|r| [r.1.0, r.1.1]),
            "ring": ring.map(|r| r.2),
        })
    });
    let mut units_of = serde_json::Map::new();
    for (_, f) in world.figures().filter(|(_, f)| f.owner == player) {
        let n = units_of.entry(f.unit_id.to_string()).or_insert(json!(0));
        *n = json!(n.as_u64().unwrap_or(0) + 1);
    }
    // The loads waiting at the player's buildings, summed by kind (key `0x28`, RTS-01-25): a
    // food store's count rises with every carrier's drop there and falls as its worker works.
    let mut loads_by_kind = serde_json::Map::new();
    for (b, r) in world.rts.records.iter().filter(|(_, r)| r.owner == player) {
        let n = loads_by_kind
            .get(&r.kind.to_string())
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let add = u64::from(world.building_data(*b).loads);
        loads_by_kind.insert(r.kind.to_string(), json!(n + add));
    }
    // The player's carriers walking to a food store with a good, counted by job (r69: 133
    // hunter, 22 farmer, 100 fisher, 9 breeder, 66 gatherer).
    let mut store_walks = serde_json::Map::new();
    for (_, f) in world
        .figures()
        .filter(|(_, f)| f.owner == player && f.good != 0)
    {
        let to_store = f.job.target.kind == 2
            && world
                .rts
                .records
                .get(&f.job.target.index)
                .is_some_and(|r| matches!(r.kind, 8 | 0x1A | 0x2F | 0x3F | 0x4F | 0x5B));
        if to_store {
            let k = f.job.id.0.to_string();
            let n = store_walks.get(&k).and_then(Value::as_u64).unwrap_or(0);
            store_walks.insert(k, json!(n + 1));
        }
    }
    // Every civilian carrier of the player: `[slot, kind, job, good, target building kind]`.
    let carriers: Vec<Value> = world
        .figures()
        .filter(|(_, f)| f.owner == player && !f.is_free() && f.building != 0)
        .map(|(i, f)| {
            let to = (f.job.target.kind == 2)
                .then(|| world.rts.records.get(&f.job.target.index).map(|r| r.kind))
                .flatten()
                .unwrap_or(0);
            json!([i, f.job.task, f.job.id.0, f.good, to])
        })
        .collect();
    root["rts"] = json!({
        "queue": own.map_or(0, |m| m.queue.len()),
        "queue_progress": own.map_or(0, |m| {
            u32::from(m.duration.saturating_sub(m.progress)) * 100 / u32::from(m.duration.max(1))
        }),
        "queue_panel": game.rts_view().monument.map_or(0, |p| p.queue.len()),
        "monument_cell": own.map(|m| [m.cell.x, m.cell.y]),
        "exit": own.and_then(|m| m.exit).map(|c| [c.x, c.y]),
        // The rally tool armed for a monument (INPUT-01-25, RtsUi::rally).
        "rally_armed": game.rts_rally_armed(),
        // The rally flags drawn (RTS-01-43): the selected monument's exit cell.
        "rally_flags": game.rts_rally_flags(),
        "rally_flag_count": game.rts_rally_flags().len(),
        // The rally click's fading flags (RTS-01-43, `RallyFade`).
        "rally_fades": game.rts_rally_fades(),
        "rally_fade_count": game.rts_rally_fades().len(),
        // The buildings flying a flag and the occupied pennant (RENDER-01-37).
        "flags": game.building_flag_counts().0,
        "pennants": game.building_flag_counts().1,
        // The selected building's ring: kind, centre, radius (UI-01-55; r63c world).
        // The ring centre's distance to the drawn building node's origin (marks-r64).
        "ring_gap": game.building_ring_gap(),
        // The ring centre against the drawn body's bounds centre and the footprint cells'
        // centre, game units (marks-r64, fourth report).
        "ring_probe": game.building_ring_probe().map(|(ring, body, cells, lowest)| json!({
            "ring": ring,
            "body": body,
            "cells": cells,
            "to_body": body.map(|b| (b[0] - ring[0]).hypot(b[1] - ring[1])),
            "to_cells": (cells[0] - ring[0]).hypot(cells[1] - ring[1]),
            "lowest": lowest,
            "lowest_to_body": lowest.zip(body).map(|(l, b)| (b[0] - l[0]).hypot(b[1] - l[1])),
            // How far the body hides the ring at the ground, from its centre (the old
            // footprint column: reach + 0.5 cells, wider than the ring).
            "occluder_foot": game.building_ring_occluder_foot(),
        })),
        "ring": game
            .building_ring()
            .map(|(kind, at, radius)| json!({"kind": kind, "at": [at[0], at[1]], "radius": radius})),
        // The hover rings' sides this frame (UI-01-109: a neutral building is `Object` blue).
        "hover_rings": game.hover_ring_sides(),
        // The first other-owner buildings: kind, cell, owner, race and how the player regards
        // them (0x00968741), so a scenario can find a neutral building to hover.
        "others": world
            .rts
            .records
            .values()
            .filter(|r| r.owner != player && r.health > 0)
            .take(24)
            .map(|r| json!([r.kind, r.cell.x, r.cell.y, r.owner, r.race,
                format!("{:?}", world.standing_of_building(player, r.owner, r.race))]))
            .collect::<Vec<_>>(),
        "construction": construction,
        "scaffolds": scaffolds,
        "decals_shown": game.decals_shown(),
        "fish": world.rts.objects.resources.values().filter(|o| (0x700..=0x77F).contains(&o.kind)).take(8).map(|o| [o.cell.x, o.cell.y]).collect::<Vec<_>>(),
        "hunters": hunters,
        "planted": world
            .rts
            .objects
            .resources
            .values()
            .filter(|o| o.flags & 0x40 != 0)
            .count(),
        "monument": monument,
        "slots": world
            .rts
            .monuments
            .values()
            .map(|m| json!({
                "object": m.object,
                "kind": m.kind,
                "cell": [m.cell.x, m.cell.y],
                "owner": m.owner,
                "queue": m.queue.len(),
            }))
            .collect::<Vec<Value>>(),
        "monument_banners": game.banner_count(),
        "monument_clip": own.map(|m| sf_render::monument::monument_clip(m).name()),
        "monuments": game
            .monument_clips()
            .iter()
            .map(|(id, clip)| json!({"object": id, "clip": clip}))
            .collect::<Vec<_>>(),
        "building": building,
        // The deposit or portal the last click selected, its kind, cell and ring radius.
        "object": selected_object_json,
        "placing": game.rts_placing(),
        "preview": game.rts_preview().map(|(c, fits)| json!({
            "cell": [c.x, c.y],
            "fits": fits,
            "green": game.preview_cells().iter().filter(|c| c.2).count(),
            "red": game.preview_cells().iter().filter(|c| !c.2).count(),
            "cells": game.preview_cells().iter().map(|(dx, dy, free)| json!([dx, dy, free])).collect::<Vec<_>>(),
        })),
        "build_queue": game
            .build_queue()
            .iter()
            .map(|q| json!({"kind": q.kind, "cell": [q.cell.x, q.cell.y]}))
            .collect::<Vec<_>>(),
        "crews": crews,
        // Sites busy builders walk to next (RTS-01-37): workers holding one, and the sites.
        "backlog": world.rts.build_backlog.values().map(|l| l.len()).sum::<usize>(),
        "backlog_workers": world.rts.build_backlog.values().filter(|l| !l.is_empty()).count(),
        // The order trails drawn for the selection (RTS-01-38): flags and path cells each.
        "trails": game
            .trail_summary()
            .iter()
            .map(|(f, p)| json!({"flags": f, "cells": p}))
            .collect::<Vec<_>>(),
        "plans": game.rts_plan_kinds(),
        // The angle a chosen plan's preview and its placement use (degrees; r63, item 15).
        "angle": game.placing_angle(),
        // The player's plan-board rows `[page, slot, item]` (RTS-01-17): a plan is held once, so
        // the same item twice on a page is the duplicate the owner saw (r63, item 17).
        "plan_row_count": world.loot.inventory(player).map_or(0, |inv| {
            inv.entries.iter().filter(|e| e.page >= 0x19).count()
        }),
        "plan_rows": world
            .loot
            .inventory(player)
            .map(|inv| {
                inv.entries
                    .iter()
                    .filter(|e| e.page >= 0x19)
                    .map(|e| json!([e.page, e.slot, e.item]))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        "workers": workers,
        // The population the worker cap uses (0x00727F20): every live figure of the player's
        // races but the army kinds and a tower's garrison shooter. `workers` above is the
        // civilian figures only; this is the number the cap counts.
        "worker_population": (1..=6u8)
            .map(|race| u32::from(world.worker_count(player, race)))
            .sum::<u32>(),
        "overlaps": overlaps,
        "swapping": swaps,
        "waiting": waits,
        "walking": walking,
        "claimed": claimed,
        // The player's own buildings by kind, placed or standing (the shape `rts.buildings` had
        // before `observe.rs` took that path for the all-owner record list). `rts.placed.K >= 1`
        // is "a building of kind K was put down"; `rts.complete.K` is the finished ones.
        "placed": by_kind(false),
        "buildings": by_kind(false),
        "complete": by_kind(true),
        // The counts `CGdsPlayerHasBuiltBuilding` reads (`PlayerBuildingExists`'s four numbers), so
        // a scenario can see why a building gate waits: the player's own, built up.
        "counts": {
            "2": world.count_player_buildings(player, 2, true),
            "8": world.count_player_buildings(player, 8, true),
            "9": world.count_player_buildings(player, 9, true),
            "13": world.count_player_buildings(player, 13, true),
            "15": world.count_player_buildings(player, 15, true),
            "16": world.count_player_buildings(player, 16, true),
            "17": world.count_player_buildings(player, 17, true),
            "75": world.count_player_buildings(player, 75, true),
        },
        // The building each figure's current job is ordered at (job target kind 2, INPUT-01-04):
        // the walk-to-attack-building order's target, by figure slot. A scenario proves a named
        // figure got the order on a named building through it (`job == 141` too).
        "attack_targets": world
            .figures()
            .filter(|(_, f)| f.job.target.kind == 2)
            .filter_map(|(i, f)| world.rts.records.get(&f.job.target.index).map(|r| (i, r)))
            .map(|(i, r)| {
                (
                    i.to_string(),
                    json!({"kind": r.kind, "owner": r.owner, "cell": cell_json(r.cell)}),
                )
            })
            .collect::<serde_json::Map<String, Value>>(),
        // The same record for the avatar, without a slot key: a scenario's order_attack can name
        // `hero` and then expect the building by kind, cell and owner.
        "hero_attack_target": world
            .figure(hero)
            .filter(|f| f.job.target.kind == 2)
            .and_then(|f| world.rts.records.get(&f.job.target.index))
            .map(|r| json!({"kind": r.kind, "owner": r.owner, "cell": cell_json(r.cell)})),
        "building_life": building_life,
        "fallen_count": world.rts.fallen_count,
        "fallen": world
            .rts
            .falling
            .keys()
            .filter_map(|b| {
                // A record already torn down keeps nothing; the count alone says it fell.
                world.rts.records.get(b).map(|r| {
                    json!({"building": b, "kind": r.kind, "cell": [r.cell.x, r.cell.y], "life": r.health, "angle": r.angle})
                })
            })
            .collect::<Vec<Value>>(),
        "buttons": game.rts_view().buttons.len(),
        // The detail window's title and state lines (a selected deposit's "Left: N").
        "panel_title": game.rts_view().title,
        "panel_lines": game.rts_view().lines.join("|"),
        // The selected building's kind and whether its rendered portrait is in (r48); a selected
        // monument or bindstone carries its engine object kind here and its own model's picture
        // (UI-01-R28-monsel-3).
        "building_kind": game.rts_view().building_kind,
        "building_picture": game.building_portrait_probe(),
        // The first command button's action picture (a bindstone's is the bind art, whoever
        // holds the stone).
        "claim_icon": game
            .rts_view()
            .buttons
            .first()
            .and_then(|b| b.action_icon)
            .map(|a| format!("{a:?}")),
        // Whether that button may be used (an unclaimed monument's: the claim test passes).
        "claim_enabled": game.rts_view().buttons.first().map(|b| b.enabled),
        "queue_portraits": game
            .rts_view()
            .monument
            .map_or(0, |p| p.queue.iter().filter(|q| q.portrait.is_some()).count()),
        "queue_icons": game
            .rts_view()
            .monument
            .map_or(0, |p| p.queue.iter().filter(|q| q.icon.is_some()).count()),
        "queue_cues": game
            .rts_view()
            .monument
            .map_or(0, |p| p.queue.iter().filter(|q| q.cue.is_some()).count()),
        // Every command button's state and the red lines its tooltip shows (UI-01-06).
        "commands": game
            .rts_view()
            .buttons
            .iter()
            .map(|b| {
                json!({
                    "action": format!("{:?}", b.action),
                    "enabled": b.enabled,
                    "alerts": b.alerts,
                    // The rendered face's side in texels (UI-01-120: the 128-texel atlas cell).
                    "portrait": b.portrait.as_ref().map(|p| p.width()),
                })
            })
            .collect::<Vec<_>>(),
        "worker_slots": game
            .worker_slots()
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| {
                s.map(|s| json!({"slot": slot, "race": s.race, "available": s.available, "selected": s.selected}))
            })
            .collect::<Vec<_>>(),
        "build_menu": build_menu,
        "army_level": world.army_level_of(player, 0),
        "army_limit": world.army_level_limit(
            player,
            own.and_then(|m| world.monument_slot_race(m)).unwrap_or(1),
        ),

        "army_cap": world.army_cap_of(player, 0),
        // The player's upgrade list (id -> flag, 0 pending, 1 learned) and the buildings'
        // running upgrades (RTS-01-37).
        "upgrades": world
            .rts
            .upgrades
            .get(&player)
            .map(|l| l.iter().map(|(id, f)| (id.to_string(), json!(f))).collect::<serde_json::Map<_, _>>())
            .unwrap_or_default(),
        "upgrading": world
            .rts
            .upgrading
            .iter()
            .map(|(b, u)| (b.to_string(), json!({"upgrade": u.upgrade, "ticks": u.ticks})))
            .collect::<serde_json::Map<_, _>>(),
        // The progress bar of the selected building's panel (percent).
        "panel_progress": game.rts_view().progress,
        // Every live figure's unit id of the player's, counted (a titan's or a swarm's spawn).
        "units_of": units_of,
        "hero_monument": world
            .rts
            .monuments
            .values()
            .find(|m| m.kind == 0x309 && m.owner == player)
            .map(|m| m.object),
        "stock": {
            "wood": stock.amount(0, sf_game::rts::good::WOOD),
            "stone": stock.amount(0, sf_game::rts::good::STONE),
            "iron": stock.amount(0, sf_game::rts::good::IRON),
            "food": stock.amount(0, sf_game::rts::good::FOOD),
            // The dark side's bank (trolls, orcs, dark elves; `side_of_race`).
            "food_dark": stock.amount(1, sf_game::rts::good::FOOD),
        },
    });
    // Outside the macro: its recursion limit is reached by the object above.
    // The ground click's dust puffs still playing (EFFECT-02-16, `Cursor`).
    // Whether each hover ring pulses (UI-01-294 categories 2/6/8/10, ringpulse).
    // The player's own bindstones (claimed excludes them; the start stone is the player's from
    // the game's start, CAMPAIGN-01-15).
    root["rts"]["bindstones"] = json!(bindstones);
    root["rts"]["hover_ring_pulses"] = json!(game.hover_ring_pulses());
    root["rts"]["click_dusts"] = json!(game.rts_click_dusts());
    root["rts"]["click_dust_count"] = json!(game.rts_click_dusts().len());
    root["rts"]["sunk_before_debris"] = json!(game.rts_sunk_before_debris());
    root["rts"]["building_ring"] = json!(game.selected_building_ring());
    // Whether the selected monument's or bindstone's own model is in the detail view
    // (UI-01-R28-monsel-3).
    root["rts"]["monument_picture"] = json!(game.monument_portrait_probe());
    // The name over what the pointer marks (UI-01-339).
    root["rts"]["hover_label"] = json!(game.hover_label_text());
    // The percent the rune-power sign shows, null where the view has no sign (UI-01-148).
    root["ui"]["rune_sign"] = json!(ui.and_then(|u| u.rune_sign(world, game.hero())));
    // The opacity of the marks that fade under the pointer, as the last frame drew them.
    let fade = game.highlight_marks();
    root["rts"]["hover_fade"] =
        json!({"rings": fade.rings, "bars": fade.bars, "names": fade.names});
    // The talk object the hover ring belongs to (UI-01-331).
    root["rts"]["hover_object"] = json!(game
        .hovered_map_object()
        .map(|(kind, cell)| json!({"kind": kind, "cell": [cell.x, cell.y]})));
    // Every monument slot: object id, kind, owner, engine race, and the worker and army counts
    // and caps the player holds for it (races12: the six-race HUD check).
    root["rts"]["monument_list"] = json!(world
        .rts
        .monuments
        .values()
        .map(|m| {
            let race = world.monument_slot_race(m).unwrap_or(0);
            let side = sf_game::rts::goods::side_of_race(race);
            json!({
                "object": m.object, "kind": m.kind, "owner": m.owner, "race": race,
                // The slot's power pair (0x00755030 / 0x00755040): the bar the monument window
                // shows; a claim moves the maximum, a blow the current (RTS-01-04/48/66).
                "power": m.power, "power_max": m.power_max,
                "workers": world.worker_count(m.owner, race),
                "worker_cap": world.worker_cap_of(m.owner, race),
                "army": world.army_count(m.owner, side),
                "army_cap": world.army_cap_of(m.owner, side),
            })
        })
        .collect::<Vec<_>>());
    // The seats' monuments re-kinded to their chosen races at load (FACTION-02-4).
    root["rts"]["rekinds"] = json!(world
        .rts
        .rekinds
        .iter()
        .map(|r| json!({"x": r.x, "y": r.y, "from": r.from, "to": r.to}))
        .collect::<Vec<_>>());
    // The race of the player's monument through the faction table (FACTION-01: a copied race's
    // monument kind names its own race), and the engine race whose tables it plays.
    let own_race = own.and_then(|m| world.monument_slot_race(m));
    root["rts"]["monument_race"] = json!(own_race);
    root["rts"]["monument_engine_race"] = json!(own_race.map(|r| world.engine_race(r)));
    // The player's produced army figures by unit id (out of the monument, alive).
    root["rts"]["army_units"] = json!(world
        .figures()
        .filter(|(_, f)| {
            f.owner == player
                && f.unit_id != 0
                && world.is_army_figure(f)
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        })
        .map(|(_, f)| f.unit_id)
        .collect::<Vec<u16>>());
    // The army unit ids whose drawn body is inside the window now (the capture camera's proof
    // that all kinds are on screen).
    root["rts"]["army_on_screen"] = json!(world
        .figures()
        .filter(|(_, f)| {
            f.owner == player
                && f.unit_id != 0
                && world.is_army_figure(f)
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        })
        .filter(|(i, _)| {
            game.figure_body_rect(*i, viewport)
                .is_some_and(|(x0, y0, x1, y1)| {
                    let w = viewport.0 as f32;
                    let h = viewport.1 as f32;
                    x1 > 0.0 && y1 > 0.0 && x0 < w && y0 < h
                })
        })
        .map(|(_, f)| f.unit_id)
        .collect::<Vec<u16>>());
    // The faction tables the player's monument race reads (FACTION-01): the engine race, and the
    // translations of the titan unit and the titan upgrade a copied faction carries.
    root["rts"]["faction"] = own_race.map_or(Value::Null, |race| {
        json!({
            "race": race,
            "engine_race": world.engine_race(race),
            "unit_11": world.engine_unit(11),
            "titan_unit": world.faction_unit(race, 1099),
            "upgrade_55": world.engine_upgrade(55),
            "titan_upgrade": world.faction_upgrade(race, 1),
            "advancement": world.faction_upgrade(race, 43),
            "units": world.rts.catalog.as_ref().map_or(0, |c| c.unit_engine.len()),
            "upgrades": world.rts.catalog.as_ref().map_or(0, |c| c.upgrade_engine.len()),
        })
    });
    // Every figure the player owns: unit id, figure race and job kind (a diagnostic for the
    // summon family probe below).
    root["rts"]["figures_all"] = json!(world
        .figures()
        .filter(|(_, f)| f.owner == player && !f.is_free())
        .map(|(i, f)| (i, f.unit_id, f.race, f.job.task, f.cell.x, f.cell.y))
        .collect::<Vec<_>>());
    // The player's summoned family figures (a titan, the swarm, a siege beast), by unit id and
    // the engine unit it plays: a summon's job kind is nothing, so `army_units` above does not
    // list it (FACTION-01 reads the family from the engine unit).
    root["rts"]["summon_units"] = json!(world
        .figures()
        .filter(|(_, f)| {
            f.owner == player
                && !f.is_free()
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        })
        .map(|(_, f)| (f.unit_id, world.engine_unit(f.unit_id)))
        .filter(|(_, engine)| {
            // The engine unit tables of the three summon families (0x006B3590, 0x006F6781,
            // 0x006F7599); the upgrade ids are a different numbering.
            use sf_game::rts::catalog::{SIEGE_CREATURES, SWARM_CREATURES, TITAN_CREATURES};
            TITAN_CREATURES
                .iter()
                .flat_map(|&(_, base, upgraded)| [base, upgraded])
                .any(|u| u == *engine)
                || SWARM_CREATURES.iter().any(|&(_, u)| u == *engine)
                || SIEGE_CREATURES.iter().any(|&(_, u)| u == *engine)
        })
        .collect::<Vec<(u16, u16)>>());
    // Each of the player's workers' race and the body item it wears (the chest slot): a
    // faction's worker wears its engine race's body (FACTION-01).
    root["rts"]["worker_bodies"] = json!(world
        .figures()
        .filter(|(i, f)| f.owner == player && world.is_worker(*i))
        .map(|(_, f)| {
            json!([
                f.race,
                f.equipment
                    .get(sf_game::rts::workers::BODY_SLOT)
                    .copied()
                    .unwrap_or(0)
            ])
        })
        .collect::<Vec<Value>>());
    // The plan row as the HUD draws it: the shown page's building types, and the page.
    root["rts"]["row"] = json!({
        "plans": game.ui().map(|u| u.row_plans()).unwrap_or_default(),
        "page": game.ui().map_or(0, |u| u.row_page()),
    });
    root["rts"]["banks"] = json!(world.rts.banks.get(&player).copied().unwrap_or(0));
    root["rts"]["loads"] = Value::Object(loads_by_kind);
    // Each of the player's buildings that takes workers, with its own economy state: the loads
    // waiting, the work flag and phase (`0x28` / flag 4, `0x25` / `0x20`; RTS-01-25,
    // RENDER-01-37) and its workers. Two food stores with one staffed must read one working and
    // one waiting with its loads kept: the state is per building (econ12).
    root["rts"]["econ"] = json!(world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.owner == player
            && sf_game::rts::construction::workplace(world.engine_building(r.kind)).is_some())
        .map(|(id, r)| {
            let d = world.building_data(*id);
            json!({
                "kind": r.kind,
                "cell": [r.cell.x, r.cell.y],
                "loads": d.loads,
                "working": r.flags & sf_game::rts::construction::building_flags::WORKING != 0,
                "workers": r.workers,
                "anim_start": d.anim_start,
                "anim_length": d.anim_length,
                "fed": d.fed,
            })
        })
        .collect::<Vec<Value>>());
    // The same state summed the way a scenario asserts it: how many of the player's workplaces
    // show work now, the loads waiting in the staffed ones and the loads waiting in the ones
    // nobody works (econ12: a staffed store must not work an unstaffed one's queue).
    let workplaces = || {
        world
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.owner == player && r.health > 0)
            .filter(|(_, r)| {
                sf_game::rts::construction::workplace(world.engine_building(r.kind)).is_some()
            })
    };
    root["rts"]["economy"] = json!({
        "working": workplaces()
            .filter(|(_, r)| r.flags & sf_game::rts::construction::building_flags::WORKING != 0)
            .count(),
        "staffed": workplaces().filter(|(_, r)| r.workers > 0).count(),
        "idle": workplaces().filter(|(_, r)| r.workers == 0).count(),
        "staffed_loads": workplaces()
            .filter(|(_, r)| r.workers > 0)
            .map(|(id, _)| u32::from(world.building_data(*id).loads))
            .sum::<u32>(),
        "idle_loads": workplaces()
            .filter(|(_, r)| r.workers == 0)
            .map(|(id, _)| u32::from(world.building_data(*id).loads))
            .sum::<u32>(),
    });
    root["rts"]["store_walks"] = Value::Object(store_walks);
    root["rts"]["carriers"] = json!(carriers);
    // The greyed ghosts of the waiting plans the last frame drew (render only).
    root["rts"]["plan_ghosts"] = json!(game.plan_ghosts_shown().len());
    root
}

/// The value at `path` (`hero.life`, `rts.stock.wood`, `figure.12.dead`, `selection.len`).
pub fn read(shell: &Shell, path: &str, frame: u64, viewport: (u32, u32)) -> Option<Value> {
    read_in(shell, path, frame, viewport, &mut None)
}

/// The whole probe tree (a live session's `snapshot`).
pub fn snapshot(shell: &Shell, frame: u64, viewport: (u32, u32)) -> Value {
    let mut root = root_json(shell, frame, viewport);
    root["errors"] = crate::ledger::errors_json(shell.game().and_then(|g| g.script()));
    root["cheats"] = crate::ledger::cheats_json();
    if let Some(map) = root.as_object_mut() {
        // The playtest's cheap observation keys; the heavy ones (`script.waits`,
        // `script.gates`) are read by path.
        for (k, v) in super::observe::light(shell) {
            map.entry(k).or_insert(v);
        }
    }
    root
}

/// [`read`] with a tree the caller keeps: the root tree is built once for the first path that needs
/// it and reused by the rest, so a request that reads many paths at one instant (a live session's
/// `read`) builds it once, not once per path (PLAYTEST-013).
pub fn read_in(
    shell: &Shell,
    path: &str,
    frame: u64,
    viewport: (u32, u32),
    tree: &mut Option<Value>,
) -> Option<Value> {
    // The playtest's observation keys (`quests.book`, `script.waits`, `figures.near`...): built
    // only when asked for (`scenario/observe.rs`).
    if let Some((value, used)) = super::observe::key(shell, path, viewport) {
        return descend(value, path.split('.').skip(used));
    }
    let mut parts = path.split('.');
    let first = parts.next()?;
    if first == "mp" {
        // The LAN lobby's state (MP-01-19), the lobby module's own probes.
        return crate::shell::lobby::probe(shell, parts);
    }
    let cur = if first == "errors" {
        // The session's error ledger (PLAYTEST-005): built on request, because it folds in the
        // script host's tallies (`crate::ledger`).
        crate::ledger::errors_json(shell.game().and_then(|g| g.script()))
    } else if first == "cheats" {
        crate::ledger::cheats_json()
    } else if first == "figure" {
        let slot: u16 = parts.next()?.parse().ok()?;
        figure_json(shell.game()?, slot)
    } else if first == "pick" {
        // `pick.X.Y`: what the game's pick names at a window pixel (`figure:7`, `building:123`,
        // `chest:2`, null for the ground), whether the UI owns the pixel and whether it is in the
        // window. Reading only: a scenario checks a player's click pixel against what is drawn.
        let x: f32 = parts.next()?.parse().ok()?;
        let y: f32 = parts.next()?.parse().ok()?;
        let game = shell.game()?;
        let at = (x, y);
        json!({
            "name": game.pick_name(at, viewport),
            "ui": game.pixel_over_ui(at, viewport),
            "in_window": x >= 0.0
                && y >= 0.0
                && x < viewport.0 as f32
                && y < viewport.1 as f32,
        })
    } else if first == "pickmap" {
        // `pickmap.N`: the pick against figure N's drawn body (the drawn centre, the posed mesh's
        // rectangle, a 4-px grid over it), so a scenario can tell a body a player can click from
        // a hit volume that misses the drawn body.
        let slot: u16 = parts.next()?.parse().ok()?;
        pickmap_json(shell.game()?, slot, viewport)
    } else if first == "object" {
        // `object.X.Y`.`field`: the map-object table's row on a cell.
        let x: u16 = parts.next()?.parse().ok()?;
        let y: u16 = parts.next()?.parse().ok()?;
        let game = shell.game()?;
        object_json(game.world_ref(), Cell::new(x, y))
    } else if first == "chest" {
        // `chest.X.Y`.`field`: the map chest on a cell, one row of `chests` (null when none).
        let x: u16 = parts.next()?.parse().ok()?;
        let y: u16 = parts.next()?.parse().ok()?;
        let root = tree.get_or_insert_with(|| root_json(shell, frame, viewport));
        let at = json!([x, y]);
        root.get("chests")?
            .as_array()?
            .iter()
            .find(|c| c.get("cell") == Some(&at))
            .cloned()
            .unwrap_or(Value::Null)
    } else if first == "drawn" {
        // `drawn.X.Y`: what the scene draws on a cell (r64): every object node whose label names
        // the cell, with the kind it carries, the mesh it draws and whether it is shown (a node
        // a script's change hid has the zero-scale transform). `visible` lists the shown ones'
        // kinds; a gate that is drawn twice or in the wrong state reads here.
        let x: u16 = parts.next()?.parse().ok()?;
        let y: u16 = parts.next()?.parse().ok()?;
        let cell = Cell::new(x, y);
        let live = shell.game()?.live_scene();
        let nodes: Vec<Value> = live
            .scene
            .nodes
            .iter()
            .filter_map(|n| {
                let (kind, at) = sf_render::objects::parse_object_label(&n.label)?;
                (at == cell).then(|| {
                    json!({
                        "kind": kind,
                        "mesh": live.scene.meshes.get(n.mesh).map(|m| m.name.clone()),
                        "shown": n.transform.0[1][1].abs() > 1e-6,
                    })
                })
            })
            .collect();
        let shown: Vec<Value> = nodes
            .iter()
            .filter(|n| n["shown"] == json!(true))
            .map(|n| n["kind"].clone())
            .collect();
        json!({"nodes": nodes, "visible": shown})
    } else if first == "texture_source" {
        // `texture_source.<stem>`: which source serves a texture the renderer asks for - the
        // run's mod set or only the install (MOD-02-56, the shell's own probe).
        let stem = parts.next()?;
        shell.texture_source_probe(stem)
    } else if first == "savefile" {
        // `savefile.NAME`: what a named save file is on disk (`quick` = the quicksave slot):
        // `exists`, `bytes` and `age_s` (seconds since it was written), so a scenario that
        // saved can prove the file is the new one and not an old leftover.
        let name = parts.next()?;
        let file = shell.named_save_path(name).ok();
        let meta = file.as_ref().and_then(|p| std::fs::metadata(p).ok());
        let age = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs());
        json!({"exists": meta.is_some(), "bytes": meta.as_ref().map_or(0, |m| m.len()), "age_s": age})
    } else if first == "route" {
        // `route.X1.Y1.X2.Y2`: whether the grid connects two cells (a closed gate severs the
        // road; an open one joins it again). `steps` is the route's length, null when there is
        // none.
        let num = |p: Option<&str>| p?.parse::<u16>().ok();
        let a = Cell::new(num(parts.next())?, num(parts.next())?);
        let b = Cell::new(num(parts.next())?, num(parts.next())?);
        let game = shell.game()?;
        let world = game.world_ref();
        let steps = sf_game::path::Search::new(&world.grid, |_| None).steps(a, b);
        json!({"open": steps.is_some(), "steps": steps})
    } else if first == "cell" {
        // `cell.X.Y`: one map cell's blocking, path bits and walk sector - the FIG-JOB-24 portal
        // sector test (`0x00726B30`) and the cell a walk reaches or cannot enter.
        let x: u16 = parts.next()?.parse().ok()?;
        let y: u16 = parts.next()?.parse().ok()?;
        let game = shell.game()?;
        let world = game.world_ref();
        let cell = Cell::new(x, y);
        let c = world.grid.cell(cell)?;
        json!({
            "x": x,
            "y": y,
            "sector": c.sector,
            "blocked": c.flags & sf_game::map::cell_flags::BLOCKED != 0,
            "passable": world.grid.passable(cell),
            "flags": c.flags,
            "path_bits": c.path_bits,
        })
    } else if first == "blocked" || first == "blockedcount" {
        // `blocked.X0.Y0.X1.Y1`: the cells of a rectangle (at most 32 by 32) a figure cannot
        // stand on, and the map objects among them; `blockedcount` only counts (`blocked.count`).
        // Reading only.
        let num = |p: Option<&str>| p?.parse::<i32>().ok();
        let (x0, y0) = (num(parts.next())?, num(parts.next())?);
        let (x1, y1) = (num(parts.next())?, num(parts.next())?);
        if x1 < x0 || y1 < y0 || x1 - x0 > 31 || y1 - y0 > 31 {
            return None;
        }
        let game = shell.game()?;
        let world = game.world_ref();
        let mut cells = Vec::new();
        let mut objects = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
                    continue;
                };
                let cell = Cell::new(cx, cy);
                if !world.grid.passable(cell) {
                    cells.push(cell_json(cell));
                }
                if let Some(o) = world.map_objects.at(cell) {
                    objects.push(json!({"cell": [cx, cy], "kind": o.kind}));
                }
            }
        }
        if first == "blockedcount" {
            return parts.next().is_none().then(|| json!(cells.len()));
        }
        json!({"cells": cells, "count": cells.len(), "objects": objects})
    } else if first == "flag" {
        // `flag.<name>`: one global script flag (`gfNAME`), 0 when the map never set it (the
        // `script.flags` map only holds the variables that exist).
        let name = parts.next()?;
        let game = shell.game()?;
        let value = game
            .script()
            .and_then(|api| api.global_flag(name))
            .unwrap_or(0);
        json!(value)
    } else if first == "hud"
        && matches!(
            path.split('.').nth(1),
            Some("resources" | "replaces" | "place")
        )
    {
        // The rest of `hud` (`mismatches`, `repaints`, `sweep`) is in the root tree.
        // `hud.resources`: the player's seven resource amounts as the HUD's bar reads them (the
        // same `GameUi::resources_of` that fills `HudState.resources`).
        let game = shell.game()?;
        let world = game.world_ref();
        let hero = game.hero();
        match parts.next()? {
            "resources" => json!(crate::ingame::GameUi::resources_of(world, hero)),
            "replaces" => json!(game.mod_ui_replaces()),
            // `hud.place.<element>`: `[x, y, w, h]` of an element of the mod's HUD document in the
            // last drawn frame (surface pixels), null while it is hidden.
            "place" => json!(game
                .mod_ui_place(parts.next()?)
                .map(|r| json!([r.x, r.y, r.w, r.h]))),
            _ => return None,
        }
    } else if first == "npcs" {
        // `npcs.<ids>`: a count over a list of npc ids (`3120-3143`, or `3120,3132`): how many
        // have a live figure, a dead one (corpse) or none at all, and the live ones' owners.
        // The per-tick `watch` of a wave (the cave orcs) reads this.
        let spec = parts.next()?;
        let game = shell.game()?;
        let world = game.world_ref();
        let (mut live, mut dead, mut gone) = (0usize, 0usize, 0usize);
        let mut owners = serde_json::Map::new();
        for range in spec.split(',') {
            let (lo, hi) = match range.split_once('-') {
                Some((a, b)) => (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?),
                None => {
                    let id = range.parse::<u32>().ok()?;
                    (id, id)
                }
            };
            for id in lo..=hi {
                match world.find_npc(id).and_then(|s| world.figure(s)) {
                    Some(f) if f.is_free() => gone += 1,
                    Some(f) if f.has_flag(figure_flags::DEAD) => dead += 1,
                    Some(f) => {
                        live += 1;
                        owners.insert(id.to_string(), json!(f.owner));
                    }
                    None => gone += 1,
                }
            }
        }
        json!({"live": live, "dead": dead, "gone": gone, "owners": owners})
    } else if first == "hero" {
        hero_tree(shell, viewport)?
    } else {
        tree.get_or_insert_with(|| root_json(shell, frame, viewport))
            .get(first)?
            .clone()
    };
    descend(cur, parts)
}

/// The rest of a dotted path inside a value: `len` of a list, map or text, a list index, a key.
fn descend<'a>(mut cur: Value, parts: impl Iterator<Item = &'a str>) -> Option<Value> {
    for part in parts {
        cur = match (&cur, part) {
            (Value::Array(a), "len") => json!(a.len()),
            (Value::Object(o), "len") if !o.contains_key("len") => json!(o.len()),
            (Value::String(s), "len") => json!(s.chars().count()),
            (Value::Array(a), i) => a.get(i.parse::<usize>().ok()?)?.clone(),
            (Value::Object(o), k) => o.get(k)?.clone(),
            _ => return None,
        };
    }
    Some(cur)
}

/// Compare a read value with a condition's; `Err` says why it could not be decided.
pub fn holds(have: Option<&Value>, cond: &Cond) -> bool {
    let Some(have) = have else {
        return false;
    };
    let as_f = |v: &Value| match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    };
    let as_s = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    match cond.cmp {
        Cmp::Eq | Cmp::Ne => {
            let same = match (as_f(have), as_f(&cond.value)) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => as_s(have) == as_s(&cond.value),
            };
            same == (cond.cmp == Cmp::Eq)
        }
        Cmp::Lt | Cmp::Le | Cmp::Gt | Cmp::Ge => match (as_f(have), as_f(&cond.value)) {
            (Some(a), Some(b)) => match cond.cmp {
                Cmp::Lt => a < b,
                Cmp::Le => a <= b,
                Cmp::Gt => a > b,
                _ => a >= b,
            },
            _ => false,
        },
        Cmp::Contains => match have {
            Value::Array(a) => a.contains(&cond.value),
            Value::String(s) => s.contains(&as_s(&cond.value)),
            _ => false,
        },
        Cmp::Lacks => match have {
            Value::Array(a) => !a.contains(&cond.value),
            Value::String(s) => !s.contains(&as_s(&cond.value)),
            _ => false,
        },
    }
}

// ----- targets ---------------------------------------------------------------------------------

fn on_screen(at: (f32, f32), viewport: (u32, u32), what: &str) -> Result<(f32, f32), String> {
    if at.0 >= 0.0 && at.1 >= 0.0 && at.0 < viewport.0 as f32 && at.1 < viewport.1 as f32 {
        Ok(at)
    } else {
        Err(format!(
            "{what} is off screen at ({:.0}, {:.0}) in a {}x{} window",
            at.0, at.1, viewport.0, viewport.1
        ))
    }
}

/// Whether the player's hero regards `other` as an enemy (the same faction table the game's own
/// right click consults; without it, unowned figures that are not story characters).
fn hostile(world: &sf_game::World, hero: u16, other: &sf_game::figure::Figure) -> bool {
    let Some(me) = world.figure(hero) else {
        return false;
    };
    match world.battle.as_ref() {
        Some(rules) => rules.hostile(me, other, |m| world.master_race(m), |o| world.clan_of(o)),
        None => other.owner == 0 && other.npc_id == 0,
    }
}

/// The figure slot a figure-like target means.
pub fn figure_of(game: &Game, target: &Target, vars: &Vars) -> Result<u16, String> {
    let world = game.world_ref();
    let hero = game.hero();
    let hero_cell = world
        .figure(hero)
        .map(|f| f.cell)
        .ok_or("the hero is gone")?;
    let player = world.figure(hero).map_or(1, |f| f.owner);
    if matches!(target, Target::Nearest(Who::Lootable)) {
        let catalog = world
            .loot
            .catalog
            .as_ref()
            .ok_or("the loot tables are not loaded")?;
        let with_loot: std::collections::BTreeSet<u16> = catalog.units_with_loot().collect();
        return world
            .figures()
            .filter(|(i, f)| {
                *i != hero
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && with_loot.contains(&f.unit_id)
                    && hostile(world, hero, f)
            })
            .min_by_key(|(i, f)| {
                let sure = catalog
                    .unit_slots(f.unit_id)
                    .iter()
                    .any(|s| s.first.1 >= 100);
                (!sure, crate::looting::octile(hero_cell, f.cell), *i)
            })
            .map(|(i, _)| i)
            .ok_or_else(|| "no enemy with a loot table in the world".to_string());
    }
    match target {
        Target::Figure(s) => Ok(*s),
        Target::Var(name) => vars
            .get(name)
            .copied()
            .ok_or_else(|| format!("${name} was never set by a `let`")),
        Target::Hero => Ok(hero),
        Target::Nearest(who) => world
            .figures()
            .filter(|(i, f)| {
                !f.is_free() && *i != hero && {
                    let dead = f.has_flag(figure_flags::DEAD);
                    match who {
                        Who::Hostile | Who::Lootable => !dead && hostile(world, hero, f),
                        Who::Corpse => dead && f.has_flag(figure_flags::HAS_LOOT),
                        Who::Ally => f.owner == player && !dead && !world.is_worker(*i),
                        Who::Neutral => f.owner != player && !dead && !hostile(world, hero, f),
                        Who::Worker => f.owner == player && !dead && world.is_worker(*i),
                        Who::FreeWorker => {
                            f.owner == player
                                && !dead
                                && world.is_worker(*i)
                                && f.job.task == sf_game::rts::task::WORKER
                        }
                        Who::Merchant => !dead && world.merchant_of_figure(*i).is_some(),
                        Who::RuneHero => {
                            f.owner == player && !dead && f.job.task == sf_game::heroes::KIND_HERO
                        }
                        Who::Npc(id) => !dead && f.npc_id == *id,
                    }
                }
            })
            .min_by_key(|(i, f)| (crate::looting::octile(hero_cell, f.cell), *i))
            .map(|(i, _)| i)
            .ok_or_else(|| format!("no {who:?} figure in the world")),
        Target::Summon(n) => world
            .figures()
            .filter(|(_, f)| {
                f.owner == player
                    && f.job.task == sf_game::figure::KIND_PET
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
            })
            .nth(*n)
            .map(|(i, _)| i)
            .ok_or_else(|| format!("no summoned creature #{n} in the world")),
        other => Err(format!("{other:?} is not a figure")),
    }
}

/// The map cell a world target names, for a `pan_to` that cannot project it (the target behind the
/// eye: [`Game::screen_of`] answers `None` there, and a scenario scrolls the view to a figure far
/// off the view - buildq20's worker on the owner's save). Screen targets (a HUD button, a pixel, a
/// site picked by its visibility) have no cell and answer `None`; their `pan_to` keeps failing as
/// before. An `at dx,dy` target asks its inner target.
pub fn target_cell(
    shell: &Shell,
    target: &Target,
    vars: &Vars,
    viewport: (u32, u32),
) -> Option<Cell> {
    let game = shell.game()?;
    let world = game.world_ref();
    let hero_cell = world
        .figure(game.hero())
        .map(|f| f.cell)
        .unwrap_or_default();
    let player = world.figure(game.hero()).map_or(1, |f| f.owner);
    match target {
        Target::At(inner, _, _) | Target::Body(inner) => target_cell(shell, inner, vars, viewport),
        Target::Cell(x, y) => Some(Cell::new(*x, *y)),
        Target::Computer(seat) => {
            let comp = game.computer()?;
            let seat = comp.seats.get(*seat)?;
            let owner = seat.setup.owner;
            // While a wave marches, centre on the wave's own figures (the brain's `wave`), so a
            // capture of the attack sees the marching group, not the home crew's midpoint. With
            // no marching wave, the whole live army (else the seat's home cell).
            let attacking = matches!(seat.brain.mode, sf_ai::ArmyMode::Attack { .. });
            let wave: &[u16] = if attacking { &seat.brain.wave } else { &[] };
            let centroid = |only_wave: bool| {
                let (mut sx, mut sy, mut n) = (0u64, 0u64, 0u32);
                for (i, f) in world.figures() {
                    let dead = f.has_flag(
                        sf_game::figure::figure_flags::DEAD
                            | sf_game::figure::figure_flags::RESERVED_ONLY,
                    );
                    if f.owner == owner
                        && f.unit_id != 0
                        && world.is_army_figure(f)
                        && !dead
                        && Some(i) != world.avatar_of(owner)
                        && (!only_wave || wave.contains(&i))
                    {
                        sx += u64::from(f.cell.x);
                        sy += u64::from(f.cell.y);
                        n += 1;
                    }
                }
                (n > 0).then(|| Cell::new((sx / u64::from(n)) as u16, (sy / u64::from(n)) as u16))
            };
            Some(
                centroid(!wave.is_empty())
                    .or_else(|| centroid(false))
                    .unwrap_or(seat.setup.home),
            )
        }
        Target::Army => {
            let (mut sx, mut sy, mut n) = (0u64, 0u64, 0u32);
            for (_, f) in world.figures() {
                let dead = f.has_flag(
                    sf_game::figure::figure_flags::DEAD
                        | sf_game::figure::figure_flags::RESERVED_ONLY,
                );
                if f.owner == player && f.unit_id != 0 && world.is_army_figure(f) && !dead {
                    sx += u64::from(f.cell.x);
                    sy += u64::from(f.cell.y);
                    n += 1;
                }
            }
            Some(if n == 0 {
                hero_cell
            } else {
                Cell::new((sx / u64::from(n)) as u16, (sy / u64::from(n)) as u16)
            })
        }
        Target::Figure(_)
        | Target::Var(_)
        | Target::Hero
        | Target::Nearest(_)
        | Target::Summon(_) => {
            let slot = figure_of(game, target, vars).ok()?;
            world.figure(slot).map(|f| f.cell)
        }
        Target::Monument => world
            .rts
            .monuments
            .values()
            .min_by_key(|m| sf_game::buildings::engine_distance(m.cell, hero_cell))
            .map(|m| m.cell),
        Target::Building(kind) | Target::BuildingBody(kind) => world
            .rts
            .records
            .values()
            .filter(|r| r.health > 0 && kind.is_none_or(|k| r.kind == k))
            .min_by_key(|r| {
                (
                    r.owner != player,
                    sf_game::buildings::engine_distance(r.cell, hero_cell),
                )
            })
            .map(|r| r.cell),
        Target::Site(kind) => best_site(game, *kind, viewport, false).map(|(cell, _)| cell),
        Target::Ground => None,
        Target::LastBindstone
        | Target::Resource(_)
        | Target::Chest
        | Target::Button(_)
        | Target::Hud(_)
        | Target::Group(_)
        | Target::HeroSlot(_)
        | Target::Rts(_)
        | Target::BuildMenu(_)
        | Target::BuildRace(_)
        | Target::BuildQueue(_)
        | Target::Loot(_)
        | Target::Trade(_)
        | Target::Options(_)
        | Target::Saveload(_)
        | Target::Charwin(_)
        | Target::Px(..)
        | Target::Canvas(..)
        | Target::Frac(..) => None,
    }
}

/// The item of each cell of a trade side's page, in cell order (`[]` when no window is open).
fn trade_cells(ui: Option<&super::super::ingame::GameUi>, side: sf_ui::TradeSide) -> Vec<Value> {
    let Some(ui) = ui else { return Vec::new() };
    (0..sf_ui::trade::PER_PAGE)
        .map(|cell| json!(ui.trade_cell_item(side, cell)))
        .collect()
}

/// Whether a target is a place in the world (it can be off screen).
fn in_world(target: &Target) -> bool {
    matches!(
        target,
        Target::Figure(_)
            | Target::Var(_)
            | Target::Hero
            | Target::Nearest(_)
            | Target::Summon(_)
            | Target::Body(_)
            | Target::Cell(..)
            | Target::Ground
            | Target::Monument
            | Target::Building(_)
            | Target::BuildingBody(_)
    )
}

/// Whether a click at `at`, or one pick reach (5 % of the window height) beside it, picks no
/// figure: a figure that walks a little between the aim and the press still misses it.
fn clear_of_figures(game: &Game, at: (f32, f32), viewport: (u32, u32)) -> bool {
    let r = viewport.1 as f32 * 0.05;
    [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)]
        .iter()
        .all(|(dx, dy)| !game.picks_figure((at.0 + dx, at.1 + dy), viewport))
}

/// The open ground nearest the middle of the view: the free, passable cell whose pixel is not
/// under the UI and picks no body (a figure, a building, a chest). A right click in the world that
/// needs no building site uses it (`rclick ground`: buildq20's queued-plan cancel, where the two
/// towers leave no hut site near the monument).
fn ground_pixel(game: &Game, viewport: (u32, u32)) -> Option<(f32, f32)> {
    let world = game.world_ref();
    let (cx, cy) = game.camera_cell();
    let centre = (viewport.0 as f32 / 2.0, viewport.1 as f32 * 0.4);
    let mut best: Option<(f32, (f32, f32))> = None;
    for dy in -16i32..=16 {
        for dx in -16i32..=16 {
            let (Ok(x), Ok(y)) = (u16::try_from(cx + dx), u16::try_from(cy + dy)) else {
                continue;
            };
            let cell = Cell::new(x, y);
            if !world.grid.passable(cell) {
                continue;
            }
            let Some(at) = game.screen_of_cell(cell, viewport) else {
                continue;
            };
            if at.0 < viewport.0 as f32 * 0.1
                || at.0 > viewport.0 as f32 * 0.9
                || at.1 < viewport.1 as f32 * 0.15
                || at.1 > viewport.1 as f32 * 0.7
                || game.pixel_over_ui(at, viewport)
                || game.picks_a_body(at, viewport)
            {
                continue;
            }
            let d = (at.0 - centre.0).hypot(at.1 - centre.1);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, at));
            }
        }
    }
    best.map(|(_, at)| at)
}

/// A window pixel for `target`; a place in the world must be on screen.
pub fn resolve(
    shell: &Shell,
    target: &Target,
    viewport: (u32, u32),
    vars: &Vars,
) -> Result<(f32, f32), String> {
    // A target with an `at dx,dy` offset: the inner target shifted in window pixels (the
    // grace-box proof clicks near, not on, a figure).
    if let Target::At(inner, dx, dy) = target {
        let (x, y) = resolve(shell, inner, viewport, vars)?;
        return Ok((x + dx, y + dy));
    }
    let at = locate(shell, target, viewport, vars)?;
    if in_world(target) {
        on_screen(at, viewport, &format!("{target:?}"))?;
    }
    Ok(at)
}

/// The angle the placement preview and command use for `kind` while its plan is chosen:
/// the player's start turn (`Game::placing_angle`, UI-01-98 / 0x00A379B0), else 0 (the
/// engine's command-row placement, RTS-01-15).
fn site_angle(game: &Game, kind: u8) -> u16 {
    if game.rts_placing() == Some(kind) {
        game.placing_angle()
    } else {
        0
    }
}

/// The ground within `click site`'s search (5 to 16 cells off the player's monument) nearest
/// that monument, whether or not the view shows it.
fn nearest_open_site(game: &Game, kind: u8) -> Option<Cell> {
    let world = game.world_ref();
    let hero = game.hero();
    let from = world.figure(hero).map(|f| f.cell).unwrap_or_default();
    let owner = world.figure(hero).map_or(1, |f| f.owner);
    let angle = site_angle(game, kind);
    let m = world.rts.monuments.values().min_by_key(|m| {
        (
            m.owner != owner,
            sf_game::buildings::engine_distance(m.cell, from),
        )
    })?;
    (-16i32..=16)
        .flat_map(|dy| (-16i32..=16).map(move |dx| (dx, dy)))
        .filter_map(|(dx, dy)| {
            Some(Cell::new(
                u16::try_from(i32::from(m.cell.x) + dx).ok()?,
                u16::try_from(i32::from(m.cell.y) + dy).ok()?,
            ))
        })
        .filter(|&c| {
            sf_game::buildings::engine_distance(c, m.cell) >= 5
                && world.site_terrain_blocker(kind, c, angle).is_none()
                && world.site_figure_on(kind, c, angle) != Some(hero)
        })
        .min_by_key(|&c| (sf_game::buildings::engine_distance(c, m.cell), c.y, c.x))
}

/// The site `click site KIND` aims at: the open ground nearest the middle of the view, at least
/// five cells off the nearest monument and well inside the window. With `terrain_only` the
/// figures standing on it do not count (they are stepped off by [`clear_site`]).
fn best_site(
    game: &Game,
    kind: u8,
    viewport: (u32, u32),
    terrain_only: bool,
) -> Option<(Cell, (f32, f32))> {
    let world = game.world_ref();
    let hero = game.hero();
    let from = world.figure(hero).map(|f| f.cell).unwrap_or_default();
    let owner = world.figure(hero).map_or(1, |f| f.owner);
    // The monument the player builds from is the *claimed* one: the map's ring decorations are
    // monuments too (Greyfell's four slots stand within a few cells of each other), and centring
    // the search on a decoration excluded the plot the tower could stand on (build_menu, r47).
    let nearest = |player_only: bool| {
        world
            .rts
            .monuments
            .values()
            .filter(|m| !player_only || m.owner == owner)
            .min_by_key(|m| sf_game::buildings::engine_distance(m.cell, from))
    };
    let m = nearest(true).or_else(|| nearest(false))?;
    let centre = (viewport.0 as f32 / 2.0, viewport.1 as f32 * 0.4);
    // A site a shift click queued is taken even though no building stands there yet (the queue
    // starts when workers are free): the next `click site` must not pick it again, or its plan is
    // dropped as blocked (build_menu's two queued towers, r47).
    let angle = site_angle(game, kind);
    let mut taken: BTreeSet<Cell> = BTreeSet::new();
    for q in game.build_queue() {
        let q_angle = site_angle(game, q.kind);
        for (dx, dy, _) in world.building_cells(q.kind, q_angle) {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(q.cell.x) + dx),
                u16::try_from(i32::from(q.cell.y) + dy),
            ) else {
                continue;
            };
            taken.insert(Cell::new(x, y));
        }
    }
    let mut best: Option<(f32, Cell, (f32, f32))> = None;
    for dy in -16i32..=16 {
        for dx in -16i32..=16 {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(m.cell.x) + dx),
                u16::try_from(i32::from(m.cell.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let queued = world
                .building_cells(kind, angle)
                .into_iter()
                .any(|(dx, dy, _)| {
                    match (
                        u16::try_from(i32::from(c.x) + dx),
                        u16::try_from(i32::from(c.y) + dy),
                    ) {
                        (Ok(x), Ok(y)) => taken.contains(&Cell::new(x, y)),
                        _ => false,
                    }
                });
            let open = if terrain_only {
                world.site_terrain_blocker(kind, c, angle).is_none()
                    && world.site_figure_on(kind, c, angle) != Some(hero)
            } else {
                world.site_free(kind, c, angle)
            };
            if queued || sf_game::buildings::engine_distance(c, m.cell) < 5 || !open {
                continue;
            }
            let Some(at) = game.screen_of_cell(c, viewport) else {
                continue;
            };
            // Well inside the window, clear of the bottom panel and the top bar, and **not under
            // the HUD or an open window**: the global build menu takes the right side of the
            // window, and a site under it cannot be clicked - the UI owns the pointer, so the
            // right click that takes a queued plan back never reached the world (buildq20).
            if at.0 < viewport.0 as f32 * 0.1
                || at.0 > viewport.0 as f32 * 0.9
                || at.1 < viewport.1 as f32 * 0.15
                || at.1 > viewport.1 as f32 * 0.7
                || game.pixel_over_ui(at, viewport)
            {
                continue;
            }
            let d = (at.0 - centre.0).hypot(at.1 - centre.1);
            if best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, c, at));
            }
        }
    }
    best.map(|(_, c, at)| (c, at))
}

/// Set the VIP flag on every figure of the player's side (`setup peace`): the engine's own
/// `SetNoFightFlagTrue` (0x006FCF14) on each of them. New figures are flagged by the next call.
/// Returns how many were flagged now.
/// `setup vip [on|off]` on the avatar: the engine's `SetNoFightFlagTrue/False` (`CGdsFigureSetVIP`
/// 0x008D3B70 -> the SetVIP command 0x006FCF14): forget the fights, then set or clear flag
/// 0x10000000. Returns the line the driver logs.
fn set_vip(world: &mut sf_game::World, figure: u16, on: bool) -> String {
    world.set_vip(figure, on);
    if on {
        "hero left alone by fights".to_string()
    } else {
        "the hero fights again (the VIP flag is cleared)".to_string()
    }
}

fn keep_peace_of(game: &mut Game) -> usize {
    let hero = game.hero();
    let world = game.world_for_script();
    let Some(player) = world.figure(hero).map(|f| f.owner) else {
        return 0;
    };
    let slots: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner == player && !f.is_free() && !f.has_flag(figure_flags::VIP))
        .map(|(slot, _)| slot)
        .collect();
    let mut n = 0;
    for slot in slots {
        // `set_vip` also makes the figure forget the fight it is in (0x006FCF14).
        world.set_vip(slot, true);
        n += 1;
    }
    n
}

/// The per-frame half of `setup peace`: a figure the player gains after the fixture (a worker out
/// of the monument's queue) is left alone from the next frame on.
pub fn keep_peace(shell: &mut Shell) -> Option<usize> {
    let game = shell.running_game_mut()?;
    Some(keep_peace_of(game))
}

/// `setup alone`: every living figure that is not the player's leaves the world.
fn keep_alone_of(game: &mut Game) -> usize {
    let hero = game.hero();
    let world = game.world_for_script();
    let Some(player) = world.figure(hero).map(|f| f.owner) else {
        return 0;
    };
    let others: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner != player && !f.is_free() && !f.has_flag(figure_flags::DEAD))
        .map(|(slot, _)| slot)
        .collect();
    for slot in &others {
        world.vanish(*slot);
    }
    others.len()
}

/// The per-frame half of `setup alone`.
pub fn keep_alone(shell: &mut Shell) -> Option<usize> {
    let game = shell.running_game_mut()?;
    Some(keep_alone_of(game))
}

/// Step the figures off the site `click site KIND` will aim at, when any stand on it (the
/// scripts' walkers are wherever their walk has got to; the fixture must not depend on that).
/// Returns a note for the log when one was moved.
pub fn clear_site(shell: &mut Shell, kind: u8, viewport: (u32, u32)) -> Option<String> {
    let game = shell.running_game_mut()?;
    // In a running session a window may not edit the shared world: moving figures aside here
    // would be a local change and desync the peers (net26_build, tick 64). The click still
    // places with the figures left where they are; the preview and placement allow them.
    if game.mp().is_some() {
        return None;
    }
    // A site keeps open ground all round (RTS-01-129), so the view may hold none:
    // the camera then looks at the nearest one the search would take.
    if best_site(game, kind, viewport, true).is_none() {
        let open = nearest_open_site(game, kind)?;
        game.centre_camera_on(open);
        game.refresh_view();
    }
    let (site, _) = best_site(game, kind, viewport, true)?;
    let angle = site_angle(game, kind);
    let world = game.world_for_script();
    let cells: Vec<Cell> = world
        .building_cells(kind, angle)
        .into_iter()
        .filter_map(|(dx, dy, _)| {
            Some(Cell::new(
                u16::try_from(i32::from(site.x) + dx).ok()?,
                u16::try_from(i32::from(site.y) + dy).ok()?,
            ))
        })
        .collect();
    let on: Vec<u16> = world
        .figures()
        .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD))
        .filter(|(_, f)| cells.contains(&f.cell))
        .map(|(slot, _)| slot)
        .collect();
    let mut moved = Vec::new();
    for slot in on {
        // The nearest free cell off the footprint, trying a side of it at a time.
        let spot = [(-6i32, 0i32), (7, 0), (0, -4), (0, 10)]
            .into_iter()
            .filter_map(|(dx, dy)| {
                let at = Cell::new(
                    u16::try_from(i32::from(site.x) + dx).ok()?,
                    u16::try_from(i32::from(site.y) + dy).ok()?,
                );
                Some(world.stand_near(slot, at))
            })
            .find(|spot| !cells.contains(spot))?;
        if let Some(f) = world.figure_mut(slot) {
            f.cell = spot;
            f.destination = spot;
        }
        moved.push(format!("{slot} to ({}, {})", spot.x, spot.y));
    }
    (!moved.is_empty()).then(|| {
        format!(
            "site ({}, {}) cleared: figures stepped aside: {}",
            site.x,
            site.y,
            moved.join(", ")
        )
    })
}

/// Where `target` is in window pixels, on screen or not.
pub fn locate(
    shell: &Shell,
    target: &Target,
    viewport: (u32, u32),
    vars: &Vars,
) -> Result<(f32, f32), String> {
    let game = shell.game();
    let need_game = || game.ok_or_else(|| "no game is running".to_string());
    match target {
        Target::At(inner, dx, dy) => {
            let (x, y) = locate(shell, inner, viewport, vars)?;
            Ok((x + dx, y + dy))
        }
        Target::Px(x, y) => Ok((*x, *y)),
        Target::Canvas(x, y) => Ok(canvas_to_window((*x, *y), viewport)),
        Target::Frac(x, y) => Ok((x * viewport.0 as f32, y * viewport.1 as f32)),
        Target::Figure(_)
        | Target::Var(_)
        | Target::Hero
        | Target::Nearest(_)
        | Target::Summon(_) => {
            let game = need_game()?;
            let slot = figure_of(game, target, vars)?;
            aim_at_figure(game, slot, viewport)
        }
        Target::Body(inner) => {
            let game = need_game()?;
            let slot = figure_of(game, inner, vars)?;
            // The middle of the posed mesh's window rectangle: what a player points at. (The
            // figure's `screen_of` point is a standing body's, and lies at one end of a corpse.)
            game.figure_body_rect(slot, viewport)
                .map(|(x0, y0, x1, y1)| ((x0 + x1) * 0.5, (y0 + y1) * 0.5))
                .ok_or_else(|| format!("figure {slot} has no drawn body on the screen"))
        }
        Target::LastBindstone => {
            let game = need_game()?;
            let (_, cell) = game
                .bindstones()
                .last()
                .copied()
                .ok_or_else(|| "the map has no bindstone".to_string())?;
            game.screen_of_cell(cell, viewport)
                .ok_or_else(|| "the bindstone has no screen position".to_string())
        }
        Target::Cell(x, y) => need_game()?
            .screen_of_cell(Cell::new(*x, *y), viewport)
            .ok_or_else(|| "the cell has no screen position".to_string()),
        Target::Computer(seat) => Err(format!(
            "computer {seat} is not a screen target (use pan_to computer {seat})"
        )),
        Target::Army => Err("army is not a screen target (use pan_to army)".to_string()),
        Target::Monument => {
            let game = need_game()?;
            let world = game.world_ref();
            let from = world
                .figure(game.hero())
                .map(|f| f.cell)
                .unwrap_or_default();
            let player = world.figure(game.hero()).map_or(1, |f| f.owner);
            // The player's own (non-bindstone) monument first, else the nearest to the hero. A
            // bindstone is no "own monument" here: the start stone belongs to the player since
            // CAMPAIGN-01-15 and would otherwise win over the monument the view shows (a
            // bindstone has its own window, not the production command row).
            let m = world
                .rts
                .monuments
                .values()
                .min_by_key(|m| {
                    (
                        m.owner != player || m.is_bindstone(),
                        sf_game::buildings::engine_distance(m.cell, from),
                    )
                })
                .ok_or("the map has no monument")?;
            // A left click on ground within 6 of a monument selects it, unless a figure (a corpse
            // with loot too) is under the pointer: aim at the nearest monument cell whose pixel
            // picks no figure, inside the view and above the bottom panel. Figures walk, so the
            // pixel keeps a margin of one pick reach around it.
            let (w, h) = (viewport.0 as f32, viewport.1 as f32);
            let mut cells: Vec<Cell> = (-4i32..=4)
                .flat_map(|dy| (-4i32..=4).map(move |dx| (dx, dy)))
                .filter_map(|(dx, dy)| {
                    let x = u16::try_from(i32::from(m.cell.x) + dx).ok()?;
                    let y = u16::try_from(i32::from(m.cell.y) + dy).ok()?;
                    Some(Cell::new(x, y))
                })
                .filter(|c| {
                    sf_game::buildings::engine_distance(*c, m.cell) <= 4
                        && world.rts.monument_at(*c) == Some(m.object)
                })
                .collect();
            cells.sort_by_key(|c| (sf_game::buildings::engine_distance(*c, m.cell), c.y, c.x));
            cells
                .into_iter()
                .filter_map(|c| game.screen_of_cell(c, viewport))
                .find(|at| {
                    at.0 > w * 0.1
                        && at.0 < w * 0.9
                        && at.1 > h * 0.1
                        && at.1 < h * 0.7
                        && clear_of_figures(game, *at, viewport)
                })
                .or_else(|| game.screen_of_cell(m.cell, viewport))
                .ok_or_else(|| "the monument has no screen position".to_string())
        }
        Target::Site(kind) => {
            let game = need_game()?;
            best_site(game, *kind, viewport, false)
                .map(|(_, at)| at)
                .ok_or_else(|| {
                    format!("no free, visible site for building {kind} near the nearest monument")
                })
        }
        Target::Ground => {
            let game = need_game()?;
            ground_pixel(game, viewport).ok_or_else(|| "no open ground in view".to_string())
        }
        Target::Resource(what) => {
            use sf_game::rts::Resource;
            let game = need_game()?;
            let want = match what.as_str() {
                "tree" => Resource::Tree,
                "stone" => Resource::Stone,
                other => return Err(format!("resource {other}? (tree or stone)")),
            };
            let centre = (viewport.0 as f32 / 2.0, viewport.1 as f32 * 0.4);
            game.world_ref()
                .rts
                .objects
                .resources
                .values()
                .filter(|o| Resource::of_type(o.kind) == Some(want))
                .filter_map(|o| game.screen_of_cell(o.cell, viewport))
                .filter(|at| {
                    at.0 > viewport.0 as f32 * 0.1
                        && at.0 < viewport.0 as f32 * 0.9
                        && at.1 > viewport.1 as f32 * 0.15
                        && at.1 < viewport.1 as f32 * 0.7
                })
                .min_by(|a, b| {
                    let da = (a.0 - centre.0).hypot(a.1 - centre.1);
                    let db = (b.0 - centre.0).hypot(b.1 - centre.1);
                    da.total_cmp(&db)
                })
                .ok_or_else(|| format!("no {what} on screen"))
        }
        Target::Chest => {
            let game = need_game()?;
            let centre = (viewport.0 as f32 / 2.0, viewport.1 as f32 * 0.4);
            let count = game.ui().map_or(0, |ui| ui.chests().len());
            for i in 0..count {
                eprintln!(
                    "debug chest {i}: screen={:?} viewport={viewport:?}",
                    game.chest_screen(i, viewport)
                );
            }
            (0..count)
                .filter_map(|i| game.chest_screen(i, viewport))
                .filter(|at| {
                    at.0 > viewport.0 as f32 * 0.1
                        && at.0 < viewport.0 as f32 * 0.9
                        && at.1 > viewport.1 as f32 * 0.15
                        && at.1 < viewport.1 as f32 * 0.7
                })
                .min_by(|a, b| {
                    let da = (a.0 - centre.0).hypot(a.1 - centre.1);
                    let db = (b.0 - centre.0).hypot(b.1 - centre.1);
                    da.total_cmp(&db)
                })
                .ok_or_else(|| "no chest on screen".to_string())
        }
        Target::BuildingBody(kind) => {
            let game = need_game()?;
            let world = game.world_ref();
            let from = world
                .figure(game.hero())
                .map(|f| f.cell)
                .unwrap_or_default();
            let player = world.figure(game.hero()).map_or(1, |f| f.owner);
            let (id, _) = world
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.health > 0 && kind.is_none_or(|k| r.kind == k))
                .min_by_key(|(i, r)| {
                    (
                        r.owner != player,
                        sf_game::buildings::engine_distance(r.cell, from),
                        **i,
                    )
                })
                .ok_or("no standing building of the kind")?;
            game.building_body_screen(*id, viewport)
                .ok_or_else(|| "the building's body is not in the scene".to_string())
        }
        Target::Building(kind) => {
            let game = need_game()?;
            let world = game.world_ref();
            let from = world
                .figure(game.hero())
                .map(|f| f.cell)
                .unwrap_or_default();
            let player = world.figure(game.hero()).map_or(1, |f| f.owner);
            // The player's building of the kind; none, another side's — the right click on an
            // enemy building has to reach it (COMBAT-01-14).
            let rec = world
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.health > 0 && kind.is_none_or(|k| r.kind == k))
                .min_by_key(|(i, r)| {
                    (
                        r.owner != player,
                        sf_game::buildings::engine_distance(r.cell, from),
                        **i,
                    )
                })
                .map(|(_, r)| r)
                .ok_or("no standing building of the kind")?;
            game.screen_of_cell(rec.cell, viewport)
                .ok_or_else(|| "the building has no screen position".to_string())
        }
        Target::Button(name) => {
            let want = name.to_ascii_lowercase();
            // `Answer(N)` / `AnswerN`: row N of the open dialog's answers (D1: the driver's
            // buttons were the shell screens' only, so an offered answer had no name).
            if let Some(n) = want.strip_prefix("answer") {
                let rows = need_game()
                    .ok()
                    .and_then(|game| game.ui())
                    .and_then(|ui| ui.dialog_view())
                    .map(|view| view.options.len());
                if let Some(rows) = rows {
                    let n: usize = n
                        .trim_matches(['(', ')'])
                        .parse()
                        .map_err(|_| format!("'{name}': Answer(N)"))?;
                    if n >= rows {
                        return Err(format!("no answer {n}: the dialog offers {rows}"));
                    }
                    return Ok(canvas_area_centre(
                        sf_ui::dialog::option_rect_area(n),
                        viewport,
                    ));
                }
            }
            // Blanks do not count (a scenario token has none: `Pick(Seat(2),1)`).
            let want = want.replace(' ', "");
            // The mods apply banner's buttons (MODREPO-01-122, -123): `click button Later`
            // and `click button RestartNow` hit the live bottom-band strip's rectangles.
            if shell.mods_banner().is_some() {
                let layout = crate::pending::ModsBannerLayout::for_viewport(viewport.0, viewport.1);
                let rect = match want.as_str() {
                    "later" => Some((layout.later.0, layout.top, layout.later.1, layout.height)),
                    "restartnow" => Some((
                        layout.restart.0,
                        layout.top,
                        layout.restart.1,
                        layout.height,
                    )),
                    _ => None,
                };
                if let Some((x, y, w, h)) = rect {
                    return Ok((x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0));
                }
            }
            let rect_of = |label: String, rect: sf_render::hud::Rect| {
                (label
                    .to_ascii_lowercase()
                    .replace(' ', "")
                    .starts_with(&want))
                .then_some(rect)
            };
            let mut found = None;
            let mut seen = Vec::new();
            // The Custom Campaigns screen is over the menu: its own buttons come first, so a
            // `Start` names PLAY and not the menu's `StartCampaign`.
            if let Some(custom) = shell.custom_screen() {
                for b in custom.tree().buttons() {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            // The LAN mod warning screen (owner 2026-12-20) is modal over everything below it.
            if let Some(lan) = shell.lanmods_tree() {
                for b in lan.buttons() {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            if let Some(menu) = shell.menu_tree() {
                for b in menu.buttons() {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            if let Some(creator) = shell.creator_screen() {
                for b in creator.tree().buttons() {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            if let Some(pregame) = shell.pregame_tree() {
                for b in pregame.buttons() {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            // The free-game screen's controls (the lobby's, MP-01-19); a disabled button is
            // not offered.
            if let Some(free) = shell.free_game_tree() {
                for b in free.buttons().filter(|b| b.is_enabled()) {
                    let action = b.action().map(|a| format!("{a:?}")).unwrap_or_default();
                    seen.push(action.clone());
                    found = found.or(rect_of(action, b.canvas_rect()));
                }
            }
            let r = found
                .ok_or_else(|| format!("no button '{name}' (screen has: {})", seen.join(", ")))?;
            Ok(canvas_area_centre((r.x, r.y, r.w, r.h), viewport))
        }
        Target::Hud(name) => {
            let want = name.to_ascii_lowercase();
            if want == "buildmenu" {
                // What the player clicks: the button under the race's own worker slot, and only
                // while it is shown (G4-NEW-3: the fixed human-race slot missed a free game's).
                let ui = need_game()?.ui().ok_or("hud BuildMenu: no HUD is up")?;
                if !ui.build_button_shown() {
                    return Err("hud BuildMenu: the build button is not shown (no worker)".into());
                }
                return Ok(canvas_area_centre(ui.build_button_area(), viewport));
            }
            // The control-group tabs and buttons (not part of `button_areas`: their visibility
            // follows the groups, INPUT-01-13).
            if let Some(n) = want.strip_prefix("groupdefine") {
                let n: usize = n.parse().map_err(|_| format!("'{name}': groupdefineN"))?;
                return Ok(canvas_area_centre(
                    sf_ui::hud::control_group_define(n),
                    viewport,
                ));
            }
            if let Some(n) = want.strip_prefix("groupselect") {
                let n: usize = n.parse().map_err(|_| format!("'{name}': groupselectN"))?;
                return Ok(canvas_area_centre(
                    sf_ui::hud::control_group_button(n),
                    viewport,
                ));
            }
            // `portraitN`: portrait cell N of the multi-selection panel.
            if let Some(n) = want.strip_prefix("portrait") {
                let n: usize = n.parse().map_err(|_| format!("'{name}': portraitN"))?;
                let count = need_game()?.ui().map_or(0, |u| u.selection_portraits());
                if n >= count {
                    return Err(format!("portrait {n}? the panel shows {count}"));
                }
                return Ok(canvas_area_centre(
                    sf_ui::hud::multi_cell(count, n),
                    viewport,
                ));
            }
            // `quickspellN`: cell N of the avatar's quick spell column (UI-01-58).
            if let Some(n) = want.strip_prefix("quickspell") {
                let n: usize = n.parse().map_err(|_| format!("'{name}': quickspellN"))?;
                return Ok(canvas_area_centre(
                    sf_ui::hud::quick_spell_cell(0, n),
                    viewport,
                ));
            }
            // `quickheroC_R`: cell R of the quick bar's hero column C (1..5; UI-01-69, UI-01-73).
            if let Some(rest) = want.strip_prefix("quickhero") {
                let bad = || format!("'{name}': quickheroC_R");
                let (c, r) = rest.split_once('_').ok_or_else(bad)?;
                let c: usize = c.parse().map_err(|_| bad())?;
                let r: usize = r.parse().map_err(|_| bad())?;
                return Ok(canvas_area_centre(
                    sf_ui::hud::quick_spell_cell(c, r),
                    viewport,
                ));
            }
            // `stripN`: button N of the command strip (Move, Attack, Patrol, Hold, Role; H10).
            if let Some(n) = want.strip_prefix("strip") {
                let n: usize = n.parse().map_err(|_| format!("'{name}': stripN"))?;
                return Ok(canvas_area_centre(
                    sf_ui::cmdstrip::strip_button(n),
                    viewport,
                ));
            }
            let all = sf_ui::hud::button_areas();
            let area = all
                .iter()
                .find(|(a, _)| format!("{a:?}").to_ascii_lowercase() == want)
                .map(|(_, area)| *area)
                .ok_or_else(|| {
                    format!(
                        "no HUD button '{name}' (have: {})",
                        all.iter()
                            .map(|(a, _)| format!("{a:?}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Group(n) => Ok(canvas_area_centre(sf_ui::hud::group_slot(*n), viewport)),
        Target::HeroSlot(n) => Ok(canvas_area_centre(sf_ui::hud::hero_slot(*n), viewport)),
        Target::Rts(name) => {
            let game = need_game()?;
            let view = game.rts_view();
            let want = name.to_ascii_lowercase();
            // `Queue(N)`: place N of the monument window's queue (0 the production in progress).
            if let Some(n) = want
                .strip_prefix("queue(")
                .and_then(|r| r.strip_suffix(')'))
                .and_then(|n| n.parse::<usize>().ok())
            {
                return Ok(canvas_area_centre(sf_ui::rtspanel::queue_area(n), viewport));
            }
            // `Confirm(OK)` / `Confirm(Cancel)`: the Abandon confirm's buttons (UI-01-118).
            if want == "confirm(ok)" || want == "confirm(cancel)" {
                return Ok(canvas_area_centre(
                    sf_ui::rtspanel::confirm_area(want == "confirm(ok)"),
                    viewport,
                ));
            }
            // `Slot(N)`: worker slot N over the selected building's picture (0x00A43510).
            if let Some(n) = want
                .strip_prefix("slot(")
                .and_then(|r| r.strip_suffix(')'))
                .and_then(|n| n.parse::<usize>().ok())
            {
                return Ok(canvas_area_centre(
                    sf_ui::rtspanel::worker_slot(n),
                    viewport,
                ));
            }
            // `Upgrade(N)`: the building upgrade with that id.
            let upgrade_id = want
                .strip_prefix("upgrade(")
                .and_then(|r| r.strip_suffix(')'))
                .and_then(|n| n.parse::<u16>().ok());
            let index = view
                .buttons
                .iter()
                .position(|b| {
                    upgrade_id.is_some_and(|id| {
                        matches!(b.action, sf_ui::rtspanel::RtsAction::Upgrade { upgrade, .. } if upgrade == id)
                    }) || format!("{:?}", b.action).to_ascii_lowercase() == want
                        || (want == "armylevel"
                            && matches!(b.action, sf_ui::rtspanel::RtsAction::ArmyLevel { .. }))
                })
                .ok_or_else(|| {
                    // A `place(k)` step for a plan the player's board does not hold: the engine's
                    // row draws a plan only while the board holds it (RTS-01-17), so there is no
                    // button to click and nothing on screen would answer. Naming that is the
                    // answer this step owes (pt-free6 F6-13: ten `Place(k)` steps armed nothing).
                    let place = want
                        .strip_prefix("place(")
                        .and_then(|r| r.strip_suffix(')'))
                        .and_then(|n| n.parse::<u8>().ok());
                    let held = game
                        .build_menu_view()
                        .entries
                        .iter()
                        .map(|e| e.kind)
                        .collect::<Vec<_>>();
                    if let Some(kind) = place.filter(|k| !held.contains(k)) {
                        return format!(
                            "the plan {kind} is not on the player's board (the board holds \
                             {held:?}); the command row cannot offer it"
                        );
                    }
                    format!(
                        "no RTS button '{name}' (panel '{}' has: {})",
                        view.title,
                        view.buttons
                            .iter()
                            .map(|b| format!("{:?}", b.action))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            let slot = if crate::ingame::planrow::needs_pages(&view.buttons) {
                // A worker's plan row shows eight plans a page and the driver has turned it to
                // the wanted plan's page (UI-01-127): the pixel is the plan's slot on that page.
                index % crate::ingame::planrow::PLAN_PAGE
            } else {
                index
            };
            Ok(canvas_area_centre(
                sf_ui::rtspanel::button_area(slot),
                viewport,
            ))
        }
        Target::BuildMenu(kind) => {
            let game = need_game()?;
            if !game.build_menu_open() {
                return Err(
                    "build menu: the menu is not open (a `hud BuildMenu` click opens it)".into(),
                );
            }
            let area = game
                .build_menu_area(*kind)
                .ok_or_else(|| format!("building {kind} is not in the build menu"))?;
            Ok(canvas_area_centre(area, viewport))
        }
        Target::BuildQueue(place) => {
            let menu = need_game()?.build_menu_view();
            let area = menu.queue_slot_area(*place).ok_or_else(|| {
                format!(
                    "the queue row has no place {place} (it holds {})",
                    menu.queue.len()
                )
            })?;
            Ok(canvas_area_centre(area, viewport))
        }
        Target::BuildRace(race) => {
            let menu = need_game()?.build_menu_view();
            let area = menu
                .tabs
                .iter()
                .position(|r| r == race)
                .and_then(|i| menu.tab_area(i))
                .ok_or_else(|| format!("race {race} has no button in the build menu"))?;
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Trade(part) => {
            let side = |s: &str| match s {
                "buy" => Ok(sf_ui::TradeSide::Merchant),
                "sell" => Ok(sf_ui::TradeSide::Backpack),
                other => Err(format!("'{other}' is not buy or sell")),
            };
            let words: Vec<&str> = part.split(' ').collect();
            let area = match words.as_slice() {
                ["sort"] => sf_ui::trade::sort_area(),
                ["stack", s, n] => {
                    sf_ui::trade::cell_area(side(s)?, n.parse().map_err(|_| "bad stack number")?)
                }
                // A stack by its item id (the bag's order is state, the item is game data):
                // `trade stack sell item 2107`.
                ["stack", s, "item", id] => {
                    let wanted = side(s)?;
                    let item: u16 = id.parse().map_err(|_| "bad item id")?;
                    let cell = need_game()?
                        .ui()
                        .and_then(|ui| ui.trade_cell_of(wanted, item))
                        .ok_or_else(|| format!("no stack of item {item} on the {s} side's page"))?;
                    sf_ui::trade::cell_area(wanted, cell)
                }
                ["tab", s, n] => {
                    sf_ui::trade::tab_area(side(s)?, n.parse().map_err(|_| "bad tab number")?)
                }
                ["arrow", "more"] => sf_ui::trade::arrow_area(true),
                ["arrow", "less"] => sf_ui::trade::arrow_area(false),
                ["button"] => sf_ui::trade::button_area(),
                ["close"] => sf_ui::questbook::CLOSE_AREA,
                _ => return Err(format!("unknown trade part '{part}'")),
            };
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Charwin(part) => {
            let words: Vec<&str> = part.split_whitespace().collect();
            let area = match words.as_slice() {
                ["page", name] => {
                    let page = sf_ui::Page::ALL
                        .iter()
                        .copied()
                        .find(|p| format!("{p:?}").eq_ignore_ascii_case(name))
                        .ok_or_else(|| format!("no character window page '{name}'"))?;
                    sf_ui::questbook::toggle_area(page)
                }
                ["sort"] => sf_ui::charwin::sort_area(),
                // The quest page's trash button (`<>btTrash`; ours shows the table's 0x1155
                // "Delete Quest" word alone there, UIG-10).
                ["trash"] => sf_ui::questbook::TRASH_AREA,
                // The two tab buttons (UIG-11): `tab active` / `tab solved`.
                ["tab", name] => {
                    let [active, solved] = sf_ui::questbook::tab_areas();
                    match *name {
                        "active" => active,
                        "solved" => solved,
                        other => return Err(format!("'{other}' is not active or solved")),
                    }
                }
                // `quest N` / `step N`: the N-th visible line of the quest list / detail column.
                [kind @ ("quest" | "step"), n] => shell
                    .game()
                    .and_then(|g| g.ui())
                    .and_then(|u| {
                        u.quest_row_area(*kind == "step", n.parse().ok()?)
                    })
                    .ok_or_else(|| format!("no quest page line '{part}'"))?,
                ["plus", n] => sf_ui::charwin::ability_plus_area(n.parse().map_err(|_| "bad line")?),
                ["ability", n] => {
                    sf_ui::charwin::ability_row_area(n.parse().map_err(|_| "bad line")?)
                }
                ["newability"] => sf_ui::charwin::new_ability_area(),
                ["autoset"] => sf_ui::charwin::auto_set_area(),
                ["train"] => sf_ui::charwin::train_area(),
                ["school", n] => sf_ui::charwin::pick_school_row(n.parse().map_err(|_| "bad row")?),
                ["spec", n] => sf_ui::charwin::pick_spec_row(n.parse().map_err(|_| "bad row")?),
                ["bag", n] => sf_ui::charwin::cell_area(n.parse().map_err(|_| "bad bag cell")?),
                ["char", n] => sf_ui::charwin::character_button_area(
                    n.parse().map_err(|_| "bad character button")?,
                ),
                ["doll", n] => sf_ui::charwin::doll_area(n.parse().map_err(|_| "bad doll slot")?)
                    .ok_or("no such doll slot")?,
                ["book", n] => sf_ui::charwin::book_area(n.parse().map_err(|_| "bad book cell")?),
                ["memory", n] => {
                    sf_ui::charwin::memory_area(n.parse().map_err(|_| "bad memory slot")?)
                }
                ["board", "building", n] => {
                    sf_ui::charwin::plan_board_area(n.parse().map_err(|_| "bad board cell")?, 0)
                }
                ["board", "unit", n] => {
                    sf_ui::charwin::plan_board_area(n.parse().map_err(|_| "bad board cell")?, 1)
                }
                ["rune", "hero", n] => sf_ui::charwin::rune_slot_area(
                    sf_game::heroes::BoardSlot::Hero(n.parse().map_err(|_| "bad hero place")?),
                ),
                ["rune", "worker", n] => sf_ui::charwin::rune_slot_area(
                    sf_game::heroes::BoardSlot::Worker(n.parse().map_err(|_| "bad race place")?),
                ),
                _ => {
                    return Err(format!(
                        "charwin '{part}': page NAME, sort, ability N, bag N, doll N, book N, memory N, board building|unit N, rune hero N or rune worker N"
                    ))
                }
            };
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Options(part) => {
            let window = shell.options_window().ok_or("no options dialog is open")?;
            // `slider N F`: the thumb's place at fraction F of the track of row N.
            let words: Vec<&str> = part.split_whitespace().collect();
            if let ["slider", n, f] = words.as_slice() {
                let a = window
                    .control_area(&format!("row {n}"))
                    .ok_or_else(|| format!("no row {n} on this page"))?;
                let f: f32 = f.parse().map_err(|_| "slider N FRACTION (0..1)")?;
                let travel = (a.2 as f32 - 6.0 - sf_ui::options::THUMB as f32).max(1.0);
                let x = a.0 as f32
                    + 3.0
                    + sf_ui::options::THUMB as f32 / 2.0
                    + travel * f.clamp(0.0, 1.0);
                return Ok(canvas_area_centre(
                    (x as i32, a.1 + a.3 as i32 / 2, 1, 1),
                    viewport,
                ));
            }
            let area = window.control_area(part).ok_or_else(|| {
                format!("no options control '{part}' (menu N, mode N, row N, entry N, slider N F, accept, back, reset, expand, ok, cancel)")
            })?;
            // A Mods-tab row scrolled out of view has an empty area: a click there would land at
            // the canvas' corner and do nothing without saying so.
            if area.2 == 0 || area.3 == 0 {
                return Err(format!(
                    "options control '{part}' is not in view (empty area): scroll to it first"
                ));
            }
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Saveload(part) => {
            let window = shell
                .save_load_window()
                .ok_or("no save/load window is open")?;
            // `label <text>`: the first game-save row (not a hero's) with that label, so a
            // scenario loads its own save, not whatever the folders list first.
            let by_label = part.strip_prefix("label ").map(|wanted| {
                window
                    .entries()
                    .iter()
                    .position(|r| !r.is_char && r.label == wanted)
                    .ok_or_else(|| format!("no save row labelled '{wanted}'"))
                    .and_then(|i| {
                        // The list shows a page: `row n` counts from the scroll position.
                        i.checked_sub(window.scroll_top())
                            .map(|n| format!("row {n}"))
                            .ok_or_else(|| {
                                format!("row {i} ('{wanted}') is above the page: wheel up first")
                            })
                    })
            });
            let part = match by_label {
                Some(row) => row?,
                None => part.clone(),
            };
            let area = window
                .control_area(&part)
                .ok_or_else(|| format!("no save/load control '{part}'"))?;
            Ok(canvas_area_centre(area, viewport))
        }
        Target::Loot(part) => {
            let area = if let Some(n) = part.strip_prefix("slot ") {
                sf_ui::charwin::loot_slot(n.parse().map_err(|_| "bad slot")?)
            } else {
                // The window's own hit test names the button: find its rectangle by scanning.
                let wanted = if part == "all" {
                    sf_ui::charwin::LootClick::All
                } else {
                    sf_ui::charwin::LootClick::Close
                };
                let (x0, y0, w, h) = sf_ui::charwin::LOOT_AREA;
                let mut hits = Vec::new();
                for y in y0..y0 + h as i32 {
                    for x in x0..x0 + w as i32 {
                        if sf_ui::CharWindow::loot_click(x, y, sf_ui::charwin::LOOT_SLOTS)
                            == Some(wanted)
                        {
                            hits.push((x, y));
                        }
                    }
                }
                let n = hits.len().max(1) as i32;
                let (sx, sy) = hits.iter().fold((0, 0), |a, p| (a.0 + p.0, a.1 + p.1));
                (sx / n, sy / n, 1, 1)
            };
            Ok(canvas_area_centre(area, viewport))
        }
    }
}

// ----- fixtures --------------------------------------------------------------------------------

/// Apply a fixture; the returned text goes to the log.
/// `setup spawn` of a unit whose row has no creature (`CreoID` 0, a monument's army unit):
/// the production's own body ([`sf_game::World::army_unit_preview`], which runs `army_figure` ->
/// [`sf_game::units::UnitCatalog::dress_army_unit`] around the race's worker-rune creature), the
/// race read from the unit's plan or the unit its advancement replaces
/// ([`sf_game::rts::RtsCatalog::army_unit_race`]). The figure is owned by `owner`, stands out on
/// `spot` idle as `World::spawn_unit`'s figures do, and an error names the unit when the tables
/// give it no race or the army table no body.
fn spawn_army_unit(
    world: &mut sf_game::World,
    unit: u16,
    spot: Cell,
    owner: u16,
) -> Result<u16, String> {
    let race = world
        .rts
        .catalog
        .as_ref()
        .and_then(|catalog| catalog.army_unit_race(unit))
        .ok_or_else(|| format!("unit {unit} cannot be created"))?;
    let mut figure = world
        .army_unit_preview(unit, race)
        .ok_or_else(|| format!("unit {unit} cannot be created"))?;
    // The production's figure waits inside its monument (`RESERVED_ONLY`, job 1, cell 0,0):
    // out here it takes the cell and stands idle (job 42), as a spawned figure does.
    figure.owner = owner;
    figure.cell = spot;
    figure.destination = spot;
    figure.flags &= !figure_flags::RESERVED_ONLY;
    let slot = world
        .free_slot()
        .ok_or_else(|| format!("unit {unit} cannot be created: no free figure slot"))?;
    world.insert(slot, figure);
    world.start_idle(slot);
    Ok(slot)
}

pub fn apply_setup(
    shell: &mut Shell,
    setup: &Setup,
    vars: &Vars,
    viewport: (u32, u32),
) -> Result<String, String> {
    if let Setup::ModsHotAdd(path) = setup {
        return shell.mods_hotadd_fixture(path);
    }
    if let Setup::ModsHotAddCleanup(path) = setup {
        return shell.mods_hotadd_cleanup(path);
    }
    if let Setup::LanMismatch(path) = setup {
        return shell.lan_mismatch_fixture(path);
    }
    if let Setup::LanFakeHost(port) = setup {
        return spawn_fake_lan_host(*port);
    }
    if let Setup::LanGames(n) = setup {
        return shell.lan_games_fixture(*n);
    }
    if matches!(setup, Setup::HudSweep) {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let sweep = game.hud_selfcheck(viewport.0, viewport.1);
        return Ok(format!(
            "HUD pointer sweep: {} frames ({} with a quest step's text under the pointer), {} pixels differ from a full repaint",
            sweep.frames, sweep.quest_hover_frames, sweep.mismatches
        ));
    }
    if let Setup::PendingUpdate(tag) = setup {
        shell.pending_fixture(tag)?;
        return Ok(format!("pending update {tag} written for the session"));
    }
    if let Setup::PendingAutomatic(on) = setup {
        shell.pending_set_automatic(*on);
        return Ok(format!(
            "automatic program updates {}",
            if *on { "on" } else { "off" }
        ));
    }
    if matches!(setup, Setup::ReloadSettings) {
        shell.reload_settings();
        return Ok("settings read again from the file".to_string());
    }
    if let Setup::Facial(mode) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        game.set_facial_mode(*mode);
        return Ok(format!(
            "facial animation {}",
            ["off", "basic", "full"]
                .get(usize::from(*mode))
                .unwrap_or(&"full")
        ));
    }
    if let Setup::FaceView(at) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let target = match at {
            None => None,
            Some((super::script::FaceTarget::Figure(0), ..)) => Some(game.hero()),
            Some((super::script::FaceTarget::Figure(slot), ..)) => Some(*slot),
            Some((super::script::FaceTarget::Unit(unit), ..)) => Some(
                game.face_figure_of_unit(*unit)
                    .ok_or_else(|| format!("no figure of unit {unit}"))?,
            ),
        };
        let view = match (at, target) {
            (Some((_, distance, turn, drop)), Some(slot)) => game
                .face_view(Some(slot), *distance, *turn)
                .map(|[a, up, b, x, head, y]| [a, up - drop, b, x, head - drop, y]),
            _ => None,
        };
        game.set_face_eye(view);
        game.set_face_focus(target.filter(|_| view.is_some()));
        super::set_view(view);
        return Ok(format!("capture camera on figure {target:?}: {view:?}"));
    }
    if let Setup::FaceForce(held) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        game.force_face(*held);
        if held.is_none() {
            game.force_face_shapes(&[])?;
        }
        return Ok(format!("avatar face held at {held:?}"));
    }
    if let Setup::FaceShapes(shapes) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        game.force_face_shapes(shapes)?;
        return Ok(format!("head shapes held at {shapes:?}"));
    }
    if let Setup::FaceHead(target, on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let slot = match target {
            super::script::FaceTarget::Figure(0) => game.hero(),
            super::script::FaceTarget::Figure(slot) => *slot,
            super::script::FaceTarget::Unit(unit) => game
                .face_figure_of_unit(*unit)
                .ok_or_else(|| format!("no figure of unit {unit}"))?,
        };
        game.face_want_head(slot, *on);
        return Ok(format!("figure {slot} modelled head wanted: {on}"));
    }
    if let Setup::FaceSay(tag) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        // The capture camera's figure speaks the clip: the shell plays it as a speech line and
        // tells the face director, which gives it to that figure.
        let slot = game
            .face_focus()
            .ok_or("face_say needs a face_view first")?;
        game.face_say_next(slot);
        let line = sf_scriptapi::cutscene::CutLine {
            tick: 0,
            // The avatar's lines are in its voice bank, everyone else's in the speech folder;
            // npc 0 is the avatar (`crate::cutscene::apply_event`).
            npc: if slot == game.hero() { 0 } else { u32::MAX },
            slot: Some(slot),
            tag: tag.clone(),
            text: String::new(),
            colour: 0,
            until: u64::MAX,
        };
        let ui = game.ui_mut().ok_or("no game interface")?;
        ui.cutscene_event(&sf_scriptapi::cutscene::CutsceneEvent::Line(line), "");
        return Ok(format!("figure {slot} speaks {tag}"));
    }
    if let Setup::FreeGame(on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        game.world_for_script().set_free_game(*on);
        return Ok(if *on {
            "the session is a free game: a true AI player can be chosen".to_string()
        } else {
            "the session is the campaign: the conventional AI only".to_string()
        });
    }
    if let Setup::Flag(name, on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let script = game
            .script_mut()
            .ok_or("flag: the map runs without a script host")?;
        // The helper's name convention: `SetGlobalFlagTrue{Name = "X"}` writes `gfX`
        // (GdsVariables.lua CreateGlobalFlagName, CAMPAIGN-CHAIN).
        let key = format!("gf{name}");
        script.set_global_flag(&key, *on);
        return Ok(format!("global flag {key} = {on}"));
    }
    if let Setup::Variable(name, on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let script = game
            .script_mut()
            .ok_or("variable: the map runs without a script host")?;
        // The name is taken verbatim, no helper prefix (a raw variable; the flag helpers'
        // `gf` prefix is `setup flag`).
        script.set_global_flag(name, *on);
        return Ok(format!("global variable {name} = {on}"));
    }
    if let Setup::ScriptAction(action) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let platform = game.world_ref().platform;
        let script = game
            .script_mut()
            .ok_or("script_action: the map runs without a script host")?;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("scenarioAction{n}");
        for line in [
            format!(
                r#"{name}m = GdsMain:CreateStateMachine("_NPC_{name}", {platform}, {}, 0, 0)"#,
                4900 + n
            ),
            format!(r#"{name}a = {name}m:CreateState("a")"#),
            format!(r#"{name}b = {name}m:CreateState("b")"#),
            format!(r#"{name}t = {name}a:CreateTransition("t", {name}b)"#),
            format!(r#"{name}t:AddAction({action})"#),
        ] {
            script
                .eval(&line)
                .map_err(|e| format!("script_action: {e:?}"))?;
        }
        return Ok(format!("script action {action}"));
    }
    if let Setup::SelectMonument(object) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let cell = game
            .world_ref()
            .rts
            .monuments
            .get(object)
            .map(|m| m.cell)
            .ok_or_else(|| format!("select_monument {object}: no monument of that object id"))?;
        game.select_monument(Some(*object));
        return Ok(format!(
            "monument {object} at ({}, {}) selected as a click selects it",
            cell.x, cell.y
        ));
    }
    if let Setup::SelectBuilding(kind) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let player = game
            .world_ref()
            .figure(hero)
            .ok_or("the hero is gone")?
            .owner;
        let index = game
            .world_ref()
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.owner == player && r.kind == *kind && r.health > 0)
            // A finished one first; a site only when nothing of the kind is finished.
            .min_by_key(|(i, r)| (!r.is_complete(), **i))
            .map(|(i, _)| *i);
        let Some(index) = index else {
            return Err(format!(
                "select_building {kind}: no building of that kind stands for player {player}"
            ));
        };
        game.select_building(Some(index));
        return Ok(format!("building {index} (kind {kind}) selected"));
    }
    if let Setup::ArmyLevel(level) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let world = game.world_for_script();
        let player = world.figure(hero).ok_or("the hero is gone")?.owner;
        let race = world.player_race(player).unwrap_or(1);
        let side = sf_game::rts::goods::side_of_race(race);
        let mut bought = Vec::new();
        for want in 1..=*level {
            if !world.buy_army_level(player, side, want) {
                break;
            }
            bought.push(want);
        }
        return Ok(format!(
            "army level of player {player} (side {side}): {:?} bought, now {} of cap {}",
            bought,
            world.army_level_of(player, side),
            world.army_cap_of(player, side)
        ));
    }
    if let Setup::Counter(name, value) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let script = game
            .script_mut()
            .ok_or("counter: the map runs without a script host")?;
        // `IncreaseGlobalCounter` writes `gcNAME` in the script's variable database; the action
        // is run through a one-shot state machine so the pump performs it the way it performs
        // the scripts' own.
        let machine = format!("_counter_{name}");
        for src in [
            format!("{machine} = GdsMain:CreateStateMachine(\"{machine}\", 0, 0, 0, 0)"),
            format!("{machine}_s = {machine}:CreateState(0, \"s\")"),
            format!("{machine}_t = {machine}_s:CreateTransition(\"go\", {machine}_s)"),
            format!(
                "{machine}_t:AddAction(CGdsDbVariableSet:new(\"gc{name}\", GlobalVariable, {value}))"
            ),
        ] {
            script
                .eval(&src)
                .map_err(|e| format!("counter {name}: {e}"))?;
        }
        return Ok(format!(
            "the script sets gc{name} = {value} (one-shot machine, fires on the next pump)"
        ));
    }
    if let Setup::Points(stat, ability) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let owner = game
            .world_ref()
            .figure(hero)
            .ok_or("the hero is gone")?
            .owner;
        let world = game.world_for_script();
        let mut progress = world
            .xp
            .hero(owner)
            .ok_or_else(|| format!("points: owner {owner} has no hero progress"))?;
        let (was_stat, was_ability) = (progress.stat_points, progress.ability_points);
        progress.stat_points = *stat;
        progress.ability_points = *ability;
        world.xp.set_hero(owner, progress);
        return Ok(format!(
            "hero points of owner {owner}: stat {was_stat} -> {stat}, ability {was_ability} -> {ability}"
        ));
    }
    if let Setup::Memory(items) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let world = game.world_for_script();
        let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
        for (slot, item) in items.iter().enumerate().take(memory.len()) {
            memory[slot] = *item;
        }
        world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, Some(hero), memory);
        return Ok(format!("spell memory set to items {items:?}"));
    }
    if let Setup::LearnUpgrade(id) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let world = game.world_for_script();
        let player = world.figure(hero).ok_or("the hero is gone")?.owner;
        world
            .rts
            .upgrades
            .entry(player)
            .or_default()
            .insert(*id, sf_game::rts::upgrades::LEARNED);
        return Ok(format!("upgrade {id} learned for player {player}"));
    }
    if let Setup::Producers(n) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let world = game.world_for_script();
        let player = world.figure(hero).ok_or("the hero is gone")?.owner;
        let race = world.player_race(player).unwrap_or(1);
        // The production workers the engine raises when a worker starts at a production building
        // (0x006EDA00): the walk does not staff the buildings it stands up, so the counts a unit's
        // goods ask for (UnitRequirements, 0x00702310) are given directly.
        for category in 0..4u8 {
            world
                .rts
                .production_workers
                .insert((player, race, category), *n);
        }
        return Ok(format!(
            "{n} production worker(s) per category for player {player}, race {race}"
        ));
    }
    if let Setup::QueueUnit(object, unit, n) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let world = game.world_for_script();
        let owner = world
            .rts
            .monuments
            .get(object)
            .map(|m| m.owner)
            .ok_or_else(|| format!("no slot {object}"))?;
        for _ in 0..*n {
            world
                .queue_production(owner, *object, sf_game::rts::ProductionItem::Unit(*unit))
                .map_err(|e| format!("queue_unit {unit} at {object}: {e:?}"))?;
        }

        return Ok(format!(
            "{n} x unit {unit} queued at {object} for owner {owner}"
        ));
    }
    if let Setup::PlayerFlag(name, on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let script = game
            .script_mut()
            .ok_or("player_flag: the map runs without a script host")?;
        let key = format!("pf{name}");
        script.set_player_flag(&key, *on);
        return Ok(format!("player flag {key} = {on}"));
    }
    if let Setup::StrikeNpc(npc_id) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let world = game.world_for_script();
        let slot = world
            .figures()
            .find(|(_, f)| f.npc_id == *npc_id && !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|(i, _)| i);
        let Some(slot) = slot else {
            // A spawned figure appears on its own poll; a scenario waits and strikes again.
            return Ok(format!(
                "strike_npc {npc_id}: no live figure carries that npc id yet"
            ));
        };
        world.deal_damage(0, slot, 0x7FFF);
        let dead = world
            .figure(slot)
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD));
        return Ok(format!(
            "strike_npc {npc_id}: figure {slot} struck dead: {dead}"
        ));
    }
    if let Setup::Block(x0, y0, x1, y1) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let world = game.world_for_script();
        let (lo, hi) = (
            Cell::new(*x0.min(x1), *y0.min(y1)),
            Cell::new(*x0.max(x1), *y0.max(y1)),
        );
        let mut marked = 0u32;
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let cell = Cell::new(x, y);
                if let Some(c) = world.grid.cell(cell).copied() {
                    world.grid.set_dynamic(
                        cell,
                        c.flags | sf_game::map::cell_flags::BLOCKED,
                        c.sector,
                        c.path_bits,
                    );
                    marked += 1;
                }
            }
        }
        world.blocking_changed(lo, hi);
        return Ok(format!("{marked} cells blocked ({x0},{y0})-({x1},{y1})"));
    }
    if let Setup::Object(x, y, kind, angle) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let world = game.world_for_script();
        let cell = Cell::new(*x, *y);
        let before = world.map_objects.at(cell).map(|o| o.kind);
        if !world.change_map_object(cell, *kind, *angle) {
            return Err(format!(
                "object: no changeable map object at ({x}, {y}) for kind {kind}"
            ));
        }
        return Ok(format!(
            "ChangeObject({x}, {y}) {before:?} -> {kind}{}",
            angle.map(|a| format!(", angle {a}")).unwrap_or_default()
        ));
    }
    if let Setup::EmptyChest(x, y) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let cell = Cell::new(*x, *y);
        let chest = game
            .ui()
            .and_then(|ui| ui.chests().iter().find(|c| c.cell == cell).cloned())
            .ok_or_else(|| {
                format!(
                    "empty_chest: no chest at ({x}, {y}) (ui attached: {}, chests: {})",
                    game.ui().is_some(),
                    game.ui().map_or(0, |ui| ui.chests().len())
                )
            })?;
        let hero = game.hero();
        let owner = game
            .world_ref()
            .figure(hero)
            .map(|f| f.owner)
            .ok_or("the hero is gone")?;
        let world = game.world_for_script();
        let items = world.loot.chest_items(chest.handle).unwrap_or(&[]).to_vec();
        // The loot window's transfer (`chest_give`): the scroll replacement, then the inventory.
        let taken = world.loot_replacement(owner, &items);
        let mut inventory = world.loot.inventory(owner).cloned().unwrap_or_default();
        for item in &taken {
            let stackable = world
                .loot
                .catalog
                .as_ref()
                .and_then(|c| c.item(*item))
                .is_some_and(|i| i.flags & sf_game::loot::item_flags::STACKABLE != 0);
            inventory.add(*item, 1, stackable);
        }
        world.loot.set_inventory(owner, inventory);
        world.loot.empty_chest(chest.handle);
        return Ok(format!(
            "chest {} at ({x}, {y}) emptied: {} item(s) to the hero",
            chest.handle,
            taken.len()
        ));
    }
    if let Setup::ColdEmptyChest(x, y) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let cell = Cell::new(*x, *y);
        let handle = game
            .ui()
            .and_then(|ui| {
                ui.chests()
                    .iter()
                    .find(|c| c.cell == cell)
                    .map(|c| c.handle)
            })
            .ok_or_else(|| format!("cold_empty_chest: no chest at ({x}, {y})"))?;
        // Empty, but never seen holding loot: the chest whose table rolled nothing at load.
        game.cold_empty_chest(handle);
        return Ok(format!(
            "chest {handle} at ({x}, {y}) reads empty and never held loot: its lid stays shut"
        ));
    }
    if let Setup::Computer(owner, race, x, y, difficulty) = setup {
        let kit = shell.plan_kit();
        // The seat starts as the free game starts one: its multiplayer hero's plan and rune
        // boards (AI-02-13b), so a non-human seat has plans to build and train from.
        let boards = shell.computer_seat_boards(*owner);
        let rts = shell.rts_tables();
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let world = game.world_for_script();
        // A map started as a campaign carries its RTS objects but not the tables a build order
        // needs (`RTS-01`): the seat would queue workers at its monument and never place a hut.
        if world.rts.catalog.is_none() {
            if let Some((catalog, feet)) = rts {
                world.rts.catalog = Some(catalog);
                if world.rts.footprints.is_none() {
                    world.rts.footprints = feet;
                }
            }
        }
        let cell = Cell::new(*x, *y);
        if world.grid.cell(cell).is_none() || *owner == 0 {
            return Err(format!(
                "computer: owner {owner} at ({x}, {y}) is not a seat"
            ));
        }
        let units = world
            .units
            .clone()
            .ok_or("computer: the world has no unit table for the avatar")?;
        // The avatar is placed as the free game places a computer seat's (`add_free_game_players`,
        // CAMPAIGN-01-14): a start point is often a rune stone's own cell, where a figure can
        // never walk, so the free-place search (0x0074E9A0, range {0, 10}) puts it beside it.
        // The seat's home stays the start point.
        let at = world
            .free_standing_near(cell, 0, world.rules.bind_search_radius)
            .unwrap_or(cell);
        let mut avatar = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
        avatar.owner = *owner;
        avatar.cell = at;
        avatar.destination = at;
        let slot = world
            .free_slot()
            .ok_or("computer: the figure table is full")?;
        world.insert(slot, avatar);
        world.start_idle(slot);
        match boards {
            Some((plans, runes)) => {
                world.apply_plan_kit(*owner, &plans);
                world.start_rune_board(*owner, &runes);
            }
            None => {
                if let Some(kit) = kit {
                    world.apply_plan_kit(*owner, &kit);
                }
            }
        }
        // The seat table keeps it for a save (a free game's session).
        world.set_free_game(true);
        world.add_computer_seat(*owner, *race, cell, difficulty.level());
        // As the free game's loader does (`add_free_game_players`): every seat's player is bound
        // to its own start point, so a death with no claimed stone returns its avatar there.
        if world.bind_points_of(*owner).is_empty() {
            let point = sf_game::BindPoint::at(world.map_number(), cell);
            world.activate_bind_point_for(*owner, point);
        }
        game.add_computer(sf_ai::SeatSetup {
            owner: *owner,
            race: *race,
            home: cell,
            difficulty: *difficulty,
            control_avatar: true,
        });
        return Ok(format!(
            "owner {owner} is a {} computer player (race {race}) at ({x}, {y}), its avatar {slot} at ({}, {})",
            difficulty.name(),
            at.x,
            at.y
        ));
    }
    if let Setup::AiWalk(difficulty) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        let hero = game.hero();
        let cell = game
            .world_ref()
            .figure(hero)
            .map(|f| f.cell)
            .ok_or("aiwalk: the map has no hero")?;
        let race = sf_ai::home_race(game.world_ref(), cell).unwrap_or(1);
        // Mark the scripted objects the player can talk to (INPUT-01-07).
        let dialogs = game
            .script()
            .map(|s| sf_walk::order::dialog_objects(&s.model()));
        if let Some(dialogs) = dialogs {
            game.world_for_script().map_objects.mark_dialogs(&dialogs);
        }
        // The RTS seat runs the economy, army and hero summons but not the avatar (H15); the
        // campaign start already applied the plan board and the rune board.
        game.add_computer(sf_ai::SeatSetup {
            owner: sf_game::avatar::HERO_OWNER,
            race,
            home: cell,
            difficulty: *difficulty,
            control_avatar: false,
        });
        let chests: Vec<sf_walk::plan::Chest> = game
            .ui()
            .map(|ui| {
                ui.chests()
                    .iter()
                    .map(|c| sf_walk::plan::Chest {
                        handle: c.handle,
                        object: c.object,
                        cell: c.cell,
                    })
                    .collect()
            })
            .unwrap_or_default();
        game.set_aiwalk(crate::aiwalk::AutoPlayer::new(hero, chests));
        return Ok(format!(
            "the honest campaign player (H15) plays owner {} at ({}, {}) as a {} seat (race {race})",
            sf_game::avatar::HERO_OWNER,
            cell.x,
            cell.y,
            difficulty.name()
        ));
    }
    if let Setup::Follow(on) = setup {
        let game = shell.running_game_mut().ok_or("no game is running")?;
        game.set_follow_hero(*on);
        return Ok(format!("the camera follows the hero: {on}"));
    }
    let game = shell.running_game_mut().ok_or("no game is running")?;
    let hero = game.hero();
    match setup {
        Setup::ReloadSettings
        | Setup::Facial(_)
        | Setup::FaceForce(_)
        | Setup::FaceView(_)
        | Setup::FaceShapes(_)
        | Setup::FaceHead(..)
        | Setup::FaceSay(_) => Ok(String::new()),
        // Handled above (it needs the window size).
        Setup::HudSweep => Ok(String::new()),
        Setup::FreeGame(..)
        | Setup::Computer(..)
        | Setup::Flag(..)
        | Setup::Object(..)
        | Setup::Block(..) => Ok(String::new()),
        // Both handled above by their own `if let`s (they need the script host / the world).
        Setup::Variable(..)
        | Setup::PlayerFlag(..)
        | Setup::StrikeNpc(_)
        | Setup::SelectMonument(_)
        | Setup::ScriptAction(_)
        | Setup::SelectBuilding(_)
        | Setup::ArmyLevel(_)
        | Setup::Points(..)
        | Setup::Memory(_)
        | Setup::QueueUnit(..)
        | Setup::Producers(_)
        | Setup::LearnUpgrade(_)
        | Setup::Counter(..) => Ok(String::new()),
        Setup::EmptyChest(..) | Setup::ColdEmptyChest(..) => Ok(String::new()),
        Setup::AiWalk(..) | Setup::Follow(..) => Ok(String::new()),
        Setup::Kill(target) => {
            let slot = match target {
                Some(t) => figure_of(game, t, vars)?,
                None => hero,
            };
            let world = game.world_for_script();
            world.deal_damage(0, slot, 0x7FFF);
            let dead = world
                .figure(slot)
                .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD));
            Ok(format!("figure {slot} was struck dead: {dead}"))
        }
        Setup::BindPoint(x, y) => match game.add_bindpoint_at(*x, *y) {
            Some((object, cell)) => Ok(format!(
                "AddBindPoint({x}, {y}): bindstone {object} at ({}, {})",
                cell.x, cell.y
            )),
            None => Err(format!("AddBindPoint({x}, {y}): no free standing cell")),
        },
        Setup::Bind(x, y) => {
            let world = game.world_for_script();
            let cell = Cell::new(*x, *y);
            let point = sf_game::BindPoint::at(world.map_number(), cell);
            world.activate_bind_point_for(crate::play::HERO_OWNER, point);
            Ok(format!(
                "bind point ({}, {}) on platform {} ({} in the list)",
                point.x,
                point.y,
                point.platform,
                world.bind_points.len()
            ))
        }
        Setup::Defeat => {
            let world = game.world_for_script();
            let slots: Vec<u16> = world
                .figures()
                .filter(|(_, f)| f.owner == crate::play::HERO_OWNER)
                .map(|(i, _)| i)
                .collect();
            for slot in slots {
                if let Some(f) = world.figure_mut(slot) {
                    f.flags |= sf_game::figure::figure_flags::DEAD;
                }
            }
            let held: Vec<u16> = world
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.owner == crate::play::HERO_OWNER)
                .map(|(k, _)| *k)
                .collect();
            for k in held {
                if let Some(m) = world.rts.monuments.get_mut(&k) {
                    m.owner = 0;
                }
            }
            Ok("the human side is wiped out".to_string())
        }
        Setup::Win => {
            let world = game.world_for_script();
            let hero = world
                .avatar_of(crate::play::HERO_OWNER)
                .ok_or("no avatar")?;
            let doomed: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && (f.owner == 0 || hostile(world, hero, f))
                })
                .map(|(i, _)| i)
                .collect();
            let n = doomed.len();
            for slot in doomed {
                world.vanish(slot);
            }
            // The neutral hostile buildings of the `0x34`-stride table too: the win test reads
            // their health (0x006DA390), not a figure slot.
            let mut buildings = 0usize;
            let keys: Vec<(u16, u16, u8)> = world
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.health > 0 && r.owner != crate::play::HERO_OWNER)
                .map(|(k, r)| (*k, r.owner, r.race))
                .collect();
            for (k, owner, race) in keys {
                if owner == 0
                    && world.standing_of_building(crate::play::HERO_OWNER, owner, race)
                        == sf_game::battle::Standing::Hostile
                {
                    if let Some(r) = world.rts.records.get_mut(&k) {
                        r.health = 0;
                        buildings += 1;
                    }
                }
            }
            let held: Vec<u16> = world
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.owner != 0 && m.owner != crate::play::HERO_OWNER)
                .map(|(k, _)| *k)
                .collect();
            for k in held {
                if let Some(m) = world.rts.monuments.get_mut(&k) {
                    m.owner = 0;
                }
            }
            Ok(format!(
                "{n} hostile figure(s) vanished, {buildings} hostile building(s) down; win test now: players {} neutral {}",
                world.hostile_player_alive(crate::play::HERO_OWNER),
                world.hostile_neutral_building(crate::play::HERO_OWNER)
            ))
        }
        Setup::EndGame => {
            game.request_end_game();
            Ok("the final cutscene's EndGame action arrived (0x1FC0)".to_string())
        }
        Setup::Teleport(x, y) => {
            game.teleport_avatar(Cell::new(*x, *y));
            Ok(format!(
                "the avatar's teleport command to ({x}, {y}) queued (event 0x33)"
            ))
        }
        Setup::HeroAt(x, y) => {
            let world = game.world_for_script();
            let spot = world.stand_near(hero, Cell::new(*x, *y));
            let h = world.figure_mut(hero).ok_or("the hero is gone")?;
            h.cell = spot;
            h.destination = spot;
            Ok(format!(
                "hero placed at ({}, {}) near ({x}, {y})",
                spot.x, spot.y
            ))
        }
        Setup::Building(kind, x, y, complete, owner) => {
            let world = game.world_for_script();
            let hero_owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let player = owner.unwrap_or(hero_owner);
            let def = world
                .rts
                .catalog
                .as_ref()
                .and_then(|c| c.buildings.get(kind).cloned())
                .ok_or("no such building")?;
            let side = sf_game::rts::goods::side_of_race(def.race);
            for (good, n) in &def.cost {
                world
                    .rts
                    .stocks
                    .get_mut(player)
                    .add(side, *good, u32::from(*n));
            }
            // The free site nearest to the cell asked for (rings of growing radius).
            let candidates: Vec<Cell> = (0i32..=48)
                .flat_map(|r| (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (r, dx, dy))))
                .filter(|(r, dx, dy)| dx.abs().max(dy.abs()) == *r)
                .filter_map(|(_, dx, dy)| {
                    let cx = u16::try_from(i32::from(*x) + dx).ok()?;
                    let cy = u16::try_from(i32::from(*y) + dy).ok()?;
                    Some(Cell::new(cx, cy))
                })
                .collect();
            // The cells of the footprint at a cell, and the figures (slots) standing on them.
            let footprint = |world: &sf_game::World, at: Cell| -> Vec<Cell> {
                world
                    .building_cells(*kind, 0)
                    .into_iter()
                    .filter_map(|(dx, dy, _)| {
                        Some(Cell::new(
                            u16::try_from(i32::from(at.x) + dx).ok()?,
                            u16::try_from(i32::from(at.y) + dy).ok()?,
                        ))
                    })
                    .collect()
            };
            let figures_on = |world: &sf_game::World, at: Cell| -> Vec<u16> {
                let cells = footprint(world, at);
                world
                    .figures()
                    .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD))
                    .filter(|(_, f)| cells.contains(&f.cell))
                    .map(|(slot, _)| slot)
                    .collect()
            };
            // Ground that fits, not under the hero. Other figures on it (the scripts' companions
            // and walkers, which are wherever their walk has got to when the fixture runs) are
            // stepped aside below: the site must not depend on where they are.
            let site = candidates
                .iter()
                .copied()
                .find(|c| {
                    world.site_terrain_blocker(*kind, *c, 0).is_none()
                        && !figures_on(world, *c).contains(&hero)
                })
                .ok_or_else(|| {
                    // Which condition rejected how many of the candidates.
                    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
                    for c in &candidates {
                        if let Some(r) = world.site_blocker(*kind, *c, 0) {
                            *why.entry(r).or_default() += 1;
                        }
                    }
                    // The cells around, north up: B blocked or field, o object, w water, shore or
                    // work, - no sector, f figure, . open.
                    let mut grid = String::new();
                    for dy in (-12i32..=12).rev() {
                        grid.push('\n');
                        for dx in -12i32..=12 {
                            let c = Cell::new(
                                u16::try_from(i32::from(*x) + dx).unwrap_or(0),
                                u16::try_from(i32::from(*y) + dy).unwrap_or(0),
                            );
                            let flags = world.grid.cell(c).map_or(0, |s| s.flags);
                            let sector = world.grid.cell(c).map_or(0, |s| s.sector);
                            let figure = world.figures().any(|(_, f)| !f.is_free() && f.cell == c);
                            grid.push(if flags & 0x0006 != 0 {
                                'B'
                            } else if flags & 0x0020 != 0 {
                                'o'
                            } else if flags & 0x0940 != 0 {
                                'w'
                            } else if sector == 0 {
                                '-'
                            } else if figure {
                                'f'
                            } else {
                                '.'
                            });
                        }
                    }
                    let shape = world.building_cells(*kind, 0);
                    format!(
                        "no free site for building {kind} near ({x}, {y}); footprint {} cells; rejected by {why:?}{grid}",
                        shape.len()
                    )
                })?;
            let mut moved = Vec::new();
            let cells = footprint(world, site);
            for slot in figures_on(world, site) {
                // The nearest free cell off the footprint, trying a side of it at a time.
                let spot = [(-6i32, 0i32), (7, 0), (0, -4), (0, 10)]
                    .into_iter()
                    .filter_map(|(dx, dy)| {
                        let at = Cell::new(
                            u16::try_from(i32::from(site.x) + dx).ok()?,
                            u16::try_from(i32::from(site.y) + dy).ok()?,
                        );
                        Some(world.stand_near(slot, at))
                    })
                    .find(|spot| !cells.contains(spot))
                    .ok_or_else(|| format!("no cell to move figure {slot} to"))?;
                if let Some(f) = world.figure_mut(slot) {
                    f.cell = spot;
                    f.destination = spot;
                }
                moved.push(format!("{slot} to ({}, {})", spot.x, spot.y));
            }
            let aside = if moved.is_empty() {
                String::new()
            } else {
                format!("; figures stepped aside: {}", moved.join(", "))
            };
            // The fixture stands a kind whose required building is not there yet (it pays the
            // cost itself); the player's own requirement setting is put back after.
            let ignored = world.rts.dev_ignore_requirements.insert(player);
            let placed = world.place_building(player, *kind, site, 0, &[]);
            if ignored {
                world.rts.dev_ignore_requirements.remove(&player);
            }
            let index = placed
                .map_err(|e| format!("building {kind} at ({}, {}): {e:?}", site.x, site.y))?;
            if *complete {
                world.complete_building(index);
            }
            let shape = world.building_cells(*kind, 0);
            let (min_x, max_x) = (
                shape.iter().map(|c| c.0).min().unwrap_or(0),
                shape.iter().map(|c| c.0).max().unwrap_or(0),
            );
            let (min_y, max_y) = (
                shape.iter().map(|c| c.1).min().unwrap_or(0),
                shape.iter().map(|c| c.1).max().unwrap_or(0),
            );
            game.mark_scene_changed();
            Ok(format!(
                "building {index} (kind {kind}) placed at ({}, {}) near ({x}, {y}) for player {player}, its cost given; footprint {} cells, x {min_x}..{max_x}, y {min_y}..{max_y}{aside}",
                site.x, site.y, shape.len()
            ))
        }
        Setup::SceneryBuilding(kind, x, y, angle) => {
            let world = game.world_for_script();
            let index = world
                .buildings
                .iter()
                .map(|(i, _)| i)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            world.buildings.insert(
                index,
                sf_game::buildings::Building {
                    cell: Cell::new(*x, *y),
                    owner: 0,
                    kind: *kind,
                },
            );
            game.draw_scenery_building(*kind, Cell::new(*x, *y), *angle);
            game.mark_scene_changed();
            Ok(format!(
                "scenery building {kind} drawn at ({x}, {y}) at {angle} degrees (#{index})"
            ))
        }
        Setup::Deposit(kind, x, y, amount) => {
            let world = game.world_for_script();
            let catalog = world
                .rts
                .catalog
                .as_ref()
                .ok_or("no rts catalog on this map")?;
            let cell = Cell::new(*x, *y);
            let n =
                amount.unwrap_or_else(|| catalog.object_amount.get(kind).copied().unwrap_or(0x50));
            let id = world
                .rts
                .objects
                .allocate()
                .ok_or("no free resource object slot")?;
            world.rts.objects.resources.insert(
                id,
                sf_game::rts::objects::ResourceObject::placed(*kind, cell, 0, n),
            );
            Ok(format!("deposit {kind} of {n} at ({x}, {y}) (#{id})"))
        }
        Setup::OrderAttack(owner, kind, at, targets) => {
            // Named attackers resolve while the world is only read (a `$var`, `hero`, or slot).
            let named: Vec<u16> = targets
                .iter()
                .map(|t| figure_of(game, t, vars))
                .collect::<Result<_, _>>()?;
            let world = game.world_for_script();
            let buildings: Vec<(u16, Cell)> = world
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.kind == *kind && r.health > 0 && r.owner != *owner)
                .map(|(i, r)| (*i, r.cell))
                .collect();
            let building = match at {
                // The standing one nearest the named cell (a map holds several of a kind).
                Some((x, y)) => buildings
                    .iter()
                    .min_by_key(|(_, c)| sf_game::buildings::engine_distance(*c, Cell::new(*x, *y)))
                    .copied(),
                // The lowest index of the kind, as before.
                None => buildings.first().copied(),
            }
            .ok_or_else(|| {
                format!("no standing building of kind {kind} for owner {owner} to attack")
            })?;
            let figures: Vec<u16> = if named.is_empty() {
                // The owner's live figure nearest the building (the spawned squad, not a stray
                // clan figure across the map).
                world
                    .figures()
                    .filter(|(_, f)| {
                        f.owner == *owner && !f.is_free() && !f.has_flag(figure_flags::DEAD)
                    })
                    .min_by_key(|(_, f)| sf_game::buildings::engine_distance(f.cell, building.1))
                    .map(|(i, _)| i)
                    .into_iter()
                    .collect()
            } else {
                named
            };
            if figures.is_empty() {
                return Err(format!("owner {owner} holds no live figure"));
            }
            // Every figure must be the owner's and every order must land: a named squad whose
            // order was refused is reported, never silently ordered "nobody".
            let mut refused = Vec::new();
            for figure in &figures {
                let owner_ok = world.figure(*figure).is_some_and(|f| f.owner == *owner);
                if !owner_ok {
                    return Err(format!("figure {figure} is not owner {owner}'s"));
                }
                if !world.order_attack_building(*figure, building.0) {
                    refused.push(*figure);
                }
            }
            if !refused.is_empty() {
                return Err(format!(
                    "order_attack: building {} (kind {kind}) refused the order of figure(s) {refused:?}",
                    building.0
                ));
            }
            Ok(format!(
                "figure(s) {figures:?} of owner {owner} attack building {} (kind {kind}) at ({}, {})",
                building.0, building.1.x, building.1.y
            ))
        }
        Setup::Claim(object, owner) => {
            let world = game.world_for_script();
            world
                .grant_monument(*owner, *object)
                .map_err(|e| format!("claim {object} for owner {owner}: {e:?}"))?;
            // The claim binds the monument's race place, as the monument window's `0xFBE` does
            // right after `0xFC9` (RTS-01-44): the fixture gives the same board state the click
            // path leaves, so the board's double click (`0xFBF`) has a place to take off.
            let place =
                world.rts.monuments.get(object).and_then(|m| {
                    sf_game::rts::monument::race_place(world.engine_monument(m.kind))
                });
            if let Some(place) = place {
                world.bind_monument_place(*owner, *object, place);
            }
            Ok(format!("object {object} granted to owner {owner}"))
        }
        Setup::Release(object, owner) => {
            let world = game.world_for_script();
            if !world.release_monument(*owner, *object) {
                return Err(format!(
                    "release {object} for owner {owner}: not held by that owner"
                ));
            }
            Ok(format!("object {object} released by owner {owner}"))
        }
        Setup::Bindstone(object, owner) => {
            let world = game.world_for_script();
            let cell = world
                .rts
                .monuments
                .get(object)
                .filter(|m| m.is_bindstone())
                .map(|m| m.cell)
                .ok_or_else(|| format!("object {object} is no bindstone"))?;
            world.bind_stone(*owner, cell);
            Ok(format!(
                "owner {owner} is bound to bindstone {object} at ({}, {})",
                cell.x, cell.y
            ))
        }
        Setup::MonumentHit(object, amount) => {
            let world = game.world_for_script();
            if !world.rts.monuments.contains_key(object) {
                return Err(format!("no slot {object}"));
            }
            world.damage_monument(*object, *amount);
            Ok(format!("object {object} took {amount}"))
        }
        Setup::QueueSlot(object, n) => {
            let world = game.world_for_script();
            let owner = world
                .rts
                .monuments
                .get(object)
                .map(|m| m.owner)
                .ok_or_else(|| format!("no slot {object}"))?;
            for _ in 0..*n {
                world
                    .queue_production(owner, *object, sf_game::rts::ProductionItem::Worker)
                    .map_err(|e| format!("queue at {object}: {e:?}"))?;
            }
            Ok(format!(
                "{n} worker(s) queued at {object} for owner {owner}"
            ))
        }
        Setup::Cross => {
            let world = game.world_for_script();
            let player = world.figure(hero).ok_or("the hero is gone")?.owner;
            let mut workers: Vec<(u16, Cell)> = world
                .figures()
                .filter(|(i, f)| {
                    f.owner == player && !f.has_flag(figure_flags::DEAD) && world.is_worker(*i)
                })
                .map(|(i, f)| (i, f.cell))
                .collect();
            // No workers to cross (a group scenario): every live figure of the player does it,
            // so two groups of soldiers cross each other's paths the same way.
            if workers.len() < 2 {
                workers = world
                    .figures()
                    .filter(|(i, f)| {
                        *i != hero && f.owner == player && !f.has_flag(figure_flags::DEAD)
                    })
                    .map(|(i, f)| (i, f.cell))
                    .collect();
            }
            if workers.len() < 2 {
                return Err("fewer than two workers or figures".into());
            }
            let n = workers.len() as i32;
            let (sx, sy) = workers.iter().fold((0i32, 0i32), |a, (_, c)| {
                (a.0 + i32::from(c.x), a.1 + i32::from(c.y))
            });
            let (cx, cy) = (sx / n, sy / n);
            let mut orders = Vec::new();
            for (slot, c) in &workers {
                // Through the centre and as far again on the other side, at least 4 cells.
                let (dx, dy) = (i32::from(c.x) - cx, i32::from(c.y) - cy);
                let k = if dx.abs().max(dy.abs()) < 4 { 3 } else { 1 };
                let to = world.stand_near(
                    *slot,
                    Cell::new(
                        u16::try_from(cx - dx * k).unwrap_or(c.x),
                        u16::try_from(cy - dy * k).unwrap_or(c.y),
                    ),
                );
                world.order_walk(*slot, to, false);
                orders.push(format!(
                    "{slot}: ({}, {}) -> ({}, {})",
                    c.x, c.y, to.x, to.y
                ));
            }
            Ok(format!(
                "workers sent across their centre: {}",
                orders.join(", ")
            ))
        }
        Setup::MinimapAlert(x, y, kind) => {
            let colour = crate::play::Game::script_alert_colour(*kind);
            game.ui_mut()
                .ok_or("minimap_alert: the game has no HUD")?
                .add_map_alert_kind(Cell::new(*x, *y), colour, Some(*kind));
            Ok(format!("minimap alert kind {kind} at ({x}, {y})"))
        }
        Setup::Reveal(radius) => {
            let at = game
                .world_for_script()
                .figure(hero)
                .map(|f| f.cell)
                .ok_or("the hero is gone")?;
            game.reveal_around(at, *radius);
            Ok(format!(
                "explored {radius} cells around ({}, {}) (0 = all)",
                at.x, at.y
            ))
        }
        Setup::FogOff => {
            let world = game.world_for_script();
            let seats: Vec<u16> = world.visibility.seats().collect();
            for seat in &seats {
                world.visibility.reveal_all(*seat);
            }
            world.visibility.disable();
            Ok(format!("fog off ({seats:?} revealed)"))
        }
        Setup::ScriptReveal(x, y, range) => {
            // The map scripts' own action (GdsActions.lua `RevealUnExplored{X, Y, Range}` ->
            // `CGdsRevealUnExplored`, the client message 0x1F9C; FOG-01): a one-shot state
            // machine with no condition, so the pump fires it (SCRIPT-02: a condition-less
            // event fires at pump 2). The sim's `ScriptOut::Reveal` then reaches
            // `GameUi::reveal_around` in `route_script_outputs`.
            let script = game
                .script_mut()
                .ok_or("script_reveal: the map runs without a script host")?;
            let machine = format!("_reveal_r48_{x}_{y}_{range}");
            for src in [
                format!("{machine} = GdsMain:CreateStateMachine(\"{machine}\", 0, 0, 0, 0)"),
                format!("{machine}_s = {machine}:CreateState(0, \"s\")"),
                format!("{machine}_t = {machine}_s:CreateTransition(\"go\", {machine}_s)"),
                format!(
                    "{machine}_t:AddAction(RevealUnExplored{{X = {x}, Y = {y}, Range = {range}}})"
                ),
            ] {
                script
                    .eval(&src)
                    .map_err(|e| format!("script_reveal: {e}"))?;
            }
            Ok(format!(
                "the script fires RevealUnExplored({x}, {y}, {range})"
            ))
        }
        Setup::Stock(name, n, side) => {
            use sf_game::rts::good;
            let g = match name.as_str() {
                "wood" => good::WOOD,
                "stone" => good::STONE,
                "iron" => good::IRON,
                "food" => good::FOOD,
                "moonsilver" => good::MOONSILVER,
                "aria" => good::ARIA,
                "lenya" => good::LENYA,
                other => {
                    return Err(format!(
                        "unknown good '{other}' (wood, stone, iron, food, moonsilver, aria, lenya)"
                    ))
                }
            };
            let world = game.world_for_script();
            let player = world.figure(hero).map_or(1, |f| f.owner);
            world.rts.stocks.get_mut(player).add(*side, g, *n);
            Ok(format!("player {player} given {n} {name} (bank {side})"))
        }
        Setup::Rune(item) => {
            let world = game.world_for_script();
            let player = world.figure(hero).map_or(1, |f| f.owner);
            let mut inv = world.loot.inventory(player).cloned().unwrap_or_default();
            let page = sf_game::heroes::page::RUNES;
            inv.put(*item, 1, page, |_| page);
            world.loot.set_inventory(player, inv);
            Ok(format!("rune {item} given to player {player}"))
        }
        Setup::Item(item, count) => {
            let world = game.world_for_script();
            let player = world.figure(hero).map_or(1, |f| f.owner);
            let mut inv = world.loot.inventory(player).cloned().unwrap_or_default();
            // The page the item table gives it; 0 when no catalog is loaded. A plan item goes
            // to the plans page (0x19) instead: its board page (0x1A..0x25) is the worker's plan
            // row, and the inventory shows and hovers plans on 0x19 (charwin `left_page`).
            let mut page = world
                .loot
                .catalog
                .as_ref()
                .and_then(|c| c.item(*item))
                .map_or(0, |i| i.page());
            if world
                .rts
                .catalog
                .as_ref()
                .is_some_and(|c| c.plans.items.contains_key(item))
            {
                page = 0x19;
            }
            inv.put(*item, *count, page, |_| page);
            world.loot.set_inventory(player, inv);
            Ok(format!(
                "item {item} x{count} given to player {player} on page {page}"
            ))
        }
        Setup::HeroLevel(level) => {
            let world = game.world_for_script();
            if let Some(f) = world.figure_mut(hero) {
                f.level = *level;
            }
            Ok(format!("the avatar is level {level}"))
        }
        Setup::AbilityPoints(points) => {
            let world = game.world_for_script();
            let owner = world
                .figure(hero)
                .map(|f| f.owner)
                .ok_or("the hero is gone")?;
            let mut progress = world.xp.hero(owner).unwrap_or_default();
            progress.ability_points = *points;
            world.xp.set_hero(owner, progress);
            Ok(format!("the avatar holds {points} ability point(s)"))
        }
        Setup::HeroAbility(school, spec, level) => {
            let world = game.world_for_script();
            let owner = world
                .figure(hero)
                .map(|f| f.owner)
                .ok_or("the hero is gone")?;
            let record = world
                .heroes
                .records
                .get_mut(&(owner, 0))
                .ok_or("no hero record on place 0")?;
            *record.abilities.get_mut(2).ok_or("no slot 2")? = [*school, *spec, *level];
            Ok(format!("hero 0 owns ability {school}.{spec} at {level}"))
        }
        Setup::AvatarAbility(school, spec, level) => {
            let world = game.world_for_script();
            let owner = world
                .figure(hero)
                .map(|f| f.owner)
                .ok_or("the hero is gone")?;
            let mut slots = world
                .xp
                .abilities(owner)
                .ok_or("the avatar holds no ability list")?
                .to_vec();
            let at = slots
                .iter()
                .position(|a| a[0] == *school && a[1] == *spec)
                .or_else(|| slots.iter().position(|a| a[2] == 0));
            match at.and_then(|i| slots.get_mut(i)) {
                Some(slot) => *slot = [*school, *spec, *level],
                None => slots.push([*school, *spec, *level]),
            }
            world.xp.set_abilities(owner, slots);
            Ok(format!(
                "the avatar owns ability {school}.{spec} at {level}"
            ))
        }
        Setup::Bow(item) => {
            let world = game.world_for_script();
            let units = world.units.clone().ok_or("no unit catalog")?;
            let f = world.figure_mut(hero).ok_or("the hero is gone")?;
            units.equip(f, sf_game::units::RANGED_SLOT as u8, *item);
            if !f.shoots {
                return Err(format!("item {item} does not give the hero a shot"));
            }
            Ok(format!(
                "hero armed with item {item}: {}..{} range {}..{} speed {}",
                f.ranged.min_damage,
                f.ranged.max_damage,
                f.ranged.min_range,
                f.ranged.max_range,
                f.ranged.speed
            ))
        }
        Setup::Equip(slot, item) => {
            let world = game.world_for_script();
            let units = world.units.clone().ok_or("no unit catalog")?;
            let f = world.figure_mut(hero).ok_or("the hero is gone")?;
            units.equip(f, *slot, *item);
            Ok(format!("hero holds item {item} in slot {slot}"))
        }
        Setup::Spawn(unit, x, y, owner, count) => {
            let world = game.world_for_script();
            let units = world.units.clone().ok_or("no unit catalog")?;
            let mut slots = Vec::new();
            let mut taken: Vec<Cell> = Vec::new();
            for _ in 0..*count {
                let spot = (0i32..=10)
                    .flat_map(|r| (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (r, dx, dy))))
                    .filter(|(r, dx, dy)| dx.abs().max(dy.abs()) == *r)
                    .filter_map(|(_, dx, dy)| {
                        let cx = u16::try_from(i32::from(*x) + dx).ok()?;
                        let cy = u16::try_from(i32::from(*y) + dy).ok()?;
                        Some(Cell::new(cx, cy))
                    })
                    .find(|c| {
                        world.grid.passable(*c)
                            && !taken.contains(c)
                            && world.figures().all(|(_, f)| f.is_free() || f.cell != *c)
                    })
                    .ok_or("no free cell near the spawn point")?;
                let slot = match world.spawn_unit(&units, *unit, spot, *owner, 0) {
                    Some(slot) => slot,
                    // A unit row with CreoID 0 (a monument's army unit) has no creature row to
                    // spawn from: the production's own body around the race's worker-rune
                    // creature (`army_unit_preview` -> `army_figure` -> `dress_army_unit`), with
                    // the race of the unit's plan, or of the unit an upgrade replaces.
                    None if units.unit(*unit).is_some_and(|def| def.creo_id == 0) => {
                        spawn_army_unit(world, *unit, spot, *owner)?
                    }
                    None => return Err(format!("unit {unit} cannot be created")),
                };
                taken.push(spot);
                slots.push(slot);
            }
            Ok(format!(
                "{count} x unit {unit} for owner {owner} near ({x}, {y}): figures {slots:?}"
            ))
        }
        Setup::Scout(target) => {
            let figure = figure_of(game, target, vars)?;
            if let Some(f) = game.world_for_script().figure_mut(figure) {
                f.ai_flags |= sf_game::ai::ai_flags::SCOUT;
            }
            Ok(format!("figure {figure} is a scout"))
        }
        Setup::NoAi(target) => {
            let figure = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            {
                let f = world
                    .figure_mut(figure)
                    .ok_or_else(|| format!("figure {figure} does not exist"))?;
                // The no-clan byte 100 (AI-01-03: a byte above 27 joins no strategy; its race
                // arm does not run for it), so the AI spawn pass leaves it alone.
                f.clan = 100;
                f.destination = f.cell;
                f.order_queue.clear();
                f.next_job = sf_game::JobRecord::default();
                f.manual = None;
                f.job.flags &= !sf_game::job::job_flags::MANUAL_HIT_TARGET;
            }
            world.start_idle(figure);
            Ok(format!("figure {figure} takes no strategy clan (AI-01-03)"))
        }
        Setup::Spell(spell, target) => {
            let figure = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            world
                .add_spell(
                    *spell,
                    sf_game::spells::SpellTarget::figure(hero),
                    sf_game::spells::SpellTarget::figure(figure),
                )
                .ok_or_else(|| format!("spell {spell} cannot be applied to figure {figure}"))?;
            Ok(format!("spell {spell} on figure {figure}"))
        }
        Setup::SelectArmy => {
            let world = game.world_ref();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let slots: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && f.owner == owner
                        && f.unit_id != 0
                        && world.is_army_figure(f)
                        && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
                .map(|(i, _)| i)
                .collect();
            let count = slots.len();
            game.select_many(slots);
            Ok(format!("selected the player's {count} army figure(s)"))
        }
        Setup::SelectUnit(unit) => {
            let world = game.world_ref();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let slot = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && f.owner == owner
                        && f.unit_id == *unit
                        && world.is_army_figure(f)
                        && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
                .map(|(i, _)| i)
                .min()
                .ok_or_else(|| format!("no live army figure of unit {unit}"))?;
            game.select_many(vec![slot]);
            Ok(format!("selected army figure {slot} of unit {unit}"))
        }
        Setup::SelectUnits(unit) => {
            let world = game.world_ref();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let slots: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && f.owner == owner
                        && f.unit_id == *unit
                        && world.is_army_figure(f)
                        && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
                .map(|(i, _)| i)
                .collect();
            let count = slots.len();
            if count == 0 {
                return Err(format!("no live army figure of unit {unit}"));
            }
            game.select_many(slots);
            Ok(format!("selected {count} army figure(s) of unit {unit}"))
        }
        Setup::SelectOwn => {
            let world = game.world_ref();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let slots: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && f.owner == owner
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        // A tower's shooter is the building's, not selectable (the
                        // garrison row is DO-NOT-PLACE data).
                        && !f.has_flag(figure_flags::TOWER)
                })
                .map(|(i, _)| i)
                .collect();
            let count = slots.len();
            game.select_many(slots);
            Ok(format!("selected the player's {count} other figure(s)"))
        }
        Setup::Memorise(spells) => {
            let world = game.world_for_script();
            let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
            for (slot, spell) in spells.iter().enumerate().take(memory.len()) {
                let item = world
                    .handlers
                    .spells
                    .item_spells()
                    .find(|(_, s)| s == spell)
                    .map(|(i, _)| i)
                    .ok_or_else(|| format!("no spell item for spell {spell}"))?;
                memory[slot] = item;
            }
            world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, Some(hero), memory);
            Ok(format!("memory set for spells {spells:?}"))
        }
        Setup::Party {
            place,
            figure,
            spells,
        } => {
            let figure = &figure_of(game, figure, vars)?;
            let world = game.world_for_script();
            let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
            for (slot, spell) in spells.iter().enumerate().take(memory.len()) {
                let item = world
                    .handlers
                    .spells
                    .item_spells()
                    .find(|(_, s)| s == spell)
                    .map(|(i, _)| i)
                    .ok_or_else(|| format!("no spell item for spell {spell}"))?;
                memory[slot] = item;
            }
            // The hero pass drops a summoned entry whose figure is not of the hero kind.
            if let Some(f) = world.figure_mut(*figure) {
                f.job.task = sf_game::heroes::KIND_HERO;
            }
            world
                .heroes
                .summoned
                .insert((sf_game::avatar::HERO_OWNER, *place), *figure);
            world.set_spell_memory(
                sf_game::avatar::HERO_OWNER,
                place + 1,
                Some(*figure),
                memory,
            );
            Ok(format!("figure {figure} is party hero {place}"))
        }
        Setup::SelectHero => {
            game.select(Some(hero));
            Ok("selected the hero".to_string())
        }
        Setup::CentreCamera => {
            game.scenario_centre_camera();
            Ok("the camera stands on the hero".to_string())
        }
        Setup::ClockWatch => {
            reset_effect_clock_watch();
            Ok("effect clock watch reset".to_string())
        }
        Setup::Notice(line) => {
            game.notice(line);
            Ok(format!("the message row shows: {line}"))
        }
        Setup::RipeFields => {
            let world = game.world_for_script();
            let ids = world.rts.objects.fields.clone();
            for id in &ids {
                if let Some(o) = world.rts.objects.resources.get_mut(id) {
                    o.size = o.size.max(75);
                }
            }
            Ok(format!("{} field(s) grown to ripeness", ids.len()))
        }
        Setup::Copper(n) => {
            let world = game.world_for_script();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            world.loot.set_copper(owner, *n);
            Ok(format!("purse set to {n} copper"))
        }
        Setup::Xp(n) => {
            let world = game.world_for_script();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            world.award_xp(owner, *n);
            Ok(format!("hero awarded {n} experience"))
        }
        Setup::ScriptEvent(path) => {
            let source = std::fs::read(path)
                .map_err(|e| format!("script_event: {}: {e}", path.display()))?;
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            game.script_mut()
                .ok_or("script_event: the map runs without a script host")?
                .run_event_script(&name, &source)?;
            Ok(format!(
                "event script {name} joined the platform's machines"
            ))
        }
        // r68 script-r68: n3358.lua's chain jumps to `Tutorial#N`. The world the skipped states
        // leave for the stretch after N (the harness's list, from n3358.lua): from 40 on, state 37's undead are dead, the
        // gates of states 39/40 are open (`OpenDoor3306`, `OpenDoor3305`; the gate machines
        // poll the flag, n3276-style), the gem 2472 of state 38 is in the backpack and the
        // avatar stands where the state-37 fight leaves it, (254,283), within state 39's 15 of (247,286).
        Setup::TutorialState(n) => {
            let state = format!("Tutorial#{n}");
            let script = game
                .script_mut()
                .ok_or("tutorial_state: the map runs without a script host")?;
            if !script.force_state("_NPC_3358", &state) {
                return Err(format!("tutorial_state: no state {state} in _NPC_3358"));
            }
            let mut fixtures = Vec::new();
            if *n >= 40 {
                script.set_global_flag("gfOpenDoor3306", true);
                script.set_global_flag("gfOpenDoor3305", true);
                let world = game.world_for_script();
                // State 37's five undead (FigureDead{3443, 3651, 3652, 3654, 3655}) are dead.
                let undead: Vec<u16> = world
                    .figures()
                    .filter(|(_, f)| {
                        [3443, 3651, 3652, 3654, 3655].contains(&f.npc_id)
                            && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                    })
                    .map(|(i, _)| i)
                    .collect();
                for slot in undead {
                    world.deal_damage(0, slot, 0x7FFF);
                }
                let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
                let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
                if bag.count(2472) == 0 {
                    bag.add(2472, 1, false);
                    world.loot.set_inventory(owner, bag);
                }
                let spot = world.stand_near(hero, Cell::new(254, 283));
                let h = world.figure_mut(hero).ok_or("the hero is gone")?;
                h.cell = spot;
                h.destination = spot;
                fixtures.push(format!(
                    "undead of state 37 dead, gates 3305/3306 open, gem 2472 held, avatar at ({}, {})",
                    spot.x, spot.y
                ));
            }
            Ok(format!("_NPC_3358 in {state}; {}", fixtures.join("; ")))
        }
        Setup::Give(item, n) => {
            let world = game.world_for_script();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let stackable = world.trade.catalog.as_ref().is_some_and(|c| {
                c.items
                    .row(*item)
                    .is_some_and(|r| r.flags & sf_game::items::flags::STACKABLE != 0)
            });
            let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
            world.give_to_bag(&mut bag, *item, *n, stackable);
            world.loot.set_inventory(owner, bag);
            Ok(format!("{n} of item {item} put in the backpack"))
        }
        Setup::Scroll(item) => {
            let world = game.world_for_script();
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let catalog = world.loot.catalog.clone();
            let page_of = |i: u16| {
                catalog
                    .as_ref()
                    .and_then(|c| c.item(i))
                    .map_or(0, |i| i.page())
            };
            let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
            let slot = bag.put(*item, 1, page_of(*item), page_of);
            world.loot.set_inventory(owner, bag);
            match slot {
                Some(slot) => Ok(format!("scroll {item} put in the backpack, slot {slot}")),
                None => Err(format!("scroll {item}: the backpack page is full")),
            }
        }
        Setup::Wear(slot, item) => {
            let world = game.world_for_script();
            let units = world
                .units
                .clone()
                .ok_or("the world has no unit catalogue")?;
            let f = world.figure_mut(hero).ok_or("the hero is gone")?;
            units.equip(f, *slot, *item);
            Ok(format!(
                "item {item} worn in slot {slot}; set effect {}",
                f.set_bonus
            ))
        }
        Setup::WearHero(place, slot, item) => {
            let world = game.world_for_script();
            let units = world
                .units
                .clone()
                .ok_or("the world has no unit catalogue")?;
            let owner = world.figure(hero).ok_or("the hero is gone")?.owner;
            let figure = world
                .summoned_hero(owner, *place)
                .ok_or(format!("no hero summoned from place {place}"))?;
            let f = world.figure_mut(figure).ok_or("the hero is gone")?;
            units.equip(f, *slot, *item);
            Ok(format!(
                "item {item} worn on the hero of place {place} in slot {slot}; set effect {}",
                f.set_bonus
            ))
        }
        Setup::Work(kind) => {
            let world = game.world_for_script();
            let mut n = 0;
            for r in world.rts.records.values_mut().filter(|r| r.kind == *kind) {
                r.flags |= sf_game::rts::construction::building_flags::WORKING;
                n += 1;
            }
            Ok(format!("{n} building(s) of kind {kind} marked as worked"))
        }
        Setup::Fell(kind) => {
            let world = game.world_for_script();
            let standing: Vec<(u16, u16)> = world
                .rts
                .records
                .iter()
                .filter(|(_, r)| r.kind == *kind && r.health > 0)
                .map(|(i, r)| (*i, r.owner))
                .collect();
            for (building, player) in &standing {
                sf_game::Command::DestroyBuilding {
                    player: *player,
                    building: *building,
                }
                .apply(world);
            }
            Ok(format!(
                "{} building(s) of kind {kind} torn down",
                standing.len()
            ))
        }
        Setup::BuildingDamage(kind, percent) => {
            let world = game.world_for_script();
            let mut n = 0;
            for r in world.rts.records.values_mut().filter(|r| r.kind == *kind) {
                let left = u32::from(r.life_max) * u32::from(100 - (*percent).min(99)) / 100;
                r.health = left.max(1) as u16;
                n += 1;
            }
            Ok(format!(
                "{n} building(s) of kind {kind} at {percent}% damage"
            ))
        }
        Setup::Vip(on) => {
            let world = game.world_for_script();
            Ok(set_vip(world, hero, *on))
        }
        Setup::Stop => {
            let hero = game.hero();
            let world = game.world_for_script();
            if let Some(f) = world.figure_mut(hero) {
                f.destination = f.cell;
                f.order_queue.clear();
                f.next_job = sf_game::JobRecord::default();
                f.manual = None;
                f.job.flags &= !sf_game::job::job_flags::MANUAL_HIT_TARGET;
            }
            world.start_idle(hero);
            Ok("hero stopped".into())
        }
        Setup::Peace => {
            let n = keep_peace_of(game);
            Ok(format!(
                "the player's {n} figure(s) left alone by fights (kept on for figures that appear later)"
            ))
        }
        Setup::Team(owner, clan) => {
            game.world_for_script().set_clan(*owner, *clan);
            Ok(format!(
                "owner {owner} is team {clan} (the record byte the body colour reads)"
            ))
        }
        Setup::Worker(owner, race, x, y) => {
            let world = game.world_for_script();
            let slot = world
                .place_free_worker(*owner, *race, Cell::new(*x, *y))
                .ok_or("no free cell or figure slot for the worker")?;
            Ok(format!(
                "worker {slot} of owner {owner}, race {race}, near ({x}, {y})"
            ))
        }
        Setup::Alone => {
            let n = keep_alone_of(game);
            Ok(format!(
                "{n} figure(s) of others removed (script vanish; kept on for figures that appear later)"
            ))
        }
        Setup::ClearWorkers => {
            let world = game.world_for_script();
            let own = |i: u16, f: &sf_game::Figure| {
                f.owner == world.figure(hero).map_or(1, |h| h.owner)
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && world.is_worker(i)
            };
            let gone: Vec<u16> = world
                .figures()
                .filter(|(i, f)| own(*i, f))
                .map(|(i, _)| i)
                .collect();
            for slot in &gone {
                world.vanish(*slot);
            }
            Ok(format!(
                "{} own workers removed (script vanish)",
                gone.len()
            ))
        }
        Setup::Clear(target) => {
            // Resolve the target first (an immutable borrow), then take the hostiles out.
            let cell = match target {
                Target::Cell(x, y) => Cell::new(*x, *y),
                _ => {
                    let slot = figure_of(&*game, target, vars)?;
                    game.world_ref().figure(slot).ok_or("no such figure")?.cell
                }
            };
            let world = game.world_for_script();
            let doomed: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    // A corpse is no enemy: the loot rule counts only live ones (looting::enemies_near),
                    // and a vanished corpse cannot be clicked, so the loot fixtures keep it.
                    *i != hero
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && hostile(world, hero, f)
                        && sf_game::buildings::engine_distance(f.cell, cell) <= 20
                })
                .map(|(i, _)| i)
                .collect();
            let n = doomed.len();
            for slot in doomed {
                world.vanish(slot);
            }
            Ok(format!(
                "{n} hostile figure(s) within 20 of the target removed (script vanish)"
            ))
        }
        Setup::Rng(a, b, c) => {
            game.world_for_script().rng = sf_game::GameRng::from_words(*a, *b, *c);
            Ok(format!("the random stream set to ({a}, {b}, {c})"))
        }
        Setup::Mana(n) => {
            // `mana N`: the hero's current mana becomes N (the base is raised when N is above
            // it; otherwise the difference is marked used), so a scenario can stand at a
            // chosen mana: `spell_cast` holds 10 for the short-mana slot (UI-01-44).
            let world = game.world_for_script();
            let f = world.figure_mut(hero).ok_or("the hero is gone")?;
            let want = u16::try_from(*n).unwrap_or(u16::MAX);
            f.stats.mana.base = f.stats.mana.base.max(want);
            let total = f.stats.mana.max();
            f.stats.mana.used = total.saturating_sub(want);
            Ok(format!("hero mana set to {}", f.stats.mana.current()))
        }
        Setup::ManaFor(target, n) => {
            // `mana_for T N`: the same for any figure of the scenario's choosing (the summoned
            // hero that casts in spells_r62).
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            let f = world.figure_mut(slot).ok_or("the figure is gone")?;
            let want = u16::try_from(*n).unwrap_or(u16::MAX);
            f.stats.mana.base = f.stats.mana.base.max(want);
            let total = f.stats.mana.max();
            f.stats.mana.used = total.saturating_sub(want);
            Ok(format!(
                "figure {slot} mana set to {}",
                f.stats.mana.current()
            ))
        }
        Setup::SelectNearby(n) => {
            let world = game.world_ref();
            let here = world.figure(hero).ok_or("the hero is gone")?.cell;
            let mut near: Vec<(u32, u16)> = world
                .figures()
                .filter(|(i, f)| *i != hero && !f.is_free() && !f.has_flag(figure_flags::DEAD))
                .map(|(i, f)| (crate::looting::octile(here, f.cell), i))
                .collect();
            near.sort_unstable();
            let mut slots = vec![hero];
            slots.extend(near.into_iter().take(*n as usize).map(|(_, i)| i));
            let count = slots.len();
            game.select_many(slots);
            Ok(format!(
                "selected the hero and {} nearest figure(s)",
                count - 1
            ))
        }
        Setup::OneHit(target) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            let m = world.figure_mut(slot).ok_or("no such figure")?;
            m.stats.life.used = m.stats.life.base.saturating_sub(1);
            Ok(format!("figure {slot} left with 1 life"))
        }
        Setup::Slay(unit) => {
            let world = game.world_for_script();
            let doomed: Vec<(u16, u16)> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && f.unit_id == *unit
                        && !f.has_flag(figure_flags::DEAD)
                })
                .map(|(i, f)| (i, u16::try_from(f.stats.life.current()).unwrap_or(u16::MAX)))
                .collect();
            for (slot, life) in &doomed {
                world.deal_damage(hero, *slot, *life);
            }
            Ok(format!(
                "{} figure(s) of unit {unit} struck down",
                doomed.len()
            ))
        }
        Setup::Spar(one, other) => {
            let world = game.world_for_script();
            let of = |world: &sf_game::World, unit: u16| -> Vec<(u16, Cell)> {
                world
                    .figures()
                    .filter(|(i, f)| {
                        *i != hero
                            && !f.is_free()
                            && f.unit_id == unit
                            && !f.has_flag(figure_flags::DEAD)
                    })
                    .map(|(i, f)| (i, f.cell))
                    .collect()
            };
            let (a, b) = (of(world, *one), of(world, *other));
            if a.is_empty() || b.is_empty() {
                return Err(format!("no living pair of units {one} and {other}"));
            }
            for (slot, _) in a.iter().chain(&b) {
                if let Some(f) = world.figure_mut(*slot) {
                    // 30_000, not 60_000: `Attribute::max` reads the base as an i16, so 60_000
                    // wrapped negative and the maximum was 0 - the first hit killed the figure.
                    f.stats.life.base = 30_000;
                    f.stats.life.used = 0;
                }
            }
            for (side, against) in [(&a, &b), (&b, &a)] {
                for (slot, cell) in side {
                    let nearest = against
                        .iter()
                        .filter(|(other, _)| other != slot)
                        .min_by_key(|(_, at)| crate::looting::octile(*cell, *at));
                    if let Some((target, _)) = nearest {
                        world.order_attack(*slot, *target);
                    }
                }
            }
            Ok(format!("{} against {}", a.len(), b.len()))
        }
        Setup::Act(unit, job, ticks, good) => {
            let world = game.world_for_script();
            let actors: Vec<u16> = world
                .figures()
                .filter(|(_, f)| {
                    !f.is_free() && f.unit_id == *unit && !f.has_flag(figure_flags::DEAD)
                })
                .map(|(i, _)| i)
                .collect();
            for slot in &actors {
                if let Some(f) = world.figure_mut(*slot) {
                    f.good = *good;
                    f.job.id = sf_game::JobId(*job);
                    f.countdown = *ticks;
                    f.anim_length = *ticks;
                    f.countdown_carry = 0;
                    f.anim_carry = 0;
                }
            }
            Ok(format!(
                "{} figure(s) of unit {unit} in job {job} for {ticks} ticks, good {good}",
                actors.len()
            ))
        }
        Setup::Vanish(unit) => {
            let world = game.world_for_script();
            let doomed: Vec<u16> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && f.unit_id == *unit
                        && !f.has_flag(figure_flags::DEAD)
                })
                .map(|(i, _)| i)
                .collect();
            let n = doomed.len();
            for slot in &doomed {
                world.vanish(*slot);
            }
            Ok(format!(
                "{n} figure(s) of unit {unit} vanished (script vanish)"
            ))
        }
        Setup::Talking(unit, on) => {
            let world = game.world_for_script();
            let speakers: Vec<u16> = world
                .figures()
                .filter(|(_, f)| {
                    !f.is_free() && f.unit_id == *unit && !f.has_flag(figure_flags::DEAD)
                })
                .map(|(i, _)| i)
                .collect();
            for slot in &speakers {
                if let Some(f) = world.figure_mut(*slot) {
                    if *on {
                        f.flags |= figure_flags::IS_TALKING;
                    } else {
                        f.flags &= !figure_flags::IS_TALKING;
                    }
                }
            }
            Ok(format!(
                "{} figure(s) of unit {unit} talking: {on}",
                speakers.len()
            ))
        }
        Setup::Variety(on) => {
            game.set_figure_variety(*on);
            Ok(format!("varied figures {on} (IMPROVE-C2)"))
        }
        Setup::Ragdolls(on) => {
            game.set_ragdolls(*on);
            Ok(format!("ragdolls {on} (H9)"))
        }
        Setup::CorpseLoot(target, items) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            world.loot.set_corpse_items(slot, items.clone());
            if let Some(f) = world.figure_mut(slot) {
                f.flags |= sf_game::figure::figure_flags::HAS_LOOT;
            }
            Ok(format!("figure {slot}'s loot store holds {items:?}"))
        }
        Setup::Damage(target, amount) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            let m = world.figure_mut(slot).ok_or("no such figure")?;
            let cap = m.stats.life.base.saturating_sub(1);
            m.stats.life.used = m.stats.life.used.saturating_add(*amount).min(cap);
            Ok(format!(
                "figure {slot} took {amount} damage, {} life left",
                m.stats.life.current()
            ))
        }
        Setup::Provoke(from, to) => {
            let attacker = figure_of(game, from, vars)?;
            let target = figure_of(game, to, vars)?;
            let world = game.world_for_script();
            world.provoke(attacker, target, 0);
            Ok(format!("figure {attacker} provoked figure {target}"))
        }
        Setup::RetreatCounter(target, count) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            let m = world.figure_mut(slot).ok_or("no such figure")?;
            m.retreat_count = *count;
            Ok(format!("figure {slot} retreat counter {count}"))
        }
        Setup::Race(target, race) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_for_script();
            let m = world.figure_mut(slot).ok_or("no such figure")?;
            m.race = *race;
            Ok(format!("figure {slot} is now race {race}"))
        }
        Setup::HeroSide(target, direction) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_ref();
            let at = world.figure(slot).ok_or("no such figure")?.cell;
            let sector = world.grid.sector(at);
            let taken: std::collections::BTreeSet<Cell> = world
                .figures()
                .filter(|(i, f)| *i != hero && !f.is_free())
                .map(|(_, f)| f.cell)
                .collect();
            // The nearest free cell on the wanted side: distance first (a melee blow needs an
            // adjacent cell), then the bearing closest to the requested direction.
            let mut best: Option<((i32, i32), Cell)> = None;
            for step in 1..=3i32 {
                for bearing in 0..8u8 {
                    let (dx, dy) = sf_game::Direction::new(bearing).delta();
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(at.x) + dx * step),
                        u16::try_from(i32::from(at.y) + dy * step),
                    ) else {
                        continue;
                    };
                    let c = Cell::new(x, y);
                    if !world.grid.passable(c)
                        || world.grid.sector(c) != sector
                        || taken.contains(&c)
                    {
                        continue;
                    }
                    let off = (i32::from(bearing) - i32::from(*direction)).rem_euclid(8);
                    let rank = (step, off.min(8 - off));
                    if best.is_none_or(|(b, _)| rank < b) {
                        best = Some((rank, c));
                    }
                }
            }
            let (_, spot) = best.ok_or("no free cell beside the figure")?;
            let world = game.world_for_script();
            let h = world.figure_mut(hero).ok_or("the hero is gone")?;
            h.cell = spot;
            h.destination = spot;
            Ok(format!(
                "hero placed at ({}, {}) beside figure {slot} (asked direction {direction})",
                spot.x, spot.y
            ))
        }
        Setup::HeroBeside(target, nearest) => {
            let slot = figure_of(game, target, vars)?;
            let world = game.world_ref();
            let at = world.figure(slot).ok_or("no such figure")?.cell;
            let sector = world.grid.sector(at);
            let taken: std::collections::BTreeSet<Cell> = world
                .figures()
                .filter(|(i, f)| *i != hero && !f.is_free())
                .map(|(_, f)| f.cell)
                .collect();
            let mut best: Option<(u32, Cell)> = None;
            let reach = i32::try_from(*nearest).unwrap_or(3) + 2;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(at.x) + dx),
                        u16::try_from(i32::from(at.y) + dy),
                    ) else {
                        continue;
                    };
                    let c = Cell::new(x, y);
                    let d = crate::looting::octile(c, at);
                    if d < *nearest
                        || !world.grid.passable(c)
                        || world.grid.sector(c) != sector
                        || taken.contains(&c)
                    {
                        continue;
                    }
                    if best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, c));
                    }
                }
            }
            let (_, spot) = best.ok_or("no free cell beside the figure")?;
            let world = game.world_for_script();
            let h = world.figure_mut(hero).ok_or("the hero is gone")?;
            h.cell = spot;
            h.destination = spot;
            Ok(format!(
                "hero placed at ({}, {}) beside figure {slot}",
                spot.x, spot.y
            ))
        }
        Setup::PendingUpdate(_) => Err("pending_update is handled before the game".to_string()),
        Setup::PendingAutomatic(_) => {
            Err("pending_automatic is handled before the game".to_string())
        }
        Setup::ModsHotAdd(_) => Err("mods_hotadd is handled before the game".to_string()),
        Setup::ModsHotAddCleanup(_) => {
            Err("mods_hotadd_cleanup is handled before the game".to_string())
        }
        Setup::LanMismatch(_) => Err("lan_mismatch is handled before the game".to_string()),
        Setup::LanFakeHost(_) => Err("lan_fake_host is handled before the game".to_string()),
        Setup::LanGames(_) => Err("lan_games is handled before the game".to_string()),
    }
}

/// The fake LAN host of `join_lan_arg` (MODREPO-01-149): binds `127.0.0.1:<port>` and answers a
/// joiner's `Discover` with `Announce` and its `Hello` with `Welcome` + `Lobby` (the sf-net
/// message shapes), on a detached thread that ends with the process.
fn spawn_fake_lan_host(port: u16) -> Result<String, String> {
    use sf_net::lobby::{LobbyPlayer, Setup};
    use sf_net::proto::{encode_message, Message, SeatByte, MAGIC, PROTOCOL_VERSION};
    let socket = std::net::UdpSocket::bind(("127.0.0.1", port))
        .map_err(|e| format!("lan_fake_host: bind 127.0.0.1:{port}: {e}"))?;
    let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(100)));
    let local = socket
        .local_addr()
        .map_err(|e| format!("lan_fake_host: {e}"))?;
    std::thread::Builder::new()
        .name("fake-lan-host".to_string())
        .spawn(move || {
            let seats = vec![
                SeatByte {
                    kind: 0,
                    owner: 1,
                    race: 1,
                    team: 0,
                },
                SeatByte {
                    kind: 0,
                    owner: 2,
                    race: 1,
                    team: 0,
                },
            ];
            let setup = Setup {
                levels: vec![1, 1],
                map_stem: "The_Pit".into(),
                slots: seats.clone(),
                difficulty: 1,
                team_limit: 2,
                template: String::new(),
                players: vec![
                    LobbyPlayer {
                        player: 1,
                        name: "Fake Host".into(),
                        ready: true,
                        hero_crc: 0,
                        hero_len: 0,
                    },
                    LobbyPlayer {
                        player: 2,
                        name: "joiner".into(),
                        ready: false,
                        hero_crc: 0,
                        hero_len: 0,
                    },
                ],
                password: false,
                order_stagger: false,
                formation_fight: false,
            };
            let setup_bytes = setup.encode().unwrap_or_default();
            let mut buf = [0u8; 4096];
            loop {
                let Ok((len, from)) = socket.recv_from(&mut buf) else {
                    continue;
                };
                let Ok(message) = sf_net::proto::decode(&buf[..len]) else {
                    continue;
                };
                let replies: Vec<Message> = match message {
                    Message::Discover { magic, version, .. }
                        if magic == MAGIC && version == PROTOCOL_VERSION =>
                    {
                        vec![Message::Announce {
                            magic: MAGIC,
                            version: PROTOCOL_VERSION,
                            name: "Fake Host".into(),
                            map_stem: "The_Pit".into(),
                            seats_used: 1,
                            seats_total: 2,
                            players: vec!["Fake Host".into()],
                            password: false,
                            difficulty: 1,
                        }]
                    }
                    Message::Hello { .. } => vec![
                        Message::Welcome {
                            player: 2,
                            seats: seats.clone(),
                            difficulty: 1,
                            seed: 7,
                            start_tick: 0,
                            session: 1,
                        },
                        Message::Lobby {
                            version: 1,
                            setup: setup_bytes.clone(),
                        },
                    ],
                    Message::Ping { nonce } => vec![Message::Pong { nonce }],
                    _ => Vec::new(),
                };
                for reply in replies {
                    if let Ok(frame) = encode_message(&reply) {
                        let _ = socket.send_to(&frame, from);
                    }
                }
            }
        })
        .map_err(|e| format!("lan_fake_host: thread: {e}"))?;
    Ok(format!("fake LAN host on {local}"))
}

/// The rune board and the summoned heroes of `player` (HERO-01): `board` (the hero places'
/// board items), `workers`, `open`, `runes` (rune page items), `summoned` (figure per place, 0
/// none), `alive` (summoned heroes out in the world), `queue` (heroes waiting in a monument).
fn heroes_json(world: &sf_game::World, player: u16) -> Value {
    let board = world.heroes.board(player);
    let summoned: Vec<u16> = (0..5u8)
        .map(|s| world.summoned_hero(player, s).unwrap_or(0))
        .collect();
    let alive = summoned
        .iter()
        .filter(|f| {
            **f != 0
                && world.figure(**f).is_some_and(|f| {
                    !f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY)
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
        })
        .count();
    let runes: Vec<u16> = world
        .loot
        .inventory(player)
        .map(|i| {
            i.entries
                .iter()
                .filter(|e| e.page == sf_game::heroes::page::RUNES)
                .map(|e| e.item)
                .collect()
        })
        .unwrap_or_default();
    let queued: usize = world
        .rts
        .monuments
        .values()
        .map(|m| {
            m.queue
                .iter()
                .filter(|p| matches!(p.item, sf_game::rts::ProductionItem::Hero(_)))
                .count()
        })
        .sum();
    // The worn set of each character (0 the avatar, k + 1 the hero of place k) and of its
    // figure (HERO-01-11): the two must stay equal.
    let characters: Vec<Value> = (0..=5u8)
        .filter_map(|c| {
            let stored = world.heroes.equipment.get(&(player, c)).copied();
            let figure = if c == 0 {
                world.avatar_of(player)
            } else {
                world.summoned_hero(player, c - 1)
            };
            let worn = figure.and_then(|f| world.figure(f)).map(|f| f.equipment);
            (stored.is_some() || worn.is_some())
                .then(|| json!({"character": c, "figure": figure, "stored": stored, "worn": worn, "record": figure.and_then(|f| world.hero_record_of(f)).map(|r| json!({"level": r.level, "abilities": r.abilities}))}))
        })
        .collect();
    let quick: Vec<Value> = world
        .quick_bar(player)
        .iter()
        .map(|c| {
            c.as_ref()
                .map(|c| json!({"figure": c.figure, "items": c.items}))
        })
        .map(|c| c.unwrap_or(Value::Null))
        .collect();
    let bound: Vec<u8> = {
        let mut all: Vec<u8> = world
            .rts
            .monuments
            .keys()
            .filter_map(|object| world.rts.bound_places.get(object))
            .flatten()
            .copied()
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    json!({
        "characters": characters,
        "quick": quick,
        "board": board.heroes,
        "workers": board.workers,
        "open": world.open_hero_slots_of(player),
        "runes": runes,
        "summoned": summoned,
        "alive": alive,
        "queue": queued,
        // The rune-board places the player's specials hold (RTS-01-44, `RtsState::bound_places`),
        // sorted: a board rune's drop posts its place (`0xFBF`, RTS-01-137) and this list loses it.
        "bound": bound,
    })
}

/// `render.shadow_motion`: the largest frame-to-frame steps of the shadow light and box over the
/// last ten seconds (`sf_render::shadow_motion`).
fn shadow_motion_json() -> Value {
    let (steps, seconds) = sf_render::shadow_motion::last_ten_seconds();
    json!({
        "seconds": seconds,
        "frames": steps.frames,
        "moved": steps.moved,
        "max_degrees": steps.max_degrees,
        "max_shadow_cm": steps.max_shadow_cm,
        "longest_still_seconds": steps.longest_still_seconds,
        "max_texel_phase": steps.max_texel_phase,
        // The sun box and its texel of the last frame, centimetres across the light.
        "box_half_width": sf_render::shadow_motion::last_box().map(|b| b.0),
        "texel_cm": sf_render::shadow_motion::last_box().map(|b| b.1),
        // The original's texel the ground's 16 taps are laid out in: its edge is 3.4 of these.
        "original_texel_cm": sf_render::gpu::last_original_shadow_texel() * 100.0,
    })
}

/// The last frame's cloth figures (PERF-01-106).
fn cloth_figures() -> serde_json::Value {
    let [running, resting, unseen] = sf_render::cloth::figure_counts();
    serde_json::json!({"running": running, "resting": resting, "unseen": unseen})
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn cond(cmp: Cmp, value: Value) -> Cond {
        Cond {
            path: "x".into(),
            cmp,
            value,
        }
    }

    #[test]
    fn comparisons_read_numbers_strings_and_lists() {
        assert!(holds(Some(&json!(5)), &cond(Cmp::Ge, json!(5))));
        assert!(!holds(Some(&json!(4)), &cond(Cmp::Gt, json!(5))));
        assert!(holds(
            Some(&json!("InGame")),
            &cond(Cmp::Eq, json!("InGame"))
        ));
        assert!(holds(Some(&json!(null)), &cond(Cmp::Ne, json!(3))));
        assert!(holds(
            Some(&json!([1, 2, 3])),
            &cond(Cmp::Contains, json!(2))
        ));
        assert!(holds(Some(&json!(true)), &cond(Cmp::Eq, json!(true))));
        // `lacks`: the list without the value; the list with it, and a plain number, fail.
        assert!(holds(Some(&json!([204])), &cond(Cmp::Lacks, json!(106))));
        assert!(!holds(
            Some(&json!([204, 106])),
            &cond(Cmp::Lacks, json!(106))
        ));
        assert!(!holds(
            Some(&json!("a_0106")),
            &cond(Cmp::Lacks, json!("0106"))
        ));
        assert!(!holds(Some(&json!(5)), &cond(Cmp::Lacks, json!(106))));
    }

    /// The negative control: a value that is not there never satisfies a condition.
    #[test]
    fn a_missing_value_fails_every_comparison() {
        for cmp in [
            Cmp::Eq,
            Cmp::Ne,
            Cmp::Lt,
            Cmp::Ge,
            Cmp::Contains,
            Cmp::Lacks,
        ] {
            assert!(!holds(None, &cond(cmp, json!(0))));
        }
    }

    /// round 26: a click that cannot aim says why - the terrain in front, the pick's own reach,
    /// or a hit volume that misses its body - with the figure's number each time.
    #[test]
    fn a_missed_centre_says_what_stands_in_the_way() {
        let hill = centre_miss(7, 40.97, Some(77.55), 100.0);
        assert!(hill.contains("figure 7") && hill.contains("the terrain stands in front"));
        assert!(!hill.contains("disagree"), "{hill}");
        let far = centre_miss(7, 100.0, Some(158.0), 100.0);
        assert!(far.contains("beyond the pick's reach of 100 m"), "{far}");
        for unreached in [None, Some(30.0)] {
            let miss = centre_miss(7, 40.97, unreached, 100.0);
            assert!(miss.contains("disagree"), "{miss}");
        }
    }

    #[test]
    fn the_canvas_maps_onto_the_window_per_axis() {
        assert_eq!(
            canvas_to_window((512.0, 384.0), (2048, 768)),
            (1024.0, 384.0)
        );
    }

    /// L3-10: `setup vip off` clears the VIP flag the setup set before it (the engine's
    /// SetNoFightFlagFalse; the setup used to have no way to end the assist).
    #[test]
    fn the_vip_setup_sets_and_clears_the_flag() {
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        world.insert(
            3,
            sf_game::Figure {
                owner: sf_game::avatar::HERO_OWNER,
                ..sf_game::Figure::default()
            },
        );
        let vip = |w: &sf_game::World| {
            w.figure(3)
                .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::VIP))
        };
        assert!(!vip(&world), "a figure is no VIP to begin with");
        assert!(set_vip(&mut world, 3, true).contains("left alone"));
        assert!(vip(&world), "the setup sets flag 0x10000000");
        assert!(set_vip(&mut world, 3, false).contains("fights again"));
        assert!(!vip(&world), "`off` clears it again");
    }

    /// SETUP-SPAWN-ARMY: `setup spawn` of a unit whose row has no creature (`CreoID` 0, a
    /// monument's army unit) takes the production's path (`army_unit_preview` -> `army_figure`
    /// -> `UnitCatalog::dress_army_unit` around the race's worker-rune creature), with the race
    /// its unit plan, or its base unit for an upgraded unit, names: it stands out owned and
    /// idle, with that race, its own equipment and life above 0. A unit the tables cannot
    /// create stays an error that names the unit.
    #[test]
    fn a_creatureless_army_unit_stands_in_the_productions_body() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.join("data").join("GameData.cff").is_file())
        else {
            eprintln!("skip: no SPELLFORCE_INSTALL");
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        world.set_battle_rules(sf_game::BattleRules::from_database(&db));
        let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
        let catalog = std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(&db));
        world.units = Some(units.clone());
        world.rts.catalog = Some(catalog.clone());
        let spot = Cell::new(5, 5);

        let mut ids: Vec<u16> = catalog
            .plans
            .items
            .values()
            .filter_map(|p| match p.target {
                sf_game::rts::plans::PlanTarget::Unit(u) => Some(u),
                _ => None,
            })
            .chain(
                sf_game::rts::upgrades::UNIT_UPGRADES
                    .iter()
                    .map(|&(_, _, to)| to),
            )
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut tested = 0;
        for unit in ids {
            if !units.unit(unit).is_some_and(|def| def.creo_id == 0)
                || !catalog.army.contains_key(&unit)
            {
                continue;
            }
            let race = catalog
                .army_unit_race(unit)
                .unwrap_or_else(|| panic!("unit {unit}: its plan or base unit gives a race"));
            let slot = spawn_army_unit(&mut world, unit, spot, 6)
                .unwrap_or_else(|err| panic!("unit {unit}: {err}"));
            let figure = world.figure(slot).unwrap();
            let mut dressed = sf_game::Figure::default();
            assert!(
                units.dress_army_unit(&mut dressed, unit),
                "unit {unit} dresses a body"
            );
            assert_eq!(
                figure.race, race,
                "unit {unit}: the race of its plan or base"
            );
            assert_eq!(figure.owner, 6, "unit {unit}");
            assert_eq!(figure.unit_id, unit, "unit {unit}");
            assert_eq!(
                figure.equipment, dressed.equipment,
                "unit {unit}: the army table's equipment"
            );
            assert!(
                figure.equipment.iter().any(|item| *item != 0),
                "unit {unit} wears its own equipment"
            );
            assert!(
                figure.stats.life.max() > 0,
                "unit {unit}: life above 0, got {}",
                figure.stats.life.max()
            );
            assert_eq!(
                figure.job.id,
                sf_game::job::JobId::WARRIOR_NOTHING,
                "unit {unit} stands idle"
            );
            assert!(
                !figure.has_flag(figure_flags::RESERVED_ONLY),
                "unit {unit} stands outside its monument"
            );
            assert_eq!((figure.cell, figure.destination), (spot, spot));
            tested += 1;
        }
        assert!(
            tested > 10,
            "the CreoID 0 army units of the plans and upgrades were tested: {tested}"
        );

        let missing = (1u16..=40)
            .find(|u| catalog.army_unit_race(*u).is_none())
            .expect("a unit id no plan or upgrade names");
        let err = spawn_army_unit(&mut world, missing, spot, 6).unwrap_err();
        assert!(
            err.contains(&format!("unit {missing}")) && err.contains("cannot be created"),
            "an unspawnable unit stays an error that names the unit: {err}"
        );
    }
}
