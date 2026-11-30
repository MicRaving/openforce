// SPDX-License-Identifier: GPL-3.0-or-later
//! The windowed front, made verifiable: a **bounded** run that renders `frames` frames through
//! the same sim-driven scene and the same render path as the offscreen captures, and writes the
//! last one through the same capture contract.
//!
//! `--headless` runs the bounded path with no window at all; without it, a window is opened and
//! the frames are presented, and the artefact is still produced by the bounded path — so a
//! presented run and a headless run cannot disagree about the metadata (`docs/ARCHITECTURE.md` section 5,
//! `docs/AGENT_SURFACE.md` §3 rule 4).
//!
//! Everything this writes goes under a run directory: `--run-dir <relative>` when named, else
//! `.openforce-runs/<id>` under the working directory. Never the working directory itself
//! (`docs/ARCHITECTURE.md` section 5).

use crate::args::Args;
use crate::rundir;
use sf_game::{Figure, GridPlanner, JobTable, MapGrid, World};
use sf_render::{
    err, run_bounded, run_windowed, BoundedCapture, ErrorKind, FigureAssets, MeshSource,
    SceneBuildOptions, SceneContent, WindowOptions, WindowRunRequest, R,
};
use std::path::{Path, PathBuf};

/// Run the front: build the world, build the scene, run the bounded windowed path.
pub fn run_front(args: &Args) -> R<()> {
    let cwd = std::env::current_dir()
        .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;

    let map = args.value("map").map(PathBuf::from);
    let mut world = build_world(map.as_deref())?;
    let steps = args.u64_of("steps")?.unwrap_or(0);
    for _ in 0..steps {
        world.step(&mut GridPlanner);
    }

    let run_id = map
        .as_deref()
        .and_then(Path::file_stem)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "window".to_string());
    let root = rundir::run_root(&cwd, args.value("run-dir"), &run_id)?;

    let tick = match args.u64_of("tick")? {
        Some(t) => t,
        None => world.tick,
    };
    let width = args.u32_of("width")?.unwrap_or(640);
    let height = args.u32_of("height")?.unwrap_or(480);
    let frames = args.u64_of("frames")?.unwrap_or(60);

    let scene = sf_render::build_scene(&world, &scene_options(args, tick)?)?;
    let camera = scene.camera.clone();
    let stats = scene.stats.clone();
    let sim_hash = format!("{:016x}", world.state_hash());

    let out = args.value("out").unwrap_or("frame.png");
    let metadata = match args.value("metadata") {
        Some(m) => m.to_string(),
        None => Path::new(out)
            .with_extension("json")
            .to_string_lossy()
            .into_owned(),
    };
    let capture = BoundedCapture {
        image_path: rundir::resolve_in(&root, out)?,
        metadata_path: rundir::resolve_in(&root, &metadata)?,
        width,
        height,
        tick,
        sim_hash: sim_hash.clone(),
        build: format!("openforce-{}", env!("CARGO_PKG_VERSION")),
    };

    let headless = args.flag("headless");
    let title = args
        .value("title")
        .unwrap_or("OpenForce — bounded front")
        .to_string();
    let report = if headless {
        run_bounded(scene, frames, Some(capture))?
    } else {
        run_windowed(WindowRunRequest {
            scene,
            window: WindowOptions {
                title,
                width,
                height,
                fullscreen: false,
            },
            frames,
            capture: Some(capture),
        })?
    };

    let status = if report.skip_reason.is_some() {
        "skipped"
    } else if report.presented {
        "presented"
    } else {
        "captured"
    };
    let (image, metadata_path, resolution, backend, adapter) = match &report.capture {
        Some(result) => (
            Some(result.image_path.to_string_lossy().into_owned()),
            Some(result.metadata_path.to_string_lossy().into_owned()),
            Some(serde_json::json!(result.metadata.resolution)),
            Some(result.metadata.backend.clone()),
            Some(result.metadata.adapter.clone()),
        ),
        None => (
            None,
            None,
            Some(serde_json::json!([width, height])),
            None,
            report.adapter.clone(),
        ),
    };
    let value = serde_json::json!({
        "status": status,
        "front": if headless { "headless" } else { "windowed" },
        "frames_requested": frames,
        "frames_presented": report.frames_presented,
        "frames_rendered": report.frames_rendered,
        "presented": report.presented,
        "fallback_reason": report.fallback_reason,
        "skip_reason": report.skip_reason,
        "image": image,
        "metadata": metadata_path,
        "tick": tick,
        "sim_hash": sim_hash,
        "rules_hash": format!("{:016x}", world.rules.hash()),
        "mods": world.mods,
        "mods_hash": world.mods_hash,
        "resolution": resolution,
        "backend": backend,
        "adapter": adapter,
        "camera": camera,
        "stats": stats,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&value)
            .map_err(|e| err(ErrorKind::Internal, format!("serialise run report: {e}")))?
    );
    eprintln!(
        "openforce: {status} — {} frame(s) rendered, {} presented{}",
        report.frames_rendered,
        report.frames_presented,
        match (&report.fallback_reason, &report.skip_reason) {
            (Some(r), _) => format!("; window fallback: {r}"),
            (None, Some(r)) => format!("; skipped: {r}"),
            _ => String::new(),
        }
    );
    Ok(())
}

/// Build the world: the named map's real grid, or a probe world with one figure so a mesh-only
/// scene has a node to draw at. Both paths are the ones the offscreen capture uses. The game
/// world's random stream is the engine's own new-game seed, so there is no seed to choose.
pub fn build_world(map: Option<&Path>) -> R<World> {
    match map {
        Some(path) => sf_render::world_from_map_file(path),
        None => {
            let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
            world.insert(1, Figure::default());
            Ok(world)
        }
    }
}

/// The scene options the CLI's flags describe; identical to the fields `render.capture` reads,
/// so the windowed front draws the same scene the offscreen capture would.
pub fn scene_options(args: &Args, tick: u64) -> R<SceneBuildOptions> {
    let mut object = args.value("object-mesh").map(MeshSource::new);
    if let Some(source) = object.as_mut() {
        source.texture = args.value("object-texture").map(PathBuf::from);
    }
    let figure = args.value("figure-mesh").map(|mesh| {
        let mut figure = FigureAssets::new(mesh);
        figure.skin = args.value("figure-skin").map(PathBuf::from);
        figure.skeleton = args.value("figure-skeleton").map(PathBuf::from);
        figure.animation = args.value("figure-animation").map(PathBuf::from);
        figure.texture = args.value("figure-texture").map(PathBuf::from);
        figure
    });
    let camera = None;
    Ok(SceneBuildOptions {
        content: SceneContent {
            object,
            figure,
            terrain_texture: args.value("terrain-texture").map(PathBuf::from),
            texture_root: args.value("texture-root").map(PathBuf::from),
        },
        tick,
        placeholder_objects: args.flag("placeholder"),
        camera,
        ..SceneBuildOptions::default()
    })
}
