// SPDX-License-Identifier: GPL-3.0-or-later
//! `openforce-sf2`: SpellForce 2 in OpenForce's renderer, from the player's own install.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use openforce_sf2::boot::{campaign_by_name, BootOptions};
use openforce_sf2::{GameOptions, Sf2Game};
use sf_render::{run_live, WindowOptions};

const USAGE: &str = "usage: openforce-sf2 [options]
  --install DIR       the install of the campaign's product (else SPELLFORCE2_INSTALL)
  --campaign NAME     shadowwars (default) or dragonstorm
  --seed N            the seed of a new campaign
  --load FILE         load a campaign save instead of starting a campaign
  --save-dir DIR      where F5 writes and F9 reads
  --window WxH        the window's size (default 1280x720)
  --fullscreen        borderless over the monitor
  --max-frames N      end after N presented frames
  --capture FILE.png  write the picture of the last bounded frame (or of --capture-frame)
  --capture-frame N   the frame --capture writes
  --scenario NAME     play a scenario (apps/openforce-sf2/scenarios) or a .scn path
  --run-dir DIR       where a scenario writes its captures, log.json and probe.json
keys: WASD/arrows/screen edge pan, wheel zoom, Q/E and middle drag rotate, Space centre on the
avatar, left click walk, 1-7 answer, F5/F9 quicksave/load, P pause, Esc quit";

/// The command line.
#[derive(Debug, Default)]
struct Args {
    boot: BootOptions,
    game: GameOptions,
    window: Option<(u32, u32)>,
    fullscreen: bool,
    max_frames: Option<u64>,
    capture: Option<PathBuf>,
    capture_frame: Option<u64>,
    scenario: Option<String>,
    run_dir: Option<PathBuf>,
    help: bool,
}

fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    (w >= 320 && h >= 200 && w <= 16384 && h <= 16384).then_some((w, h))
}

fn parse(words: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or_else(|| format!("{word} needs a value"));
        let number = |text: String| {
            text.parse::<u64>()
                .map_err(|_| format!("{text} is not a number"))
        };
        match word.as_str() {
            "--install" => args.boot.install = Some(value()?.into()),
            "--campaign" => {
                let name = value()?;
                args.boot.campaign =
                    campaign_by_name(&name).ok_or_else(|| format!("unknown campaign {name}"))?;
            }
            "--seed" => args.boot.seed = number(value()?)?,
            "--load" => args.boot.load = Some(value()?.into()),
            "--save-dir" => args.game.save_dir = value()?.into(),
            "--window" => {
                let text = value()?;
                args.window = Some(parse_size(&text).ok_or_else(|| format!("{text} is not WxH"))?);
            }
            "--fullscreen" => args.fullscreen = true,
            "--max-frames" => args.max_frames = Some(number(value()?)?),
            "--capture" => args.capture = Some(value()?.into()),
            "--capture-frame" => args.capture_frame = Some(number(value()?)?),
            "--scenario" => args.scenario = Some(value()?),
            "--run-dir" => args.run_dir = Some(value()?.into()),
            "--help" | "-h" => args.help = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if args.capture.is_some() && args.capture_frame.or(args.max_frames).is_none() {
        return Err("--capture needs --capture-frame or --max-frames".to_string());
    }
    if args.run_dir.is_some() && args.scenario.is_none() {
        return Err("--run-dir needs --scenario".to_string());
    }
    Ok(args)
}

fn run(args: Args) -> Result<u8, String> {
    sf_render::gpu::exit_on_device_errors();
    if let Some(name) = args.scenario.as_deref() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        return openforce_sf2::scenario::run(&root, name, args.run_dir.as_deref(), &args.boot);
    }
    let (width, height) = args.window.unwrap_or((1280, 720));
    println!("openforce-sf2: loading {}...", args.boot.campaign.name());
    let mut game = Sf2Game::new(&args.boot, args.game).map_err(|e| e.to_string())?;
    let probe = game.probe();
    println!(
        "map {}: {} figures drawn, {} boxed, {} things drawn, {} boxes, {} water bodies, \
         {} script build failures",
        probe.map,
        probe.render_figures_drawn,
        probe.render_figures_failed,
        probe.render_things_drawn,
        probe.render_boxes,
        probe.render_water_regions,
        probe.script_build_failures
    );
    if let Some(path) = args.capture {
        let frame = args.capture_frame.or(args.max_frames).unwrap_or(1);
        game.capture_at(frame, path);
    }
    let scene = game.initial_scene();
    // An automated bounded run takes one of the machine's window slots (`docs/TESTING.md`).
    let _slots = args.max_frames.map(|_| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        sf_testkit::slots::take(
            &sf_testkit::slots::slot_home(&root),
            sf_testkit::slots::slots_for_width(width),
            false,
        )
    });
    let options = WindowOptions {
        title: "OpenForce - SpellForce 2".to_string(),
        width,
        height,
        fullscreen: args.fullscreen,
    };
    let report =
        run_live(&scene, &options, &mut game, args.max_frames).map_err(|e| e.to_string())?;
    report_run(&game, report.frames_presented, &report.adapter);
    match game.captured() {
        Some(Err(e)) => Err(format!("capture failed: {e}")),
        _ => Ok(0),
    }
}

fn report_run(game: &Sf2Game, presented: u64, adapter: &str) {
    let stats = game.stats();
    let probe = game.probe();
    println!("adapter: {adapter}");
    println!(
        "frames presented {presented}, app frames {}, ticks {}, scene growths {}, rebuilds {}",
        stats.frames, stats.ticks, stats.growths, stats.rebuilds
    );
    for line in openforce_sf2::app::frame_report(stats) {
        println!("{line}");
    }
    println!(
        "tick {}, fired {} ({} distinct), lines {}, unknown classes {}, unmodelled {}",
        probe.tick,
        probe.script_fired,
        probe.script_fired_distinct,
        probe.script_lines,
        probe.script_unknown_classes,
        probe.script_unmodelled
    );
    println!(
        "figures {} in the world, {} drawn, {} boxed; errors {}",
        probe.world_figures, probe.render_figures_drawn, probe.render_figures_failed, probe.errors
    );
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("openforce-sf2: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("openforce-sf2: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_arguments_are_read() {
        let args = parse(words(
            "--campaign dragonstorm --seed 7 --max-frames 300 --capture a.png --window 800x600",
        ))
        .unwrap();
        assert_eq!(args.boot.campaign.name(), "Dragon Storm");
        assert_eq!(args.boot.seed, 7);
        assert_eq!(args.max_frames, Some(300));
        assert_eq!(args.window, Some((800, 600)));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for bad in [
            "--seed x",
            "--campaign nope",
            "--window 10x10",
            "--install",
            "--capture a.png",
            "--what",
            "--run-dir target/x",
        ] {
            assert!(parse(words(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_scenario_named_with_its_run_folder_is_read() {
        let args = parse(words(
            "--scenario sf2_m3_ironfields --run-dir target/sf2-scenario-runs/demo",
        ))
        .unwrap();
        assert_eq!(args.scenario.as_deref(), Some("sf2_m3_ironfields"));
        assert_eq!(
            args.run_dir.as_deref(),
            Some(Path::new("target/sf2-scenario-runs/demo"))
        );
        let plain = parse(words("--scenario apps/openforce-sf2/scenarios/x.scn")).unwrap();
        assert!(plain.run_dir.is_none());
        assert!(plain.scenario.is_some());
    }
}
