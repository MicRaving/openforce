// SPDX-License-Identifier: GPL-3.0-or-later
//! The command line: the headless installation (the proof path and a scripted install), the
//! scripted window capture, the mod-pack probe, and the window itself with no arguments.

use std::path::PathBuf;

use crate::job::{Plan, Upscale};

/// One step of a scripted window run, carried out one per frame before the capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Press Install.
    Start,
    /// Press Stop.
    Stop,
    /// Draw this many frames doing nothing (a capture mid-run).
    Wait(u64),
    /// A window command for a capture run: `expand` (open every detail view), `conflicts`,
    /// `queue:PATH`, `run`, `bottom`, `update:available`, `found:part1`.
    Mods(String),
    /// Choose in the asset rows (`set:textures=convert`, `set:upscale=none`, `set:codec=h264`,
    /// `set:archive.models=PATH`, `set:popup=upscale`).
    Set(String),
    /// Press Import mods.
    ImportMods,
    /// Press Import speech (the speech language is set with a `set:speech=<tag>` step).
    ImportSpeech,
    /// Write the window to `<capture-dir>/NN_NAME.png` (the shots runner's step).
    Capture(String),
    /// A mod browser step: `repo:tab:browse`, `repo:search:TEXT`, `repo:filter:KEY=V`,
    /// `repo:open:ID`, `repo:install`, `repo:accept`, `repo:release`, `repo:pause:BYTES`,
    /// `repo:offline`, `repo:refresh`.
    Repo(String),
    /// A pointer click at a place in the window, in physical pixels (a capture run opens a
    /// dropdown the way a click does).
    Click(u32, u32),
}

impl Step {
    fn parse(text: &str) -> Result<Step, String> {
        let (verb, rest) = text.split_once(':').unwrap_or((text, ""));
        match verb.trim() {
            "start" => Ok(Step::Start),
            "stop" => Ok(Step::Stop),
            "wait" => rest
                .trim()
                .parse::<u64>()
                .map(Step::Wait)
                .map_err(|_| format!("wait needs a number of frames: {text}")),
            "mods" => Ok(Step::Mods(rest.trim().to_string())),
            "set" => Ok(Step::Set(rest.trim().to_string())),
            "capture" => {
                if rest.trim().is_empty() {
                    Err(format!("capture needs a name: {text}"))
                } else {
                    Ok(Step::Capture(rest.trim().to_string()))
                }
            }
            "repo" => Ok(Step::Repo(rest.trim().to_string())),
            "importmods" => Ok(Step::ImportMods),
            "importspeech" => Ok(Step::ImportSpeech),
            "click" => {
                let (x, y) = rest
                    .split_once(',')
                    .ok_or_else(|| format!("click needs x,y in pixels: {text}"))?;
                match (x.trim().parse::<u32>(), y.trim().parse::<u32>()) {
                    (Ok(x), Ok(y)) => Ok(Step::Click(x, y)),
                    _ => Err(format!("click needs x,y in pixels: {text}")),
                }
            }
            other => Err(format!(
                "unknown step '{other}'; known steps: start, stop, wait:N, importmods, importspeech, \
                 click:X,Y, capture:NAME, repo:tab:browse, repo:search:TEXT, repo:filter:KEY=V, \
                 repo:open:ID, repo:install, repo:accept, repo:release, repo:pause:BYTES, \
                 repo:offline, repo:refresh, set:KEY=VALUE, mods:expand, mods:conflicts, \
                 mods:queue:PATH, mods:run"
            )),
        }
    }
}

