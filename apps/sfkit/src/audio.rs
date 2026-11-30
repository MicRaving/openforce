// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.play` and `audio.capture` — the playback front as commands (`docs/AGENT_SURFACE.md`
//! §3, `docs/PARITY.md` §5).
//!
//! Both commands take a **cue**. With no `cue_kind` the cue is a **file path** (a real
//! `.wav`/`.mp3` from the installation) and it decodes through `sf_audio::playback::load_cue`.
//! With `cue_kind` the cue is a **name** and it resolves through the game's own naming rule
//! (`sf_audio::cues`, read out of the shipped Lua) over a mod-aware mount —
//! `sf_audio::cues::load_cue_mounted` is the twin of `load_cue`, using the same decoder, so a
//! mounted cue and a loose cue cannot drift. Either way the samples are rendered by the same
//! `sf_audio::playback::render` the device is fed from. The difference is the destination:
//! [`cmd_audio_play`] hands the samples to a sink (the machine's device, or a memory sink with
//! `device: false`), [`cmd_audio_capture`] writes them as a WAV under the run directory with a
//! metadata sidecar. A capture therefore cannot come from a second decoder or a second render
//! path.
//!
//! Nothing here writes outside the run directory, and the installation is only ever read
//! (`docs/ARCHITECTURE.md` section 5).

use crate::commands::{default_path, env_path, Context};
use crate::session::RunDir;
use serde_json::Value;
use sf_audio::cues::{load_cue_mounted, BattleSounds, CueKind};
use sf_audio::playback::{
    self, Listener, OutputFormat, PositionalRule, RenderReport, Source, Vec3,
};
use sf_audio::sink::{play_into, probe_default_output, MemorySink};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use sf_mod::{apply, discover, plan_mounts, MountOrder, PlanOptions};
use std::path::{Path, PathBuf};

/// The default listener: at the origin, facing +Z, up +Y. Used when a source is positioned but
/// the caller named no listener, so the report can say the listener was the default.
fn default_listener() -> R<Listener> {
    Listener::new(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
    )
}

/// The corpus root a relative cue is resolved under: the `corpus` parameter, then
/// `SPELLFORCE_CORPUS`, then the tree's `game_data/unpacked` (the same order the other commands
/// use; `AGENTS.md`, rules "Licence" and "Never commit game data").
fn corpus_root(params: &Value) -> PathBuf {
    default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    )
}

/// The cue path: absolute as given, otherwise resolved under [`corpus_root`]. Returns the path
/// and a label a report can print.
fn resolve_cue(params: &Value) -> R<(PathBuf, String)> {
    let cue = params
        .get("cue")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context("a cue is required: params.cue names a .wav or .mp3 file")
        })?;
    let given = Path::new(cue);
    if given.is_absolute() {
        return Ok((given.to_path_buf(), cue.to_string()));
    }
    let root = corpus_root(params);
    Ok((
        root.join(given),
        format!("{cue} (under {})", root.display()),
    ))
}

/// The install root a mod-aware mount is planned over: `params.install`, then
/// `SPELLFORCE_INSTALL`, then `game_data/gamefiles_shard` — the same order `mods.*` uses.
fn install_root(params: &Value) -> PathBuf {
    default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    )
}

/// A mount of the installation through `sf-mod`'s plan, so a cue resolves the way the game
/// would resolve it: from the base tree and the PAKs, with a mod that shadows a cue winning
/// (`docs/MODS.md` §3). The plan is the one `mods.mount` reports, so the two cannot disagree.
fn mounted_vfs(params: &Value) -> R<Vfs> {
    let root = install_root(params);
    let discovery = discover(&root)?;
    let plan = plan_mounts(
        &root,
        &discovery,
        PlanOptions {
            order: MountOrder::Recorded,
            base_tree: true,
            loose_trees: true,
            hash_base: false,
        },
    );
    let mut vfs = Vfs::new();
    apply(&mut vfs, &plan)?;
    Ok(vfs)
}

/// The battle-stem set the way `DrwSound.lua` builds it: the union of the mounted
/// `sound/speech/battle` listing and the lines of `sound/speech/battle/sounds.txt`.
fn battle_sounds(vfs: &Vfs) -> BattleSounds {
    let mut battle = BattleSounds::from_mount(vfs);
    if let Ok(bytes) = vfs.read_virtual("sound/speech/battle/sounds.txt") {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for line in text.lines() {
            battle.insert(line);
        }
    }
    battle
}

