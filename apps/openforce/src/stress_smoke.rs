// SPDX-License-Identifier: GPL-3.0-or-later
//! The stress bench (`--stress`, ours, perf-r38; owner finding H13/J16): 256 casters beside
//! Greyfell's human monument, half the player's and half hostile, fighting with the live battle
//! AI, drawn offscreen at 1920x1080 by one persistent renderer, every frame measured, until most
//! are dead.
//!
//! Per tick: the sim's stages ([`sf_game::probe`]). Per frame: the app's spans (figure motion,
//! camera, pose, effects, HUD, marks), the upload of the frame to the renderer, the renderer's CPU
//! spans (`sf_render::perf`), the wait for the GPU and, with `OPENFORCE_GPU_PROFILE=1`, each GPU
//! pass. The report gives the mean, the median and the 95th percentile of each.
//!
//! `OPENFORCE_STRESS_FRAMES` (default 2000, stopping early once a quarter of the casters stands)
//! sets the measured frames, `OPENFORCE_STRESS_COUNT` (default 256) the figures,
//! `OPENFORCE_STRESS_UNITS` (`friend,enemy`) the two unit ids, `OPENFORCE_STRESS_ORDER=0` leaves
//! the player's side standing (the r38 one-sided fight), and `OPENFORCE_STRESS_SIM_ONLY=1` runs
//! the sim with no GPU (the whole fight in seconds, no drawing noise).
//! Each frame steps the sim one tick, so the fight moves ten times faster than in play: the
//! per-tick numbers are the sim's cost, the per-frame numbers the drawing's.

use super::*;
use sf_game::figure::figure_flags;
use sf_game::Cell;
use std::collections::BTreeMap;
use std::time::Instant;

/// The frame's size.
const W: u32 = 1920;
const H: u32 = 1080;
/// Frames run before the measured ones (the clips load, the casts start).
const WARMUP: usize = 60;