/// How the programme was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Install without a window (`--run`).
    pub run: bool,
    /// Print the installs found and close (`--list`).
    pub list: bool,
    /// Identify a mod pack and close (`--inspect-pack PATH`).
    pub inspect: Option<PathBuf>,
    /// The original game (otherwise the registry's, else the first found).
    pub original: Option<PathBuf>,
    /// The install location (otherwise the folder the setup is in).
    pub location: Option<PathBuf>,
    /// What the move of an older install into its game folder did, for the log.
    pub moved: Option<String>,
    /// The settings file to record into (otherwise `OPENFORCE_CONFIG`, else the player's own).
    pub config: Option<PathBuf>,
    /// What to do.
    pub plan: Plan,
    /// The command line changed the plan (the window's saved choices are not read then).
    pub plan_flags: bool,
    /// Do not record the paths in the game's settings file.
    pub no_settings: bool,
    /// Print what each stage would do and change nothing (`--dry-run`).
    pub dry_run: bool,
    /// Write the window to this PNG and close.
    pub capture: Option<PathBuf>,
    /// Frames to draw before the capture (default 3).
    pub frames: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// A scripted window run's steps.
    pub script: Vec<Step>,
    /// OpenForce asset packs to use (--asset-pack FILE, repeatable): a .7z, .zip, .ofpak or
    /// folder, read by its contents and taken by the rows its packs belong to.
    pub asset_packs: Vec<PathBuf>,
    /// Print the stamps of the install's packs and close (--pack-info).
    pub pack_info: bool,
    /// Write `<PACK>.pack-info.json` beside a pack and close (--pack-stamp PACK): the owner stamps
    /// a pack before uploading it (owner 2026-12-05).
    pub pack_stamp: Option<PathBuf>,
    /// Write a pack as parts for the Steam Workshop and close (--pack-split PACK).
    pub pack_split: Option<PathBuf>,
    /// Repair the HD pack only (--repair-hd RULE): re-make the outputs the rule flags.
    pub repair_hd: Option<String>,
    /// Repair only these HD outputs (--repair-hd-list A,B,C).
    pub repair_hd_list: Vec<String>,
    /// Remove an installed patch by its id (or file stem) and close (--remove-patch, repeatable).
    pub remove_patch: Vec<String>,
    /// Print the speech languages imported beside the install and close (`--list-speech`).
    pub list_speech: bool,
    /// Remove imported speech languages by tag and close (`--remove-speech`, repeatable).
    pub remove_speech: Vec<String>,
    /// Confirm a destructive command (`--remove-speech` refuses without it).
    pub yes: bool,
    /// Open at the Mods section (--mods).
    pub mods: bool,
    /// Open the Mods section on its Browse tab (--browse).
    pub browse: bool,
    /// The browse filter (--filter kind=campaign).
    pub filter: Option<String>,
    /// The LAN handover list the game wrote (--mods-handover PATH).
    pub mods_handover: Option<PathBuf>,
    /// Print the handover plan and close (--plan-only; the roundtrip test).
    pub plan_only: bool,
    /// Wait for the game and apply the prepared mod plan (--apply-mods, the detached helper).
    pub apply_mods: bool,
    /// A fixture mod repository served in-process (--modrepo-fixture DIR; the setup shots
    /// only, a build with the repo-fixture feature).
    pub modrepo_fixture: Option<PathBuf>,
    /// The folder a scripted run writes its captures into (--capture-dir).
    pub capture_dir: Option<PathBuf>,
    /// Open on the Downloads page (--downloads).
    pub downloads: bool,
    /// Print the usage and close.
    pub help: bool,
    /// Ask GitHub for the latest release, print what was parsed and close (--check-update).
    pub check_update: bool,
    /// Ask the release feed and write `updates/pending.json` when it is newer (--check-pending):
    /// the background check the game starts.
    pub check_pending: bool,
    /// Apply the pending marker and close (--apply-pending): the detached helper.
    pub apply_pending: bool,
    /// Wait for this process to end before applying (--wait-pid, with --apply-pending).
    pub wait_pid: Option<u32>,
    /// The folder the pending marker waits in, when it is not the install folder (--updates).
    pub updates: Option<PathBuf>,
    /// Open the window and apply the pending marker at once (--apply-now): the elevated path.
    pub apply_now: bool,
    /// The release feed (--feed); default: `OPENFORCE_UPDATE_FEED`, else the GitHub latest release.
    pub feed: Option<String>,
}