/// The `cue_kind` parameter: which of the engine's five naming rules turns the cue name into a
/// virtual path (`crates/sf-audio/src/cues.rs`). Absent means the cue is a **file path**, the
/// pre-existing behaviour, so every existing caller is unchanged.
fn cue_kind_of(params: &Value) -> R<Option<CueKind>> {
    match params.get("cue_kind").and_then(Value::as_str) {
        None => Ok(None),
        Some(label) => CueKind::from_label(label).map(Some).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "unknown cue_kind '{label}'; the kinds are 'sample', 'environment', 'ui', \
                 'stream' and 'speech'"
            ))
        }),
    }
}

/// A cue that has been located and decoded, however it was named.
struct Cue {
    audio: sf_audio::DecodedAudio,
    /// What a report prints: the path, or the name and the rule that resolved it.
    label: String,
    /// A short stem for the run directory and the default WAV name.
    run_id: String,
}

/// Locate and decode the cue: through the mount when `cue_kind` is given (the game's own
/// naming rule, mod-aware), else as the file path the caller named.
fn resolve_and_load(params: &Value) -> R<Cue> {
    if let Some(kind) = cue_kind_of(params)? {
        let name = params
            .get("cue")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("cue_kind needs params.cue to name a cue (a stem or a speech tag)")
            })?;
        let vfs = mounted_vfs(params)?;
        let battle = battle_sounds(&vfs);
        let audio = load_cue_mounted(&vfs, kind, name, &battle)?;
        let stem = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .trim_end_matches(".mp3")
            .trim_end_matches(".wav");
        return Ok(Cue {
            audio,
            label: format!("{name} ({} cue, through the mount)", kind.label()),
            run_id: stem.to_string(),
        });
    }
    let (path, label) = resolve_cue(params)?;
    let audio = playback::load_cue(&path)?;
    Ok(Cue {
        audio,
        label,
        run_id: path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "cue".to_string()),
    })
}

/// A `{x, y, z}` object or a `[x, y, z]` array as a [`Vec3`].
fn vec3(value: &Value, what: &str) -> R<Vec3> {
    let component = |key: &str, index: usize| -> R<f32> {
        let raw = value
            .get(key)
            .and_then(Value::as_f64)
            .or_else(|| value.get(index).and_then(Value::as_f64))
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context(format!("{what}: needs x/y/z (or a [x, y, z] array)"))
            })?;
        Ok(raw as f32)
    };
    Ok(Vec3::new(
        component("x", 0)?,
        component("y", 1)?,
        component("z", 2)?,
    ))
}

/// The source position: an explicit `position`, or a figure's cell from the session world
/// (`entity`, the figure index), whose grid y becomes the audio front's z with height 0 — the
/// source is the cell, not the terrain height under it.
fn parse_source(params: &Value, ctx: &Context) -> R<Option<Source>> {
    if let Some(value) = params.get("position") {
        return Ok(Some(Source::new(vec3(value, "params.position")?)?));
    }
    if let Some(id) = params.get("entity").and_then(Value::as_u64) {
        let session = ctx.session.borrow();
        let figure = u16::try_from(id)
            .ok()
            .and_then(|index| session.world().ok()?.figure(index))
            .filter(|f| !f.is_free());
        let Some(figure) = figure else {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "params.entity {id} is not a figure of the session world"
            )));
        };
        return Ok(Some(Source::new(Vec3::new(
            f32::from(figure.cell.x),
            0.0,
            f32::from(figure.cell.y),
        ))?));
    }
    Ok(None)
}

/// The listener pose: `params.listener` (`position`, and optional `forward`/`up`), or `None`
/// when the caller named none.
fn parse_listener(params: &Value) -> R<Option<Listener>> {
    let Some(value) = params.get("listener") else {
        return Ok(None);
    };
    let position = value
        .get("position")
        .map(|p| vec3(p, "params.listener.position"))
        .transpose()?
        .unwrap_or(Vec3::new(0.0, 0.0, 0.0));
    let forward = value
        .get("forward")
        .map(|f| vec3(f, "params.listener.forward"))
        .transpose()?
        .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
    let up = value
        .get("up")
        .map(|u| vec3(u, "params.listener.up"))
        .transpose()?
        .unwrap_or(Vec3::new(0.0, 1.0, 0.0));
    Ok(Some(Listener::new(position, forward, up)?))
}

/// The positional rule: the defaults, or the two distances when the caller names them.
fn parse_rule(params: &Value) -> R<PositionalRule> {
    match (
        params.get("ref_distance").and_then(Value::as_f64),
        params.get("max_distance").and_then(Value::as_f64),
    ) {
        (None, None) => Ok(PositionalRule::default()),
        (reference, maximum) => {
            let base = PositionalRule::default();
            PositionalRule::new(
                reference.map(|v| v as f32).unwrap_or(base.ref_distance),
                maximum.map(|v| v as f32).unwrap_or(base.max_distance),
            )
        }
    }
}