/// Whether the bench asks for the poses late, as the window does (`OPENFORCE_LATE_POSES=0`: no).
fn late_poses_wanted() -> bool {
    std::env::var("OPENFORCE_LATE_POSES").ok().as_deref() != Some("0")
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// Mean, median and 95th percentile of a series (milliseconds).
fn summary(values: &[f64]) -> serde_json::Value {
    if values.is_empty() {
        return serde_json::Value::Null;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let pick = |q: f64| {
        let i = ((sorted.len() - 1) as f64 * q).round() as usize;
        sorted.get(i).copied().unwrap_or(0.0)
    };
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let r = |v: f64| (v * 1000.0).round() / 1000.0;
    serde_json::json!({"mean": r(mean), "p50": r(pick(0.5)), "p95": r(pick(0.95)), "max": r(pick(1.0))})
}

#[derive(Default)]
struct Series(BTreeMap<String, Vec<f64>>);

impl Series {
    fn push(&mut self, name: &str, ms: f64) {
        self.0.entry(name.to_string()).or_default().push(ms);
    }
    /// Pad the series that did not appear this frame with 0, so every series has `n` values.
    fn pad(&mut self, n: usize) {
        for v in self.0.values_mut() {
            v.resize(n, 0.0);
        }
    }
    fn report(&self) -> serde_json::Value {
        let map: serde_json::Map<String, serde_json::Value> = self
            .0
            .iter()
            .map(|(k, v)| (k.clone(), summary(v)))
            .collect();
        serde_json::Value::Object(map)
    }
}

impl Shell {
    /// Where the owner's test stands the casters: Greyfell's human monument (kind 0x303, race 1)
    /// nearest the hero, else the nearest monument of any race, else the hero's own cell. The
    /// hero starts beside the human monument, so this is "next to the human monument".
    fn stress_centre(&self) -> Option<Cell> {
        let game = self.game.as_deref()?;
        let world = game.world_ref();
        let hero = world.figure(game.hero())?.cell;
        let dist = |c: Cell| {
            let dx = i32::from(hero.x) - i32::from(c.x);
            let dy = i32::from(hero.y) - i32::from(c.y);
            dx * dx + dy * dy
        };
        let pick = |human: bool| {
            world
                .rts
                .monuments
                .values()
                .filter(|m| !human || m.race() == Some(1))
                .min_by_key(|m| dist(m.cell))
                .map(|m| m.cell)
        };
        pick(true).or_else(|| pick(false)).or(Some(hero))
    }

    /// The two caster units: given, or the unit rows with the most offensive spells of reach 5
    /// or more (one for each side, distinct when the data has two).
    fn stress_units(&self) -> Option<(u16, u16)> {
        if let Ok(v) = std::env::var("OPENFORCE_STRESS_UNITS") {
            let mut parts = v.split(',').filter_map(|p| p.trim().parse::<u16>().ok());
            if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
                return Some((a, b));
            }
        }
        let world = self.game.as_deref()?.world_ref();
        let units = world.units.as_ref()?;
        let mut scored: Vec<(usize, u8, u16)> = Vec::new();
        for unit in 1..=u16::MAX {
            let Some(def) = units.unit(unit) else {
                continue;
            };
            let offensive = world
                .handlers
                .spells
                .unit_spells(unit)
                .iter()
                .filter(|s| {
                    world.handlers.spells.row(**s).is_some_and(|r| {
                        r.relation == sf_game::spells::relation::ENEMY && r.max_range >= 5
                    })
                })
                .count();
            if offensive > 0 && (4..=20).contains(&def.level) {
                scored.push((offensive, def.level, unit));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        for (n, level, unit) in scored.iter().take(40) {
            let race = units.unit(*unit).map_or(0, |d| d.race);
            eprintln!("stress: caster unit {unit} (level {level}, race {race}, {n} offensive)");
        }
        let race = |u: u16| units.unit(u).map_or(0, |d| d.race);
        // The enemy side is the clans' (owner 0): a race hostile to the friends' race, which the
        // battle AI attacks on sight (0x006DA2C0's faction matrix).
        let rules = world.battle.as_ref()?;
        // The pair of the most offensive spells whose levels are closest (a fight that lasts).
        let mut best: Option<(usize, u8, u16, u16)> = None;
        for f in &scored {
            for e in &scored {
                if rules.relation(race(e.2), race(f.2)) >= 0 {
                    continue;
                }
                let key = (f.0 + e.0, u8::MAX - f.1.abs_diff(e.1), f.2, e.2);
                if best.is_none_or(|b| (key.0, key.1) > (b.0, b.1)) {
                    best = Some(key);
                }
            }
        }
        let pair = best.map(|b| (b.2, b.3));
        if let Some((f, e)) = pair {
            let row = |u: u16| scored.iter().find(|s| s.2 == u).map(|s| (s.1, s.0));
            eprintln!(
                "stress: pair friend {f} (level {:?}, {:?} offensive, race {}) vs enemy {e} \
                 (level {:?}, {:?} offensive, race {})",
                row(f).map(|r| r.0),
                row(f).map(|r| r.1),
                race(f),
                row(e).map(|r| r.0),
                row(e).map(|r| r.1),
                race(e),
            );
        }
        pair
    }

    /// Put `count` figures of `unit` for `owner` around `centre` (in blocks of up to 81 cells
    /// spreading away from the centre in `x` by `away`); the slots placed.
    fn stress_spawn(
        &mut self,
        unit: u16,
        owner: u16,
        centre: Cell,
        away: i32,
        count: usize,
    ) -> Vec<u16> {
        let Some(game) = self.game.as_deref_mut() else {
            return Vec::new();
        };
        let world = game.world_for_script();
        let mut taken = Vec::new();
        let mut slots = Vec::new();
        let blocks = (0..4).flat_map(|bx: i32| {
            [0, -1, 1, -2, 2].into_iter().map(move |by: i32| {
                Cell::new(
                    (i32::from(centre.x) + away * bx * 9).clamp(1, 1022) as u16,
                    (i32::from(centre.y) + by * 9).clamp(1, 1022) as u16,
                )
            })
        });
        'blocks: for block in blocks {
            while slots.len() < count {
                let Some(cell) = world.spawn_cell(block, &taken) else {
                    continue 'blocks;
                };
                taken.push(cell);
                match world.spawn_figure(unit, cell, owner) {
                    Some(slot) => slots.push(slot),
                    None => break 'blocks,
                }
            }
            break;
        }
        world.learn_unit_spells();
        slots
    }

    pub(super) fn smoke_stress(&mut self) -> R<serde_json::Value> {
        // The opening cutscene first: the bench draws the game's own view. `OPENFORCE_STRESS_CUTSCENE_TICKS`
        // (ours, simcore-r46) bounds the wait: a run whose cutscene never ends ticks the world past
        // its end (a cutscene that started after the 200-tick floor never finishes here, and the
        // unbounded loop ran until the process was killed - the same command stream every run,
        // so the fight and its hash stay comparable).
        let cap = env_usize("OPENFORCE_STRESS_CUTSCENE_TICKS", 3000);
        for _ in 0..cap {
            if !self.game.as_deref().is_some_and(Game::in_cutscene) && self.game_ticks() > 200 {
                break;
            }
            if !self.tick() {
                break;
            }
        }
        let cutscene_ticks = self.game_ticks();
        let (friend_unit, enemy_unit) = self
            .stress_units()
            .ok_or_else(|| err(ErrorKind::Schema, "no caster unit in the data"))?;
        let count = env_usize("OPENFORCE_STRESS_COUNT", 256);
        let frames = env_usize("OPENFORCE_STRESS_FRAMES", 2000);
        let (hero, player) = {
            let game = self
                .game
                .as_deref_mut()
                .ok_or_else(|| err(ErrorKind::Schema, "no game"))?;
            let hero = game.hero();
            let world = game.world_for_script();
            let f = world
                .figure_mut(hero)
                .ok_or_else(|| err(ErrorKind::Schema, "no hero"))?;
            // The camera follows the hero: it must outlive the fight.
            f.flags |= figure_flags::UNKILLABLE;
            (hero, f.owner)
        };
        // The owner's test stands the casters beside Greyfell's human monument; the hero starts
        // next to it, so the monument is the nearest one of the human race (0x303).
        let centre = self
            .stress_centre()
            .ok_or_else(|| err(ErrorKind::Schema, "no spawn centre"))?;
        eprintln!("stress: spawn centre {centre:?} (hero {hero})");
        let side = |dx: i32| Cell::new((i32::from(centre.x) + dx).clamp(1, 1022) as u16, centre.y);
        // The bench camera follows the hero (`bench_frame` centres on it): stand the hero at the
        // friends' side of the monument, where the player of the owner's test stands, so the whole
        // fight is on screen (the r38 bench spawned on the hero; here the monument owns the spot).
        if let Some(game) = self.game.as_deref_mut() {
            if let Some(f) = game.world_for_script().figure_mut(hero) {
                f.cell = side(-6);
            }
        }
        let friends = self.stress_spawn(friend_unit, player, side(-6), -1, count / 2);
        let enemies = self.stress_spawn(enemy_unit, 0, side(6), 1, count - count / 2);
        // The owner's test lets both sides fight. The hostile side engages on sight; the player's
        // side is ordered onto it, as a player does after box-selecting the group (INPUT-01-04).
        // `OPENFORCE_STRESS_ORDER=0` leaves the player's side standing (the r38 behaviour).
        if std::env::var("OPENFORCE_STRESS_ORDER").ok().as_deref() != Some("0") {
            if let Some(game) = self.game.as_deref_mut() {
                let world = game.world_for_script();
                if !enemies.is_empty() {
                    for (i, &f) in friends.iter().enumerate() {
                        if let Some(&e) = enemies.get(i % enemies.len()) {
                            world.order_attack(f, e);
                        }
                    }
                }
            }
        }
        if let Some(game) = self.game.as_deref_mut() {
            // The widest standard view: the whole fight on screen (`OPENFORCE_STRESS_ZOOM`
            // picks another step, 0 the closest).
            game.set_zoom_step(env_usize("OPENFORCE_STRESS_ZOOM", 2));
        }

        // `OPENFORCE_STRESS_SIM_ONLY=1`: the sim alone, no GPU — the fight's cost without the
        // drawing, and fast enough to run the whole fight to its end.
        if std::env::var("OPENFORCE_STRESS_SIM_ONLY").ok().as_deref() == Some("1") {
            return self.smoke_stress_sim(&friends, &enemies, count, frames, cutscene_ticks);
        }

        let context = sf_render::gpu::GpuContext::create()?
            .ok_or_else(|| err(ErrorKind::Schema, "no GPU adapter"))?;
        let format = sf_render::perf::BenchTarget::FORMAT;
        let bench = sf_render::perf::BenchTarget::new(&context, W, H);

        let game = self
            .game
            .as_deref_mut()
            .ok_or_else(|| err(ErrorKind::Schema, "no game"))?;
        let mut scene = game.scene();
        let mut renderer = sf_render::gpu::GpuRenderer::new(&context, &scene, format)?;
        let mut attached: Option<std::sync::Arc<sf_render::effects::EffectArt>> = None;
        let mut rebuilds = 0u32;

        let mut series = Series::default();
        let mut measured = 0usize;
        let mut casts_seen = 0usize;
        let mut effects_max = 0usize;
        let mut alive_end = (0usize, 0usize);
        let shot = std::env::var_os("OPENFORCE_STRESS_SHOT").is_some();
        let sun_view = std::env::var("OPENFORCE_STRESS_SUN_VIEW").ok().as_deref() == Some("1");
        if std::env::var("OPENFORCE_STRESS_PIN").ok().as_deref() == Some("1") {
            // Comparable captures: every clock follows the sim's ticks.
            crate::scenario::pin_for_bench();
        }
        // The window's late poses (perf2-r39), unless `OPENFORCE_LATE_POSES=0` asks for the
        // old way (every figure posed in the frame).
        sf_render::set_late_poses(late_poses_wanted());
        if std::env::var("OPENFORCE_STRESS_DEVMENU").ok().as_deref() == Some("1") {
            // The developer menu open over the HUD: its frame cost is what the bench times.
            game.bench_open_devmenu();
        }
        crate::perf_probe::start_sim();
        let started = Instant::now();
        for frame_index in 0..WARMUP + frames {
            // One tick.
            let _ = crate::perf_probe::take_sim();
            let t = Instant::now();
            game.step_once();
            game.refresh_view();
            let tick_ms = t.elapsed().as_secs_f64() * 1000.0;
            let (stages, calls) = crate::perf_probe::take_sim();

            // A grown scene: extend or rebuild the renderer, as the window does.
            let mut changed = false;
            if let Some(next) = game.take_scene_change() {
                if !renderer.extend(&context, &next)? {
                    renderer = sf_render::gpu::GpuRenderer::new(&context, &next, format)?;
                    attached = None;
                }
                scene = next;
                rebuilds += 1;
                changed = true;
            }
            if let Some(art) = game.effect_art() {
                if !attached
                    .as_ref()
                    .is_some_and(|a| std::sync::Arc::ptr_eq(a, &art))
                {
                    renderer.attach_effects(&context, &art)?;
                    attached = Some(art);
                }
            }

            // One frame.
            crate::perf_probe::begin_frame();
            let frame = game.bench_frame((W, H), 0.1);
            let app_spans = crate::perf_probe::end_frame();
            let t = Instant::now();
            // `OPENFORCE_STRESS_SUN_VIEW=1`: a camera low over the fight, facing the sun (the
            // godray assessment; the standard view looks down and never frames the sun).
            let camera = if sun_view {
                let sun = sf_render::math::Vec3::from_array(renderer.light().sun_dir)
                    .normalize_or(sf_render::math::Vec3::Y);
                let flat = sf_render::math::Vec3::new(sun.x, 0.0, sun.z)
                    .normalize_or(sf_render::math::Vec3::new(1.0, 0.0, 0.0));
                let focus = frame.camera.target;
                // A low eye behind the fight, pitched up until the sun is just inside the top
                // of the frame: the figures and trees stand against the sky around it.
                let eye = focus - flat.scale(16.0) + sf_render::math::Vec3::new(0.0, 8.0, 0.0);
                let elevation = sun.y.clamp(-1.0, 1.0).asin();
                let pitch = elevation - 22f32.to_radians();
                let aim = (flat.scale(pitch.cos()) + sf_render::math::Vec3::Y.scale(pitch.sin()))
                    .normalize_or(flat);
                let mut c = sf_render::Camera::look_at(
                    eye,
                    eye + aim.scale(50.0),
                    sf_render::math::Vec3::Y,
                )
                .with_clip(0.4, 30_000.0);
                c.fov_y_degrees = 55.0;
                if frame_index == 0 {
                    eprintln!(
                        "stress: sun view eye {eye:?} aim {aim:?} sun {sun:?} game camera {:?} -> {:?}",
                        frame.camera.eye, frame.camera.target
                    );
                }
                c
            } else {
                frame.camera
            };
            renderer.set_camera(camera);
            if let Some(day) = frame.day_fraction {
                renderer.set_day_fraction(day);
            }
            renderer.set_weather_clock(frame.tick);
            if let Some(kind) = frame.weather {
                renderer.set_weather_for_transition(
                    kind,
                    frame.weather_transition,
                    frame.weather_hold,
                );
            }
            if let Some(on) = frame.precipitation {
                renderer.set_precipitation(on);
            }
            if let Some(seconds) = frame.clock {
                renderer.set_clock(Some(seconds));
            }
            if let Some((look, flash)) = frame.sea {
                renderer.set_sea_look(look, flash);
            }
            for (at, strength) in &frame.splashes {
                renderer.splash(*at, *strength);
            }
            renderer.set_fog_shift(frame.fog_shift);
            renderer.set_node_transforms(&frame.transforms);
            renderer.set_fog_veil(&sf_render::VeilSource::fog_veil(game));
            renderer.set_node_fades(&frame.fades);
            renderer.set_node_looks(&frame.looks);
            renderer.set_silhouette_nodes(&frame.silhouette);
            let effects_len = frame.effects.as_ref().map_or(0, |b| b.vertices.len());
            renderer.set_effect_batch(frame.effects.clone().unwrap_or_default());
            let setup_ms = t.elapsed().as_secs_f64() * 1000.0;
            // The figures' poses for the nodes this frame draws, as the window asks for them.
            let drawn_started = Instant::now();
            let drawn = renderer.drawn_figure_nodes(&scene, W, H);
            let drawn_ms = drawn_started.elapsed().as_secs_f64() * 1000.0;
            let late_started = Instant::now();
            let late_updates = sf_render::LiveApp::late_mesh_updates(game, &drawn);
            let late_ms = late_started.elapsed().as_secs_f64() * 1000.0;
            let mesh_started = Instant::now();
            for update in frame.mesh_updates.iter().chain(&late_updates) {
                renderer.apply_mesh_update(&context.queue, update);
            }
            let mesh_ms = mesh_started.elapsed().as_secs_f64() * 1000.0;
            let upload_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            bench.render(&context, &renderer, &scene);
            let render_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            let gpu = renderer.read_gpu_timings(&context.device);
            sf_render::perf::BenchTarget::wait(&context);
            let wait_ms = t.elapsed().as_secs_f64() * 1000.0;

            effects_max = effects_max.max(effects_len);
            let world = game.world_ref();
            let live = |slots: &[u16]| {
                slots
                    .iter()
                    .filter(|s| {
                        world
                            .figure(**s)
                            .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
                    })
                    .count()
            };
            let alive_now = (live(&friends), live(&enemies));
            alive_end = alive_now;
            let casting = world
                .figures()
                .filter(|(_, f)| !f.is_free() && matches!(f.job.id.0, 7 | 43 | 103 | 138))
                .count();
            casts_seen = casts_seen.max(casting);
            if shot && (frame_index == WARMUP || frame_index + 1 == WARMUP + frames) {
                if let Ok(image) = bench.read(&context) {
                    let path = std::path::PathBuf::from(format!("stress_{frame_index:04}.png"));
                    let _ = sf_render::capture::write_png(&path, &image);
                }
            }
            if frame_index < WARMUP || changed {
                continue;
            }
            measured += 1;
            series.push("tick.total", tick_ms);
            series.push("count.casting", casting as f64);
            series.push("count.fx_vertices", effects_len as f64);
            let mut sim_sum = 0.0;
            for (stage, ms) in &stages {
                series.push(&format!("tick.{}", stage.name()), *ms);
                sim_sum += ms;
            }
            series.push("tick.app_and_scripts", (tick_ms - sim_sum).max(0.0));
            for (stage, n) in &calls {
                if matches!(
                    stage,
                    sf_game::probe::Stage::Path | sf_game::probe::Stage::Battle
                ) {
                    series.push(&format!("count.{}_calls", stage.name()), f64::from(*n));
                }
            }
            for (name, ms) in &app_spans {
                series.push(&format!("frame.app.{name}"), *ms);
            }
            series.push("frame.late_pose", late_ms);
            series.push("count.late_poses", late_updates.len() as f64);
            series.push("frame.setup", setup_ms);
            series.push("frame.drawn_figure_nodes", drawn_ms);
            series.push("frame.mesh_upload", mesh_ms);
            series.push("frame.upload", upload_ms);
            series.push("frame.render_to", render_ms);
            for (name, ms) in &renderer.last_timings().spans {
                series.push(&format!("frame.render.{name}"), *ms);
            }
            series.push("frame.gpu_wait", wait_ms);
            let mut gpu_sum = 0.0;
            for (name, ms) in &gpu {
                series.push(&format!("gpu.{name}"), *ms);
                gpu_sum += ms;
            }
            if !gpu.is_empty() {
                series.push("gpu.total", gpu_sum);
            }
            series.pad(measured);
            // The owner's test runs until most are dead: stop once a quarter of the casters
            // still stands (after at least a second of measured frames).
            if measured >= 60 && alive_now.0 + alive_now.1 <= count / 4 {
                break;
            }
        }
        crate::perf_probe::stop_sim();
        let stats = renderer.last_stats();
        let _ = hero;
        Ok(serde_json::json!({
            "units": [friend_unit, enemy_unit],
            "spawned": [friends.len(), enemies.len()],
            "alive_at_end": [alive_end.0, alive_end.1],
            "frames": measured,
            "wall_s": started.elapsed().as_secs_f64(),
            "renderer_rebuilds": rebuilds,
            "most_casting_at_once": casts_seen,
            "effects_batch_max": effects_max,
            "adapter": format!("{} ({:?})", context.info.name, context.info.backend),
            "last_stats": {
                "draws": stats.draws, "triangles": stats.triangles, "nodes": stats.nodes,
                "casters": stats.casters, "shadow_draws": stats.shadow_draws,
                "static_shadow_redrawn": stats.static_shadow_redrawn,
            },
            "ms": series.report(),
        }))
    }

    fn game_ticks(&self) -> u64 {
        self.game.as_deref().map_or(0, Game::ticks_run)
    }

    /// The sim alone (`OPENFORCE_STRESS_SIM_ONLY=1`): step the world and report the tick's stages
    /// with no GPU, so the whole fight (the owner's "until most are dead") runs in seconds and
    /// the numbers carry no drawing or present noise.
    fn smoke_stress_sim(
        &mut self,
        friends: &[u16],
        enemies: &[u16],
        count: usize,
        frames: usize,
        cutscene_ticks: u64,
    ) -> R<serde_json::Value> {
        let game = self
            .game
            .as_deref_mut()
            .ok_or_else(|| err(ErrorKind::Schema, "no game"))?;
        let mut series = Series::default();
        let mut measured = 0usize;
        let mut alive_end = (0usize, 0usize);
        let mut most_casting = 0usize;
        let mut tick_fold = 0u64;
        crate::perf_probe::start_sim();
        let started = Instant::now();
        for frame_index in 0..WARMUP + frames {
            let _ = crate::perf_probe::take_sim();
            let t = Instant::now();
            game.step_once();
            game.refresh_view();
            let tick_ms = t.elapsed().as_secs_f64() * 1000.0;
            let (stages, calls) = crate::perf_probe::take_sim();
            if frame_index < WARMUP {
                continue;
            }
            measured += 1;
            // The world's state hash of this tick (ours, simcore-r46): the bench's determinism
            // check, two runs of one command stream must agree on every tick's value.
            let tick_hash = game.world_ref().state_hash();
            series.push("tick.total", tick_ms);
            let mut sim_sum = 0.0;
            for (stage, ms) in &stages {
                series.push(&format!("tick.{}", stage.name()), *ms);
                sim_sum += ms;
            }
            series.push("tick.app_and_scripts", (tick_ms - sim_sum).max(0.0));
            for (stage, n) in &calls {
                if matches!(
                    stage,
                    sf_game::probe::Stage::Path | sf_game::probe::Stage::Battle
                ) {
                    series.push(&format!("count.{}_calls", stage.name()), f64::from(*n));
                }
            }
            let world = game.world_ref();
            let live = |slots: &[u16]| {
                slots
                    .iter()
                    .filter(|s| {
                        world
                            .figure(**s)
                            .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
                    })
                    .count()
            };
            alive_end = (live(friends), live(enemies));
            let casting = world
                .figures()
                .filter(|(_, f)| !f.is_free() && matches!(f.job.id.0, 7 | 43 | 103 | 138))
                .count();
            most_casting = most_casting.max(casting);
            series.push("count.casting", casting as f64);
            // The measured ticks' hashes, folded in order (ours, simcore-r46): equal to the
            // fold of any other run of the same command stream.
            tick_fold = tick_fold
                .wrapping_mul(0x0000_0100_0000_01b3)
                .wrapping_add(tick_hash);
            series.pad(measured);
            if measured >= 60 && alive_end.0 + alive_end.1 <= count / 4 {
                break;
            }
        }
        crate::perf_probe::stop_sim();
        Ok(serde_json::json!({
            "mode": "sim_only",
            "cutscene_ticks": cutscene_ticks,
            "spawned": [friends.len(), enemies.len()],
            "alive_at_end": [alive_end.0, alive_end.1],
            "frames": measured,
            "most_casting_at_once": most_casting,
            "wall_s": started.elapsed().as_secs_f64(),
            "sim_hash": format!("{:016x}", game.world_ref().state_hash()),
            "ticks_hash": format!("{tick_fold:016x}"),
            "ms": series.report(),
        }))
    }
}