impl Options {
    /// Parse the arguments after the programme name.
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut options = Options::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = |what: &str| {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{what} needs a value"))
            };
            match arg.as_str() {
                "--run" => options.run = true,
                "--list" => options.list = true,
                "--mods" => options.mods = true,
                "--browse" => {
                    options.mods = true;
                    options.browse = true;
                }
                "--filter" => {
                    options.mods = true;
                    options.filter = Some(value("--filter")?);
                }
                "--mods-handover" => {
                    options.mods = true;
                    options.mods_handover = Some(PathBuf::from(value("--mods-handover")?));
                }
                "--apply-mods" => options.apply_mods = true,
                "--plan-only" => options.plan_only = true,
                "--modrepo-fixture" => {
                    options.modrepo_fixture = Some(PathBuf::from(value("--modrepo-fixture")?))
                }
                "--capture-dir" => {
                    options.capture_dir = Some(PathBuf::from(value("--capture-dir")?))
                }
                "--check-update" => options.check_update = true,
                "--check-pending" => options.check_pending = true,
                "--apply-pending" => options.apply_pending = true,
                "--apply-now" => options.apply_now = true,
                "--wait-pid" => {
                    let text = value("--wait-pid")?;
                    options.wait_pid = Some(
                        text.trim()
                            .parse()
                            .map_err(|_| format!("--wait-pid needs a process id, not '{text}'"))?,
                    );
                }
                "--feed" => options.feed = Some(value("--feed")?),
                "--updates" => options.updates = Some(PathBuf::from(value("--updates")?)),
                "--downloads" => options.downloads = true,
                "--inspect-pack" => options.inspect = Some(PathBuf::from(value("--inspect-pack")?)),
                "--original" | "--install" => {
                    options.original = Some(PathBuf::from(value("--original")?))
                }
                "--location" => options.location = Some(PathBuf::from(value("--location")?)),
                "--config" => options.config = Some(PathBuf::from(value("--config")?)),
                "--no-textures" => options.plan.textures = false,
                "--upscale" => {
                    let text = value("--upscale")?;
                    options.plan.upscale = Some(Upscale::parse(&text).ok_or_else(|| {
                        format!("--upscale takes 2, 4, 8, 4/2 or 8/2, not '{text}'")
                    })?);
                }
                "--no-upscale" => options.plan.upscale = None,
                "--texture-pack" => {
                    options.plan.texture_pack = Some(PathBuf::from(value("--texture-pack")?))
                }
                "--recreate-hd-sources" => options.plan.recreate_hd_sources = true,
                "--keep-hd-sources" => options.plan.keep_hd_sources = true,
                "--no-models" => options.plan.models = false,
                "--model-pack" => {
                    options.plan.model_pack = Some(PathBuf::from(value("--model-pack")?))
                }
                "--figure-segments" => {
                    let text = value("--figure-segments")?;
                    options.plan.figure_segments = match text.trim() {
                        "3" => sf_meshhd::FIGURE_SEGMENTS_DEFAULT,
                        "4" => sf_meshhd::FIGURE_SEGMENTS_HIGH,
                        _ => return Err(format!("--figure-segments takes 3 or 4, not '{text}'")),
                    };
                }
                "--no-videos" => options.plan.videos = false,
                "--cutscene" => {
                    let stem = value("--cutscene")?;
                    if !crate::job::CUTSCENES
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(&stem))
                    {
                        return Err(format!(
                            "--cutscene takes one of {}",
                            crate::job::CUTSCENES.join(", ")
                        ));
                    }
                    options
                        .plan
                        .cutscenes
                        .get_or_insert_with(Vec::new)
                        .push(stem.to_string());
                }
                "--no-faces" => options.plan.faces = false,
                "--face-limit" => {
                    let text = value("--face-limit")?;
                    options.plan.face_limit = Some(text.parse().map_err(|_| {
                        format!("--face-limit takes a number of heads, not '{text}'")
                    })?);
                }
                "--no-audio" => options.plan.audio = false,
                "--speech-language" => {
                    let text = value("--speech-language")?;
                    options.plan.speech =
                        Some(crate::speech::parse_tag(&text).ok_or_else(|| {
                            format!(
                                "--speech-language takes ger, eng, fra, spa, ita, rus, pol or an \
                                 index 0..6, not '{text}'"
                            )
                        })?);
                    // Naming a language is asking for its import: that run is the import alone.
                    options.plan.speech_only = true;
                }
                "--import-speech" => options.plan.speech_only = true,
                "--speech-source" => {
                    // The recordings come from another installation or a disc folder. Naming one
                    // asks for the import (that run alone), as naming a language does.
                    let text = value("--speech-source")?;
                    options.plan.speech_source = Some(PathBuf::from(text));
                    options.plan.speech_only = true;
                }
                "--speech-limit" => {
                    let text = value("--speech-limit")?;
                    options.plan.speech_limit = Some(text.parse().map_err(|_| {
                        format!("--speech-limit takes a number of speech clips, not '{text}'")
                    })?);
                }
                "--resources-only" => options.plan.resources_only = true,
                "--grounds-only" => options.plan.grounds_only = true,
                "--no-pack" => options.plan.pack = false,
                "--pack" => options.plan.pack = true,
                "--music-pack" => {
                    options.plan.music_pack = Some(PathBuf::from(value("--music-pack")?))
                }
                "--remove-hrt-patches" => options.plan.remove_hrt_patches = true,
                "--hd-textures" => {
                    options.plan.hd_textures = Some(PathBuf::from(value("--hd-textures")?))
                }
                "--soundtrack" => {
                    options.plan.soundtrack = Some(PathBuf::from(value("--soundtrack")?))
                }
                "--asset-pack" => options
                    .asset_packs
                    .push(PathBuf::from(value("--asset-pack")?)),
                "--allow-cpu-upscale" => options.plan.allow_cpu_upscale = true,
                "--strict-upscale" => options.plan.strict_upscale = true,
                "--repair-hd" => options.repair_hd = Some(value("--repair-hd")?),
                "--repair-hd-list" => {
                    let text = value("--repair-hd-list")?;
                    options.repair_hd_list = text
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                "--pack-info" => options.pack_info = true,
                "--pack-stamp" => options.pack_stamp = Some(PathBuf::from(value("--pack-stamp")?)),
                "--pack-split" => options.pack_split = Some(PathBuf::from(value("--pack-split")?)),
                "--remove-patch" => options.remove_patch.push(value("--remove-patch")?),
                "--list-speech" => options.list_speech = true,
                "--remove-speech" => options.remove_speech.push(value("--remove-speech")?),
                "--yes" => options.yes = true,
                "--no-settings" => options.no_settings = true,
                "--dry-run" => options.dry_run = true,
                "--capture" => options.capture = Some(PathBuf::from(value("--capture")?)),
                "--frames" => {
                    let n: u64 = value("--frames")?
                        .parse()
                        .map_err(|_| "--frames needs a whole number".to_string())?;
                    options.frames = Some(n.max(1));
                }
                "--width" => {
                    options.width = Some(
                        value("--width")?
                            .parse()
                            .map_err(|_| "--width needs a number".to_string())?,
                    )
                }
                "--height" => {
                    options.height = Some(
                        value("--height")?
                            .parse()
                            .map_err(|_| "--height needs a number".to_string())?,
                    )
                }
                "--script" => {
                    let text = value("--script")?;
                    for part in text.split(';') {
                        let part = part.trim();
                        if part.is_empty() {
                            continue;
                        }
                        options.script.push(Step::parse(part)?);
                    }
                }
                "--help" | "-h" => options.help = true,
                other => return Err(format!("unknown argument '{other}' (see --help)")),
            }
        }
        // A capture without a frame count draws 3 frames (the documented default); without this the
        // window would never close.
        if options.capture.is_some() && options.frames.is_none() {
            options.frames = Some(3);
        }
        // Any plan flag makes the rows say what the command line says; without one the window
        // returns to the last choices (`openforce-setup.json`).
        options.plan_flags = options.plan != Plan::default() || !options.asset_packs.is_empty();
        Ok(options)
    }

    /// What the mod browser opens on (`--browse`, `--filter`, `--mods-handover`,
    /// `--modrepo-fixture`).
    pub fn repo_options(&self) -> crate::repo::OpenOptions {
        crate::repo::OpenOptions {
            browse: self.browse,
            filter: self.filter.clone(),
            handover: self.mods_handover.clone(),
            fixture: self.modrepo_fixture.clone(),
        }
    }

    /// Whether this run writes to a console (and so borrows its parent's).
    pub fn console(&self) -> bool {
        self.run
            || self.dry_run
            || self.list
            || self.help
            || self.check_update
            || self.check_pending
            || self.apply_pending
            || self.apply_mods
            || self.plan_only
            || self.pack_info
            || self.pack_stamp.is_some()
            || self.pack_split.is_some()
            || self.repair_hd.is_some()
            || !self.repair_hd_list.is_empty()
            || !self.remove_patch.is_empty()
            || self.list_speech
            || !self.remove_speech.is_empty()
            || self.inspect.is_some()
    }
}