/// The output shape: the caller's `sample_rate`/`channels` when given, else the cue's own — so a
/// capture is byte-reproducible and does not depend on the machine's device.
fn output_format(params: &Value, audio: &sf_audio::DecodedAudio) -> R<OutputFormat> {
    let rate = match params.get("sample_rate").and_then(Value::as_u64) {
        Some(v) => u32::try_from(v).map_err(|_| {
            Error::new(ErrorKind::Limit).context("params.sample_rate does not fit in 32 bits")
        })?,
        None => audio.sample_rate,
    };
    let channels = match params.get("channels").and_then(Value::as_u64) {
        Some(v) => u16::try_from(v).map_err(|_| {
            Error::new(ErrorKind::Limit).context("params.channels does not fit in 16 bits")
        })?,
        None => audio.channels,
    };
    OutputFormat::new(rate, channels)
}

/// A short render description shared by both commands' reports.
fn render_json(report: &RenderReport) -> Value {
    serde_json::json!({
        "exact": report.is_exact(),
        "positioned": report.positioned,
        "remixed": report.remixed,
        "resampled": report.resampled,
        "gain": report.gain,
        "pan": report.pan,
        "decoded_frames": report.decoded_frames,
        "frames": report.frames,
        "decoded_format": report.decoded_format.label(),
        "pcm_frame_mismatch": report.pcm_frame_mismatch,
    })
}

/// The build identity a capture sidecar carries.
fn build_id() -> String {
    format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
}

/// A cue label for a report: whether the source came from a position, an entity, or nothing
/// (2D), and whether the listener was given or defaulted.
fn source_label(params: &Value, source: Option<&Source>, listener: Option<&Listener>) -> Value {
    let origin = if params.get("position").is_some() {
        "position"
    } else if params.get("entity").is_some() {
        "entity"
    } else {
        "none"
    };
    let listener_label = if params.get("listener").is_some() {
        "given"
    } else if listener.is_some() {
        "default"
    } else {
        "none"
    };
    serde_json::json!({
        "source": origin,
        "positioned": source.is_some() && listener.is_some(),
        "listener": listener_label,
    })
}

/// `audio.play`: decode a cue and hand it to an output sink.
///
/// `device: false` uses a memory sink — the headless "render what would be played" path, and
/// what a test drives. With `device: true` (the default) the machine's default output is probed;
/// when there is none the command **skips loudly**, returning `status: "skipped"` with the
/// reason, never a silent no-op.
pub fn cmd_audio_play(ctx: &Context, params: &Value) -> R<Value> {
    let cue = resolve_and_load(params)?;
    let cue_name = cue.label.clone();
    let cue_label = cue.label;
    let audio = cue.audio;
    let source = parse_source(params, ctx)?;
    let listener = match parse_listener(params)? {
        Some(listener) => Some(listener),
        None if source.is_some() => Some(default_listener()?),
        None => None,
    };
    let rule = parse_rule(params)?;
    let use_device = params
        .get("device")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    if !use_device {
        let format = OutputFormat::of(&audio)?;
        let mut sink = MemorySink::with_format(format);
        let report = play_into(&mut sink, &audio, source.as_ref(), listener.as_ref(), rule)?;
        return Ok(serde_json::json!({
            "status": "rendered",
            "cue": cue_name,
            "cue_label": cue_label,
            "sink": report.sink,
            "sample_format": report.sample_format,
            "format": report.format.label(),
            "frames": sink.frames(),
            "accepted": report.accepted,
            "duration_us": audio.duration_us(),
            "decode": {
                "format": audio.format.label(),
                "skipped_bytes": audio.skipped_bytes,
            },
            "render": render_json(&report.render),
            "source": source_label(params, source.as_ref(), listener.as_ref()),
            "read_semantics": "device-less render: the same samples the device path is fed, \
                               recorded in memory and played nowhere",
        }));
    }

    let wanted = OutputFormat::of(&audio)?;
    let probe = probe_default_output(wanted);
    let Some(mut sink) = probe.sink else {
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": probe.reason,
            "cue": cue_name,
            "cue_label": cue_label,
            "frames": audio.frames,
            "format": wanted.label(),
            "duration_us": audio.duration_us(),
            "hint": "pass device=false to render without a device, or audio.capture to write a WAV",
        }));
    };
    let sink_name = sink.name().to_string();
    let sink_sample_format = sink.sample_format().to_string();
    let sink_format = sink.format();
    let report = play_into(
        sink.as_mut(),
        &audio,
        source.as_ref(),
        listener.as_ref(),
        rule,
    )?;
    Ok(serde_json::json!({
        "status": "played",
        "cue": cue_name,
        "cue_label": cue_label,
        "sink": sink_name,
        "sample_format": sink_sample_format,
        "device_format": sink_format.label(),
        "requested_format": wanted.label(),
        "frames": audio.frames,
        "accepted": report.accepted,
        "duration_us": audio.duration_us(),
        "decode": {
            "format": audio.format.label(),
            "skipped_bytes": audio.skipped_bytes,
        },
        "render": render_json(&report.render),
        "source": source_label(params, source.as_ref(), listener.as_ref()),
        "read_semantics": "the device is fed the render's samples; when the device's shape equals \
                           the cue's the render is the decode byte for byte (render.exact)",
    }))
}