/// The usage text.
pub const USAGE: &str = "\
OpenForce - plays SpellForce Platinum from a self-contained install the setup programme prepares,
and updates that install from the project's releases

USAGE:
  openforce-setup                      the setup window (with a Play button when the install is ready)
  openforce-setup --run [OPTIONS]      install without a window (progress on stderr)
  openforce-setup --run --import-speech [--speech-language TAG] [--speech-source DIR]
                                       import one speech language into languages\\<tag> and close
  openforce-setup --list-speech        print the speech languages imported beside the install and close
  openforce-setup --remove-speech TAG  remove an imported speech language and close (needs --yes)
  openforce-setup --run --resources-only
                                       fill the editor's resources\\ folder and close
  openforce-setup --run --grounds-only
                                       make the HD grounds again from the install's own .dds and close
  openforce-setup --mods               the window, on the Mods page (import, enable, order)
  openforce-setup --browse [--filter kind=campaign]
                                       the window, on the Mods page's Browse tab (the mod
                                       browser: install, update, roll back, pin, sources)
  openforce-setup --mods-handover PATH the window, on the mod list the game wrote after a LAN
                                       mismatch (install the host's mods, then join again)
  openforce-setup --apply-mods [--wait-pid PID]
                                       apply the prepared mod changes after PID ends and close:
                                       the detached helper the Restart now button starts
  openforce-setup --downloads          the window, on the Downloads page (game update, HD assets)
  openforce-setup --check-update       read-only GET of the latest release; print its version and close
  openforce-setup --check-pending      read-only GET of the latest release; write updates\\pending.json
                                       when it is newer and close (the game's background check)
  openforce-setup --apply-pending [--wait-pid PID]
                                       apply updates\\pending.json after PID ends (and after every
                                       program of this install ends) and close: the detached helper
  openforce-setup --apply-now          the window, applying updates\\pending.json at once (the
                                       elevated path; the game never elevates)
  openforce-setup --pack-info          print the pack-info.json stamps of the install's HD packs and close
  openforce-setup --pack-stamp PACK    write <PACK>.pack-info.json beside a pack, so it carries a
                                       stamp in its upload (the install manifest's record when
                                       --location has one, else this setup's converter)
  openforce-setup --pack-split PACK    write a pack as parts under 2 GB into workshop\\ beside it,
                                       one folder per Steam Workshop item, and close
  openforce-setup --repair-hd RULE [--repair-hd-list A,B]
                                       re-make the HD outputs a rule (cut-out-mask) or the named
                                       outputs from the shipped textures and rewrite the pack
  openforce-setup --remove-patch ID    remove an installed patch (patches/*.ofpak) by its id and close
  openforce-setup --list               print the installs found and close
  openforce-setup --inspect-pack PATH  identify a mod pack (.pak, .zip or a folder) and close
  openforce-setup --capture FILE       draw the window, write it to FILE (PNG), close

OPTIONS:
  --original DIR      the original game (pak/ inside); default: the registry's install
  --location DIR      the install location; default: the folder this programme is in
  --feed URL          the release feed the update check reads (default: OPENFORCE_UPDATE_FEED, else
                      the project's GitHub latest release; a local file server serves the private
                      phase's test releases: see docs/INSTALL.md)
  --apply-now         apply the pending update when the window opens (used by Restart elevated)
  --wait-pid PID      with --apply-pending: wait for this process first (the game that spawned it)
  --updates DIR       the folder the pending marker waits in, when it is not the install folder (an
                      install whose converted data lives elsewhere): for --check-pending,
                      --apply-pending and the window
  --config FILE       the settings file to record the location in (default: OPENFORCE_CONFIG,
                      else openforce.cfg in the install location, the file the game reads;
                      your Documents\\OpenForce\\openforce.cfg is copied there, never changed)
  --no-textures       do not convert the install's textures (the upscale is a separate stage and stays on:
                      add --no-upscale for a copy-only run; the default x2 upscale takes about an hour)
  --upscale N         upscale the textures: 2, 4, 8, 4/2 (x4 then halved), 8/2 (default 2)
  --no-upscale        no texture upscaling
  --allow-cpu-upscale  use the CPU Lanczos filter when Real-ESRGAN cannot run (the HD run fails
                      with the reason otherwise); slow and softer, and the log warns
  --strict-upscale    release packaging: a CPU upscale or a per-texture GPU refusal fails the run
  --texture-pack P    a texture pack (Steam Workshop .pak, NexusMods .zip, or their folder)
  --recreate-hd-sources  re-create the HD texture sources even when they exist
  --keep-hd-sources   keep the upscaler's PNG sources in %LOCALAPPDATA%\\OpenForce\\hd-sources
                      (outside the install) so a later converter fix needs no new upscale
  --no-models         no HD (subdivided) models
  --model-pack P      a model pack for the HD models
  --figure-segments N the HD figures' detail: 3 segments per edge (default) or 4 (High: 3.5 times the
                      triangles, a 500 MB figure set; changing it converts the figures again)
  --hd-textures P     the HD textures .7z (Nexus Mods) or its folder: converted into textures_hd
  --remove-hrt-patches after a texture set was combined into textures_hd.ofpak, remove the old
                      patches\\hrt-x2*.ofpak (only those whose pictures the new pack holds)
  --soundtrack DIR    the soundtrack (Steam Workshop item folder): replaces the shipped music
  --no-videos         do not convert the cutscenes
  --cutscene STEM     convert only this cutscene (intro, extro2, ...; repeatable)
  --no-faces          do not build the modelled faces (the game keeps the basic face)
  --face-limit N      faces: only the first N clips, meshes and heads (a trial run)
  --no-audio          do not convert the audio
  --no-pack           keep the data folders loose (the default packs each into an .ofpak)
  --music-pack P      high-quality audio: a music pack
  --import-speech     import one speech language into <location>\\languages\\<tag> and run nothing
                      else (repeat it for other languages, from another installation if needed)
  --speech-source DIR the folder the speech is read from when it is not the original game: another
                      SpellForce installation or a disc folder of any of the seven languages
  --list-speech       print every speech language imported in <location>\\languages\\ with its size
  --remove-speech TAG remove one imported speech language (ger, eng, fra, spa, ita, rus, pol);
                      without --yes it refuses and names the folder and its size
  --yes               with --remove-speech: confirm the removal (only the files the import
                      wrote are deleted; anything else stays and is named)
  --resources-only    fill the editor's <location>\\resources\\ (Lua text and maps) and run nothing else
  --grounds-only      make the HD ground textures again from the install's own .dds (about 240
                      files; the rest of the HD set is kept) and run nothing else
  --speech-language T the language the import names: ger, eng, fra, spa, ita, rus, pol, or 0..6
                      (default: read from the source's sound\\speech\\langid.lua - the original
                      game unless --speech-source - else Steam's app manifest; the player picks
                      when neither can be read)
  --speech-limit N    speech: import only the first N clips (a trial run)
  --asset-pack P      an OpenForce pack from Nexus Mods (a .7z, .zip, .ofpak or a folder; repeatable):
                      read by its contents, placed into the install as it is - HD textures, HD models,
                      faces. A stamp older than this setup refuses it
  --no-settings       do not record the location in the game's settings file
  --dry-run           print what every stage would do and change nothing (a plan of a re-run)
  --frames N          frames to draw before the capture (default 3)
  --script STEPS      scripted run, one step per frame: start; stop; wait:N; importmods;
                      importspeech; capture:NAME; repo:tab:browse; repo:search:TEXT;
                      repo:install; repo:accept; repo:release; repo:offline; set:speech=ger
  --width N --height N  the window size in logical pixels (default 1100x940)
  --help";

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn the_speech_flags_make_the_import_its_own_run() {
        // `--import-speech` alone: the language is read from the install at run time.
        let options = Options::parse(&args(&["--import-speech"])).expect("parses");
        assert!(options.plan.speech_only);
        assert_eq!(options.plan.speech, None);
        assert!(
            options.plan_flags,
            "a plan flag, not the window's last choices"
        );
        // A named language is that run's language; the tag, the number and Steam's name are all read.
        for (text, tag) in [("ger", "ger"), ("3", "spa"), ("Polish", "pol")] {
            let options = Options::parse(&args(&["--speech-language", text])).expect("parses");
            assert_eq!(options.plan.speech, Some(tag));
            assert!(options.plan.speech_only);
            assert_eq!(
                options.plan.stages(),
                vec![crate::job::StageId::Speech],
                "the import is the whole run"
            );
        }
        assert!(Options::parse(&args(&["--speech-language", "klingon"])).is_err());
        // A source other than the original is that run's source, and names the import alone too.
        let options =
            Options::parse(&args(&["--speech-source", "D:/other-install"])).expect("parses");
        assert_eq!(
            options.plan.speech_source,
            Some(PathBuf::from("D:/other-install"))
        );
        assert!(options.plan.speech_only);
        // The listing and the removal are console actions of their own.
        let options = Options::parse(&args(&["--list-speech"])).expect("parses");
        assert!(options.list_speech && options.console());
        let options = Options::parse(&args(&["--remove-speech", "ger", "--remove-speech", "pol"]))
            .expect("parses");
        assert_eq!(options.remove_speech, vec!["ger", "pol"]);
        assert!(!options.yes, "removal asks for --yes");
        assert!(options.console());
        assert!(
            Options::parse(&args(&["--remove-speech", "ger", "--yes"]))
                .expect("parses")
                .yes
        );
        // A resources repair is that stage alone and nothing else.
        let options = Options::parse(&args(&["--resources-only"])).expect("parses");
        assert_eq!(options.plan.stages(), vec![crate::job::StageId::Resources]);
    }

    #[test]
    fn the_default_plan_does_everything_but_the_packs() {
        let options = Options::parse(&[]).expect("no arguments is the window");
        assert!(!options.run);
        assert_eq!(options.plan.upscale, Some(Upscale::X2));
        assert!(options.plan.textures && options.plan.models);
        assert!(options.plan.videos && options.plan.audio);
        assert!(options.plan.texture_pack.is_none());
    }

    #[test]
    fn the_flags_override_the_plan() {
        let options = Options::parse(&args(&[
            "--upscale",
            "8/2",
            "--no-models",
            "--no-videos",
            "--music-pack",
            "D:/mods/music.zip",
            "--location",
            "D:/OpenForce",
        ]))
        .expect("the flags are known");
        assert_eq!(options.plan.upscale, Some(Upscale::X8Halved));
        assert!(!options.plan.models);
        assert!(!options.plan.videos);
        assert!(options.plan.audio);
        assert_eq!(
            options.plan.music_pack,
            Some(PathBuf::from("D:/mods/music.zip"))
        );
        assert_eq!(options.location, Some(PathBuf::from("D:/OpenForce")));
        // Only the five upscale choices exist.
        assert!(Options::parse(&args(&["--upscale", "3"])).is_err());
    }

    /// O5-42: a fresh install converts the figures at 3 segments per edge; `--figure-segments 4`
    /// is the High quality, and only those two counts exist.
    #[test]
    fn the_figure_detail_defaults_to_three_and_takes_four() {
        assert_eq!(Options::parse(&args(&[])).unwrap().plan.figure_segments, 3);
        let high = Options::parse(&args(&["--figure-segments", "4"])).unwrap();
        assert_eq!(high.plan.figure_segments, 4);
        assert!(Options::parse(&args(&["--figure-segments", "2"])).is_err());
        assert!(Options::parse(&args(&["--figure-segments", "5"])).is_err());
    }

    #[test]
    fn an_unknown_argument_is_refused() {
        assert!(Options::parse(&args(&["--explode"])).is_err());
    }

    /// The updater's flags: the dev feed, the helper's wait and marker folder, and the elevated
    /// launcher's apply-on-open.
    #[test]
    fn the_updater_flags_parse() {
        let options = Options::parse(&args(&[
            "--apply-pending",
            "--wait-pid",
            "4242",
            "--location",
            "D:/OpenForce",
            "--updates",
            "E:/GameData",
            "--feed",
            "http://127.0.0.1:8765/release.json",
        ]))
        .expect("the updater flags are known");
        assert!(options.apply_pending && options.console());
        assert_eq!(options.wait_pid, Some(4242));
        assert_eq!(options.location, Some(PathBuf::from("D:/OpenForce")));
        assert_eq!(options.updates, Some(PathBuf::from("E:/GameData")));
        assert_eq!(
            options.feed.as_deref(),
            Some("http://127.0.0.1:8765/release.json")
        );
        assert!(Options::parse(&args(&["--apply-now"])).unwrap().apply_now);
        assert!(Options::parse(&args(&["--wait-pid", "x"])).is_err());
    }

    #[test]
    fn the_scripted_steps_parse() {
        let options = Options::parse(&args(&["--script", "start;wait:30;stop"])).unwrap();
        assert_eq!(
            options.script,
            vec![Step::Start, Step::Wait(30), Step::Stop]
        );
        assert!(Step::parse("wait:x").is_err());
        assert!(Step::parse("dance").is_err());
    }
}