/// The default WAV name under the run directory: `audio/<cue stem>.wav`.
fn default_capture_name(id: &str) -> String {
    let stem = if id.is_empty() { "cue" } else { id };
    format!("{stem}.wav")
}

/// The run directory for an audio command: `params.run_dir` when given (relative to the
/// session's working directory, refused when absolute or escaping), else a directory of its
/// own, `.openforce-runs/<cue stem>`, under the working directory.
///
/// A capture must never scatter files into whatever directory the process happens to sit in
/// (`docs/ARCHITECTURE.md` section 5). The scenario runner learned this first (ledger WP17-2); the same rule
/// holds here, and the default is a *directory*, not the working directory itself.
fn run_dir_for(ctx: &Context, params: &Value, id: &str) -> R<RunDir> {
    // One implementation, in `commands`; the cue names the run directory.
    let id = if id.is_empty() { "cue" } else { id };
    crate::commands::run_dir_for(ctx, params, id)
}

/// `audio.capture`: render a cue and write it as a WAV with a metadata sidecar, under the run
/// directory. Works with no device — it is the audible evidence a review sheet reads.
pub fn cmd_audio_capture(ctx: &Context, params: &Value) -> R<Value> {
    let cue = resolve_and_load(params)?;
    let cue_name = cue.label.clone();
    let cue_label = cue.label;
    let audio = cue.audio;
    let format = output_format(params, &audio)?;
    let source = parse_source(params, ctx)?;
    let listener = match parse_listener(params)? {
        Some(listener) => Some(listener),
        None if source.is_some() => Some(default_listener()?),
        None => None,
    };
    let rule = parse_rule(params)?;
    let captured =
        sf_audio::capture::capture(&audio, format, source.as_ref(), listener.as_ref(), rule)?;

    let run = run_dir_for(ctx, params, &cue.run_id)?;
    let wav_rel = params
        .get("out")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default_capture_name(&cue.run_id));
    let wav_path = run.write(&wav_rel, &captured.wav)?;
    let meta_rel = params
        .get("metadata")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{wav_rel}.json"));

    let metadata = serde_json::json!({
        "cue": cue_name,
        "cue_label": cue_label,
        "build": build_id(),
        "decode": {
            "status": "ok",
            "format": audio.format.label(),
            "sample_rate": audio.sample_rate,
            "channels": audio.channels,
            "frames": audio.frames,
            "duration_us": audio.duration_us(),
            "skipped_bytes": audio.skipped_bytes,
        },
        "wav": {
            "path": wav_path.to_string_lossy(),
            "bytes": captured.wav.len(),
            "sample_rate": captured.format.sample_rate,
            "channels": captured.format.channels,
            "frames": captured.frames,
            "duration_us": if captured.format.sample_rate == 0 {
                Value::Null
            } else {
                serde_json::json!(captured.frames.saturating_mul(1_000_000)
                    / u64::from(captured.format.sample_rate))
            },
            "pcm_hash": format!("{:016x}", captured.pcm_hash),
            "pcm_bytes": captured.pcm_bytes,
        },
        "render": render_json(&captured.report),
        "source": source_label(params, source.as_ref(), listener.as_ref()),
        "read_semantics": "the WAV is the render of the same decode the device is fed; when \
                           render.exact is true it is the decoder's samples byte for byte",
    });
    let text = serde_json::to_string_pretty(&metadata).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise the capture metadata")
            .context(e.to_string())
    })?;
    let meta_path = run.write(&meta_rel, text.as_bytes())?;

    Ok(serde_json::json!({
        "status": "captured",
        "cue": cue_name,
        "cue_label": cue_label,
        "wav_path": wav_path.to_string_lossy(),
        "metadata_path": meta_path.to_string_lossy(),
        "format": captured.format.label(),
        "sample_rate": captured.format.sample_rate,
        "channels": captured.format.channels,
        "frames": captured.frames,
        "wav_bytes": captured.wav.len(),
        "pcm_bytes": captured.pcm_bytes,
        "duration_us": audio.duration_us(),
        "decode": {
            "format": audio.format.label(),
            "skipped_bytes": audio.skipped_bytes,
        },
        "render": render_json(&captured.report),
        "source": source_label(params, source.as_ref(), listener.as_ref()),
        "pcm_hash": format!("{:016x}", captured.pcm_hash),
        "build": build_id(),
    }))
}
