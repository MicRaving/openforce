// SPDX-License-Identifier: GPL-3.0-or-later
//! `assets.audio`: the install's MP3 sounds to Ogg Opus in `<gamedata>/audio` (audio-r48,
//! `docs/MODERNISATION.md` 3.2).
//!
//! The rule (the owner's order of 2026-11-07, see [`target_bitrate`]):
//!
//! * a **music** track - one of the files the install's `SndTracks.lua` names as a stream track -
//!   becomes Opus at **320 kbps**, but never above the source MP3's own bitrate;
//! * every other **mono** MP3 (speech, effects) becomes mono Opus at **32 kbps**;
//! * stereo non-music MP3s and all WAVs stay as they are (nothing is written for them);
//! * output is always 48 kHz.
//!
//! **Lossless preparation.** A `.flac` or `.wav` beside the install's `sound/...` path with the
//! same relative name (`<install>/sound/speech/x.flac` for `sound/speech/x.mp3`) is encoded
//! *instead of* the MP3: music then gets the full 320 kbps (nothing to cap against) and the
//! mono rule applies to the lossless file's channel count.
//!
//! **Incremental.** `audio/manifest.json` keeps, per output, the FNV-1a hash of the bytes that
//! were encoded, the converter version and the bitrate; an unchanged entry whose output exists is
//! skipped, and outputs the new run no longer produces are removed.
//!
//! **One decision for both runs.** A dry run (`dry`: the setup's `--dry-run`) plans every job
//! exactly as a real run does - it reads the source, measures its channel count and bitrate and
//! compares the converter record - and only leaves the encode out. Its counters are therefore the
//! real run's counters, and a dry run writes nothing: no manifest, no output, and nothing removed
//! (a dry run that pruned the record made the next real run re-encode every file: the owner's
//! install, 2026-11-25, 7,399 files in 12 min).
//!
//! **The setup's record.** A packed install's converter record may name only part of the folder
//! (the outputs an earlier converter wrote and the current one still keeps), while the setup's own
//! stage record names every output of the run that made it. A key the converter record has no
//! entry for is current when the setup's record names that output and it is there; a key the
//! converter record does know is decided by its entry alone, so a changed source is always
//! re-encoded.
//!
//! **Playback** finds the result because the game mounts `<gamedata>/audio` over the paks and
//! `sf_audio::cues` tries a `.opus` twin before every `.mp3` path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;

use crate::assets_convert::fnv1a64;
use crate::commands::{default_path, env_path, Context};
use crate::jobs::{Progress, Stage, Watcher};

/// The converter's version: bump it when the rule or the encoder settings change, and every
/// output is redone.
pub const CONVERTER: &str = "audio-opus-2";
/// The folder in the game folder the outputs go into.
pub const AUDIO_DIR: &str = "audio";
/// Music at most this fast (bits per second).
pub const MUSIC_BPS: u32 = 320_000;
/// Mono speech and effects.
pub const SPEECH_BPS: u32 = 32_000;
const BATCH: usize = 96;

/// The bitrate (bits per second) a source gets, or `None` when it stays as it is.
///
/// `source_kbps` is the MP3's bitrate; `None` means a lossless source (no cap).
pub fn target_bitrate(music: bool, mono: bool, source_kbps: Option<u32>) -> Option<u32> {
    if music {
        let cap = source_kbps.map_or(MUSIC_BPS, |k| k.saturating_mul(1000));
        return Some(cap.min(MUSIC_BPS));
    }
    mono.then_some(SPEECH_BPS)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    source_hash: u64,
    converter: String,
    bitrate: u32,
    bytes: u64,
    /// `cbr` for music, `vbr` for speech (an older entry without the field is `vbr`).
    #[serde(default = "vbr_mode")]
    mode: String,
    /// The file's actual average bitrate in kbit/s.
    #[serde(default)]
    avg_kbps: u32,
    /// The size of the source file that was encoded (an entry without it is redone once).
    #[serde(default)]
    source_bytes: u64,
}

fn vbr_mode() -> String {
    "vbr".to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Manifest {
    entries: BTreeMap<String, Entry>,
}

impl Manifest {
    /// The record as the folder serves it: the loose `audio/manifest.json`, else the entry inside
    /// `audio.ofpak` (a packed install keeps no loose folder).
    fn load_in(files: &crate::folder_files::FolderFiles) -> Manifest {
        files
            .read("manifest.json")
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) -> R<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("manifest: {e}")))?;
        let tmp = dir.join("manifest.json.tmp");
        std::fs::write(&tmp, text).map_err(io("write manifest"))?;
        std::fs::rename(&tmp, dir.join("manifest.json")).map_err(io("replace manifest"))
    }
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

/// One planned file.
struct Job {
    /// The mounted path, `sound/....mp3`.
    key: String,
    music: bool,
    lossless: Option<PathBuf>,
}

/// `assets.audio`.
pub fn cmd_assets_audio(ctx: &Context, params: &Value) -> R<Value> {
    cmd_assets_audio_with(ctx, params, &Watcher::silent())
}

/// `assets.audio`, reporting progress and honouring a stop between batches.
pub fn cmd_assets_audio_with(_ctx: &Context, params: &Value, watcher: &Watcher) -> R<Value> {
    let install = default_path(params.get("install"), env_path("SPELLFORCE_INSTALL"), |r| {
        r.join("game_data").join("gamefiles_shard")
    });
    if !install.join("pak").is_dir() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "assets.audio needs the game install: `{}` has no pak/ folder",
            install.display()
        )));
    }
    let gamedata = match params.get("gamedata").and_then(Value::as_str) {
        Some(p) => PathBuf::from(p),
        None => sf_assets::GamedataDir::resolve()
            .map(|g| g.root().to_path_buf())
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("no game folder: set OPENFORCE_GAMEDATA or pass gamedata")
            })?,
    };
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(usize::MAX, |l| l as usize);
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
    // Opus is always encoded at the highest quality (the owner's order of 11-08): complexity 10.
    let complexity = params
        .get("opus_complexity")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(sf_audio::OPUS_COMPLEXITY))
        .clamp(0, 10) as u32;
    // A parameterless probe is a reach, not a job (`crate::probe`): with no filter, no limit and
    // no `all`, the call would convert the whole install - the work itself. The answer is a
    // refusal that names what a conversion run says, before the install is walked (the same rule as
    // `assets.convert`). The setup's sound stage passes `all: true`.
    if filter.is_empty() && limit == usize::MAX && !all {
        return Err(Error::new(ErrorKind::Schema)
            .context(
                "assets.audio: name what to convert (filter, limit for a bounded run, or all for \
                 the whole install); a parameterless call would convert the whole install",
            )
            .context("see: sfkit command schema assets.audio"));
    }
    // `limit: 0` selects no sound at all: a dry report, and nothing is converted.
    if limit == 0 {
        return Ok(json!({
            "status": "dry",
            "read_semantics": "limit 0 selects no sound; nothing was converted",
        }));
    }
    // `out` redirects the outputs (the corpus sample runs in a copy); default is the game folder.
    let redirected = params.get("out").and_then(Value::as_str);
    let out_dir = redirected.map_or_else(|| gamedata.join(AUDIO_DIR), PathBuf::from);
    // `dry`: report what a run would do and write nothing (the setup's `--dry-run`).
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    // The setup's own stage record's outputs (`openforce-setup.json`): a key the converter
    // record has no entry for is current when this names its output. The record names them by
    // the game folder's path (`audio/<output>`); [`run_jobs`] compares the output's own name.
    let trusted: std::collections::BTreeSet<String> = params
        .get("trusted")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter_map(|name| name.strip_prefix(AUDIO_DIR).map(|rest| rest.to_string()))
                .map(|rest| rest.trim_start_matches('/').to_string())
                .collect()
        })
        .unwrap_or_default();
    // The folder as a re-run sees it: the loose files, with `audio.ofpak` behind them.
    let files = match redirected {
        Some(_) => crate::folder_files::FolderFiles::loose(&out_dir),
        None => crate::folder_files::FolderFiles::open(&gamedata, AUDIO_DIR),
    };
    if !dry {
        std::fs::create_dir_all(&out_dir).map_err(io("create the audio folder"))?;
    }

    let (vfs, music) = mount(&install)?;
    let mut keys: Vec<String> = vfs
        .keys()
        .into_iter()
        .filter(|k| k.starts_with("sound/") && k.ends_with(".mp3"))
        .filter(|k| filter.is_empty() || k.contains(&filter))
        .map(str::to_string)
        .collect();
    keys.truncate(limit);
    let jobs: Vec<Job> = keys
        .into_iter()
        .map(|key| {
            let stem = key.trim_end_matches(".mp3").to_string();
            let lossless = ["flac", "wav"]
                .iter()
                .map(|ext| install.join(format!("{stem}.{ext}")))
                .find(|p| p.is_file());
            Job {
                music: music.contains(&key),
                key,
                lossless,
            }
        })
        .collect();

    let mut manifest = Manifest::load_in(&files);
    let total = jobs.len();
    let read = |key: &str| vfs.read_virtual(key);
    let tally = run_jobs(
        &jobs,
        &read,
        &files,
        &out_dir,
        &trusted,
        force,
        // A filtered or limited call never prunes; a dry run never prunes either (it decides
        // only what it would do).
        !dry && filter.is_empty() && limit == usize::MAX,
        complexity,
        dry,
        &mut manifest,
        watcher,
    )?;
    let (written, current, kept, failed) = (tally.written, tally.current, tally.kept, tally.failed);
    let would_write = tally.would_write;
    let cancelled = tally.cancelled;
    let removed = tally.removed;
    let failures = tally.failures;
    let out_bytes: u64 = manifest.entries.values().map(|e| e.bytes).sum();
    let source_bytes: u64 = manifest.entries.values().map(|e| e.source_bytes).sum();
    // Per music file: source size, output size and the output's actual average bitrate.
    let music_files: Vec<Value> = manifest
        .entries
        .iter()
        .filter(|(_, e)| e.mode == "cbr")
        .map(|(k, e)| {
            json!({"file": k, "target_kbps": e.bitrate / 1000, "avg_kbps": e.avg_kbps,
                   "source_bytes": e.source_bytes, "bytes": e.bytes})
        })
        .collect();
    Ok(json!({
        "converter": CONVERTER,
        "out": out_dir.display().to_string(),
        "opus_complexity": complexity,
        "total": total,
        "music_tracks": music.len(),
        "dry": dry,
        "would_write": would_write,
        "written": written,
        "current": current,
        "kept_original": kept,
        "failed": failed,
        "removed": removed,
        "cancelled": cancelled,
        "output_bytes": out_bytes,
        "source_bytes": source_bytes,
        "music": music_files,
        "failures": failures,
    }))
}

/// What one conversion run wrote and found, for a caller that is not the `assets.audio` command
/// (the setup's speech import): the same counters the command reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub total: usize,
    pub written: usize,
    pub would_write: usize,
    pub current: usize,
    pub kept: usize,
    pub failed: usize,
    pub removed: usize,
    pub cancelled: bool,
    pub failures: Vec<String>,
    /// The outputs' bytes and the sources' bytes, summed over the record's entries.
    pub output_bytes: u64,
    pub source_bytes: u64,
}

/// Convert `keys` (mounted paths such as `sound/speech/x.mp3`) into `out_dir` with the same rule,
/// record and dry-run as `assets.audio`. The setup's speech import uses it: its sources are the
/// install's current speech files and its output folder is `languages/<tag>/`, so the audio rule
/// (mono → Opus 32 kbit/s, everything else as it is) lives in one place.
///
/// `trusted` names the outputs the setup's own stage record lists, relative to `out_dir`
/// (`sound/speech/x.opus`); a key the converter's record does not know is current when it is
/// named there and the file is present.
pub fn convert_keys(
    read: &(dyn Fn(&str) -> R<Vec<u8>> + Sync),
    keys: &[String],
    out_dir: &Path,
    trusted: &BTreeSet<String>,
    dry: bool,
    complexity: u32,
    watcher: &Watcher,
) -> R<Report> {
    let jobs: Vec<Job> = keys
        .iter()
        .map(|key| Job {
            key: key.clone(),
            music: false,
            lossless: None,
        })
        .collect();
    let files = crate::folder_files::FolderFiles::loose(out_dir);
    if !dry {
        std::fs::create_dir_all(out_dir).map_err(io("create the audio folder"))?;
    }
    let mut manifest = Manifest::load_in(&files);
    let tally = run_jobs(
        &jobs,
        read,
        &files,
        out_dir,
        trusted,
        false,
        false,
        complexity,
        dry,
        &mut manifest,
        watcher,
    )?;
    let known: std::collections::BTreeSet<&str> = keys.iter().map(String::as_str).collect();
    let mut output_bytes = 0u64;
    let mut source_bytes = 0u64;
    for (key, entry) in &manifest.entries {
        if known.contains(key.as_str()) {
            output_bytes += entry.bytes;
            source_bytes += entry.source_bytes;
        }
    }
    Ok(Report {
        total: jobs.len(),
        written: tally.written,
        would_write: tally.would_write,
        current: tally.current,
        kept: tally.kept,
        failed: tally.failed,
        removed: tally.removed,
        cancelled: tally.cancelled,
        failures: tally.failures,
        output_bytes,
        source_bytes,
    })
}

/// Mount the install's script tree and archives in the engine's order; return the mount and the
/// set of music paths the track list names.
fn mount(install: &Path) -> R<(Vfs, BTreeSet<String>)> {
    let mut vfs = Vfs::new();
    // The install's own `script/`, or the original its setup record names (SETUP-01-1).
    let script = sf_install::game_files(install).script();
    vfs.add_directory("script", &script)?;
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .map_err(io("read the pak folder"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in paks {
        vfs.add_pak("", &pak)?;
    }
    // The music set: every `*.mp3` the track list names. `SndTracks.lua` is a list of
    // `SndAddTrack{Id, File, Type, Volume}` calls, each a streaming music track (the type is one of
    // the script's `SndAddTrackType` names: MainMenu, Combat, Battle, Night, ...; every type
    // streams music), so any file it names is music. The names are read from the script's string
    // constants, so a compiled script (Lua bytecode) and a text one give the same answer, and so
    // do the `if SndAddonInstalled` branches the engine picks between at run time: the union is
    // the music set. No corpus and no script execution is needed.
    let mut music: BTreeSet<String> = BTreeSet::new();
    let sources = [
        vfs.read_virtual("script/sndtracks.lua").ok(),
        std::fs::read(script.join("SndTracks.lua")).ok(),
    ];
    for bytes in sources.into_iter().flatten() {
        music.extend(mp3_names(&bytes));
    }
    Ok((vfs, music))
}

/// The `sound/<file>` path of every `*.mp3` string in a script, text or compiled: a string
/// constant ends right before its terminator (a quote in text, a NUL in bytecode), so the name is
/// the run of path characters in front of `.mp3`.
pub fn mp3_names(bytes: &[u8]) -> Vec<String> {
    let lower: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    let mut out = BTreeSet::new();
    let mut from = 0usize;
    while let Some(at) = lower
        .get(from..)
        .and_then(|s| s.windows(4).position(|w| w == b".mp3"))
    {
        let end = from + at + 4;
        let start = lower.get(..from + at).map_or(0, |s| {
            s.iter()
                .rposition(|b| {
                    !(b.is_ascii_alphanumeric()
                        || matches!(b, b'_' | b'-' | b'.' | b'/' | b'\\' | b' '))
                })
                .map_or(0, |p| p + 1)
        });
        if let Some(name) = lower
            .get(start..end)
            .and_then(|s| std::str::from_utf8(s).ok())
        {
            let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
            if leaf.len() > 4 && leaf.len() < 96 {
                out.insert(format!("sound/{leaf}"));
            }
        }
        from = end;
    }
    out.into_iter().collect()
}
fn opus_path(out_dir: &Path, key: &str) -> PathBuf {
    out_dir.join(key.trim_end_matches(".mp3").to_string() + ".opus")
}

/// The output's name relative to the audio folder (`sound/x.opus` for `sound/x.mp3`).
fn opus_relative(key: &str) -> String {
    format!("{}.opus", key.trim_end_matches(".mp3"))
}

/// What the rule makes of one job, decided from its source and the two records alone.
enum Plan {
    /// The recorded output describes this source: nothing to write.
    Current,
    /// The rule leaves the source file as it is (a stereo non-music MP3, a WAV).
    Kept,
    /// The output must be (re)made; a dry run only counts it.
    Make(Source),
}

/// The source of an output that must be made, with what the decision already learned about it.
struct Source {
    music: bool,
    hash: u64,
    bps: u32,
    mode: &'static str,
    bytes: Vec<u8>,
    /// The decoded source when the decision needed it (music's average bitrate, a lossless
    /// file's channel count).
    decoded: Option<sf_audio::decode::DecodedAudio>,
}

/// The counters one run reports. A dry run fills `would_write`; a real run `written`.
#[derive(Default)]
struct Tally {
    written: usize,
    would_write: usize,
    current: usize,
    kept: usize,
    failed: usize,
    removed: usize,
    cancelled: bool,
    failures: Vec<String>,
}

/// Decide one job without writing anything: read its source, measure it and compare the two
/// records. Both the dry and the real run go through this, so their counters agree.
fn plan(
    read: &(dyn Fn(&str) -> R<Vec<u8>> + Sync),
    job: &Job,
    files: &crate::folder_files::FolderFiles,
    known: Option<&Entry>,
    trusted: bool,
    force: bool,
) -> R<Plan> {
    let relative = opus_relative(&job.key);
    let (bytes, lossless) = match &job.lossless {
        Some(path) => (
            std::fs::read(path).map_err(io("read the lossless source"))?,
            true,
        ),
        None => (read(&job.key)?, false),
    };
    // The header says mono for the MP3; a lossless file is decoded below to learn its shape.
    let mp3_mono = sf_audio::mpeg::first_frame(&bytes).map(|f| f.channel_mode == 3);
    // Music is decoded first to measure the source's *average* bitrate: a variable-rate MP3's
    // first frame (often the encoder's info frame) says nothing about the rest.
    let decoded_early = if lossless || job.music {
        Some(sf_audio::decode(&bytes)?)
    } else {
        None
    };
    let source_kbps = match (&decoded_early, lossless) {
        (Some(d), false) if d.frames > 0 && d.sample_rate > 0 => {
            let payload = (bytes.len() as u64).saturating_sub(d.skipped_bytes);
            // To the nearest 8 kbps: the MPEG rates are multiples of 8 (tags and the last
            // partial frame only make the average a little lower).
            let kbps = (payload * 8 * u64::from(d.sample_rate) / d.frames / 1000 + 4) / 8 * 8;
            u32::try_from(kbps).ok()
        }
        _ => None,
    };
    let mono = match (&decoded_early, mp3_mono) {
        (Some(d), _) => d.channels == 1,
        (None, Some(m)) => m,
        (None, None) => false,
    };
    let Some(bps) = target_bitrate(job.music, mono, source_kbps) else {
        return Ok(Plan::Kept);
    };
    let hash = fnv1a64(&bytes);
    let mode = if job.music { "cbr" } else { "vbr" };
    if !force {
        // A recorded entry is the source of truth: a changed source (another hash, another
        // bitrate) is re-encoded even when the setup's record still names the output.
        if let Some(e) = known {
            if e.source_hash == hash
                && e.converter == CONVERTER
                && e.bitrate == bps
                && e.mode == mode
                && e.source_bytes != 0
                && files.present(&relative)
            {
                return Ok(Plan::Current);
            }
        } else if trusted && files.present(&relative) {
            // The converter's record does not know this key; the setup's own stage record names
            // its output and the source is one the rule converts (a stereo source was answered by
            // `Kept` above).
            return Ok(Plan::Current);
        }
    }
    Ok(Plan::Make(Source {
        music: job.music,
        hash,
        bps,
        mode,
        bytes,
        decoded: decoded_early,
    }))
}

/// Encode one decided source and write it: the record entry it leaves.
fn write_output(key: &str, source: Source, out_dir: &Path, complexity: u32) -> R<Entry> {
    let Source {
        music,
        hash,
        bps,
        mode,
        bytes,
        decoded,
    } = source;
    let audio = match decoded {
        Some(a) => a,
        None => sf_audio::decode(&bytes)?,
    };
    let samples: Vec<i16> = audio
        .raw
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect();
    let content = if music {
        sf_audio::Content::Music
    } else {
        sf_audio::Content::Speech
    };
    let secs = audio.frames as f64 / f64::from(audio.sample_rate.max(1));
    let file = sf_audio::encode_opus(
        &samples,
        audio.channels,
        audio.sample_rate,
        bps,
        content,
        complexity,
    )?;
    let avg_kbps = if secs > 0.0 {
        (file.len() as f64 * 8.0 / secs / 1000.0).round() as u32
    } else {
        0
    };
    let target = opus_path(out_dir, key);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io("create the output folder"))?;
    }
    let tmp = target.with_extension("opus.tmp");
    std::fs::write(&tmp, &file).map_err(io("write the opus file"))?;
    std::fs::rename(&tmp, &target).map_err(io("replace the opus file"))?;
    Ok(Entry {
        source_hash: hash,
        converter: CONVERTER.to_string(),
        bitrate: bps,
        bytes: file.len() as u64,
        mode: mode.to_string(),
        avg_kbps,
        source_bytes: bytes.len() as u64,
    })
}

/// Plan, and - unless `dry` - carry out, every job. `prune` removes the record entries and
/// outputs the rule no longer produces (only a full, real run does).
#[allow(clippy::too_many_arguments)] // the sources, the two records, the report and the flag
fn run_jobs(
    jobs: &[Job],
    read: &(dyn Fn(&str) -> R<Vec<u8>> + Sync),
    files: &crate::folder_files::FolderFiles,
    out_dir: &Path,
    trusted: &BTreeSet<String>,
    force: bool,
    prune: bool,
    complexity: u32,
    dry: bool,
    manifest: &mut Manifest,
    watcher: &Watcher,
) -> R<Tally> {
    let total = jobs.len();
    let mut tally = Tally::default();
    let mut changed = false;
    let mut keep: BTreeSet<String> = BTreeSet::new();
    let mut done = 0usize;
    for batch in jobs.chunks(BATCH) {
        if watcher.cancelled() {
            tally.cancelled = true;
            break;
        }
        let entries = &manifest.entries;
        let planned: Vec<(String, R<Plan>)> = batch
            .par_iter()
            .map(|job| {
                let known = entries.get(&job.key);
                let named = trusted.contains(&opus_relative(&job.key));
                (job.key.clone(), plan(read, job, files, known, named, force))
            })
            .collect();
        for (key, plan) in planned {
            match plan {
                Ok(Plan::Current) => {
                    tally.current += 1;
                    keep.insert(key);
                }
                Ok(Plan::Kept) => {
                    tally.kept += 1;
                    if !dry {
                        changed |= manifest.entries.remove(&key).is_some();
                    }
                }
                Ok(Plan::Make(source)) => {
                    if dry {
                        tally.would_write += 1;
                        continue;
                    }
                    match write_output(&key, source, out_dir, complexity) {
                        Ok(entry) => {
                            tally.written += 1;
                            keep.insert(key.clone());
                            manifest.entries.insert(key, entry);
                            changed = true;
                        }
                        Err(e) => {
                            tally.failed += 1;
                            if tally.failures.len() < 20 {
                                tally.failures.push(format!("{key}: {e}"));
                            }
                            // A failed file keeps whatever an earlier run produced.
                            keep.insert(key);
                        }
                    }
                }
                Err(e) => {
                    tally.failed += 1;
                    if tally.failures.len() < 20 {
                        tally.failures.push(format!("{key}: {e}"));
                    }
                    keep.insert(key);
                }
            }
        }
        done += batch.len();
        if changed {
            manifest.save(out_dir)?;
        }
        watcher.report(Progress {
            written: tally.written,
            skipped: tally.current + tally.kept,
            failed: tally.failed,
            ..Progress::counted(Stage::Sound, done, total)
        });
    }
    // Outputs the rule no longer produces.
    if prune && !dry {
        let stale: Vec<String> = manifest
            .entries
            .keys()
            .filter(|k| !keep.contains(*k))
            .cloned()
            .collect();
        for key in stale {
            let _ = std::fs::remove_file(opus_path(out_dir, &key));
            manifest.entries.remove(&key);
            tally.removed += 1;
        }
        if tally.removed > 0 {
            manifest.save(out_dir)?;
        }
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;

    #[test]
    fn music_names_come_from_text_and_compiled_strings() {
        let text = br#"SndAddTrack{Id = 5, File = "spellforce.mp3", Type = "MainMenu"} -- x"#;
        assert_eq!(mp3_names(text), vec!["sound/spellforce.mp3".to_string()]);
        let mut compiled = b"\x1bLua\0\x0e".to_vec();
        compiled.extend_from_slice(b"Battle_Music1.MP3\0\x01\0Type\0");
        assert_eq!(
            mp3_names(&compiled),
            vec!["sound/battle_music1.mp3".to_string()]
        );
    }

    #[test]
    fn the_bitrate_rule_table() {
        // (music, mono, source kbps) -> bits per second
        let table: [(bool, bool, Option<u32>, Option<u32>); 9] = [
            (false, true, Some(128), Some(32_000)),
            (false, true, Some(64), Some(32_000)),
            (false, false, Some(128), None),
            (false, false, None, None),
            (true, false, Some(320), Some(320_000)),
            (true, false, Some(128), Some(128_000)),
            (true, true, Some(96), Some(96_000)),
            (true, false, None, Some(320_000)),
            (false, true, None, Some(32_000)),
        ];
        for (music, mono, src, want) in table {
            assert_eq!(
                target_bitrate(music, mono, src),
                want,
                "{music} {mono} {src:?}"
            );
        }
    }

    // --- a dry run and a real run over the same install -------------------------------

    /// Three MPEG-1 Layer III frames of silence at 44.1 kHz, 128 kbit/s; `mono` sets the channel
    /// mode bits of the header (3 = single channel), the body stays zeroed.
    fn mp3_frames(mono: bool) -> Vec<u8> {
        let fourth = if mono { 0xC0 } else { 0x00 };
        let mut out = Vec::new();
        for _ in 0..3 {
            let mut frame = vec![0xFF, 0xFB, 0x90, fourth];
            frame.resize(417, 0x00);
            out.extend_from_slice(&frame);
        }
        out
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfkit-audio-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An `audio.ofpak` holding `entries` (relative names below `audio/`).
    fn pack(root: &Path, entries: &[(&str, Vec<u8>)]) {
        let mut writer = sf_pack::PackWriter::new();
        for (name, bytes) in entries {
            writer.add(sf_pack::EntryInput::new(
                format!("audio/{name}"),
                bytes.clone(),
            ));
        }
        std::fs::write(root.join("audio.ofpak"), writer.finish().unwrap()).unwrap();
    }

    /// A record entry that describes encoding `bytes` at `bps`.
    fn entry_for(bytes: &[u8], bps: u32, mode: &str) -> Entry {
        Entry {
            source_hash: fnv1a64(bytes),
            converter: CONVERTER.to_string(),
            bitrate: bps,
            bytes: 1,
            mode: mode.to_string(),
            avg_kbps: 0,
            source_bytes: bytes.len() as u64,
        }
    }

    /// Run `jobs` (whose sources are `sources`) over the folder at `root`.
    fn run(
        root: &Path,
        sources: &[(&str, Vec<u8>)],
        trusted: &[&str],
        manifest: &mut Manifest,
        dry: bool,
    ) -> Tally {
        let jobs: Vec<Job> = sources
            .iter()
            .map(|(key, _)| Job {
                key: (*key).to_string(),
                music: false,
                lossless: None,
            })
            .collect();
        let table: BTreeMap<String, Vec<u8>> = sources
            .iter()
            .map(|(key, bytes)| ((*key).to_string(), bytes.clone()))
            .collect();
        let read = move |key: &str| {
            table
                .get(key)
                .cloned()
                .ok_or_else(|| sf_core::error::Error::new(sf_core::error::ErrorKind::Io))
        };
        let files = crate::folder_files::FolderFiles::open(root, AUDIO_DIR);
        let trusted: BTreeSet<String> = trusted.iter().map(|n| (*n).to_string()).collect();
        if !dry {
            // The command creates the output folder for a real run (`cmd_assets_audio_with`).
            std::fs::create_dir_all(root.join(AUDIO_DIR)).unwrap();
        }
        run_jobs(
            &jobs,
            &read,
            &files,
            &root.join(AUDIO_DIR),
            &trusted,
            false,
            true,
            10,
            dry,
            manifest,
            &Watcher::silent(),
        )
        .unwrap()
    }

    /// The owner's interrupted install (2026-11-25): `audio.ofpak` holds the record and most
    /// outputs, the loose `audio/` folder holds a few files a stopped run left behind. A dry run
    /// must not write or remove anything - it used to empty the record, and the run that followed
    /// re-encoded all 7,399 files.
    #[test]
    fn a_dry_run_leaves_the_record_and_the_outputs_alone() {
        let root = scratch("dry-record");
        let mono = mp3_frames(true);
        let stereo = mp3_frames(false);
        let mut recorded = Manifest::default();
        recorded
            .entries
            .insert("sound/a.mp3".to_string(), entry_for(&mono, 32_000, "vbr"));
        pack(
            &root,
            &[
                ("manifest.json", serde_json::to_vec(&recorded).unwrap()),
                ("sound/a.opus", b"current output".to_vec()),
            ],
        );
        // The stopped run's leftover, and a record the stage saved loose.
        std::fs::create_dir_all(root.join(AUDIO_DIR).join("sound")).unwrap();
        std::fs::write(root.join(AUDIO_DIR).join("sound/b.opus"), b"partial").unwrap();
        let loose_record = serde_json::to_vec(&recorded).unwrap();
        std::fs::write(root.join(AUDIO_DIR).join("manifest.json"), &loose_record).unwrap();

        let sources = [
            ("sound/a.mp3", mono.clone()),
            ("sound/b.mp3", stereo.clone()),
        ];
        let mut manifest =
            Manifest::load_in(&crate::folder_files::FolderFiles::open(&root, AUDIO_DIR));
        let dry = run(&root, &sources, &[], &mut manifest, true);
        assert_eq!((dry.would_write, dry.current, dry.kept), (0, 1, 1));
        assert_eq!(dry.removed, 0, "a dry run removes nothing");
        assert_eq!(
            std::fs::read(root.join(AUDIO_DIR).join("manifest.json")).unwrap(),
            loose_record,
            "a dry run must not rewrite the record"
        );
        assert!(root.join(AUDIO_DIR).join("sound/b.opus").is_file());

        // The real run then agrees with the dry run: the recorded output is current, the stereo
        // source stays as it is, and nothing is encoded again.
        let mut manifest =
            Manifest::load_in(&crate::folder_files::FolderFiles::open(&root, AUDIO_DIR));
        let real = run(&root, &sources, &[], &mut manifest, false);
        assert_eq!((real.written, real.current, real.kept), (0, 1, 1));
        assert_eq!(
            (real.written, real.current, real.kept),
            (dry.would_write, dry.current, dry.kept)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A source the record does not describe is encoded (by both runs), and the record then
    /// describes it: the second real run writes nothing.
    #[test]
    fn a_source_without_a_record_is_written_and_then_current() {
        let root = scratch("stale");
        std::fs::create_dir_all(root.join(AUDIO_DIR)).unwrap();
        let mono = mp3_frames(true);
        // A record that describes other bytes: this source changed.
        let mut recorded = Manifest::default();
        recorded.entries.insert(
            "sound/a.mp3".to_string(),
            entry_for(b"other", 32_000, "vbr"),
        );
        let mut manifest = recorded.clone();
        let sources = [("sound/a.mp3", mono.clone())];
        let dry = run(&root, &sources, &[], &mut manifest, true);
        assert_eq!((dry.would_write, dry.current), (1, 0));
        let real = run(&root, &sources, &[], &mut manifest, false);
        assert_eq!((real.written, real.current), (1, 0));
        assert_eq!(real.written, dry.would_write);
        assert!(root.join(AUDIO_DIR).join("sound/a.opus").is_file());
        assert_eq!(
            manifest.entries.get("sound/a.mp3").map(|e| e.source_hash),
            Some(fnv1a64(&mono))
        );
        // Now the record describes the output: a second run encodes nothing.
        let again = run(&root, &sources, &[], &mut manifest, false);
        assert_eq!((again.written, again.current), (0, 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The setup's record fills in for the keys a packed converter record does not name - and
    /// only for those: a key the converter record knows is decided by its entry alone.
    #[test]
    fn the_setup_record_stands_in_for_the_keys_the_converter_record_does_not_name() {
        let root = scratch("trusted");
        let mono = mp3_frames(true);
        let stale = mp3_frames(true);
        let mut recorded = Manifest::default();
        // The converter record knows `a` and describes it; it knows `b` with another hash.
        recorded
            .entries
            .insert("sound/a.mp3".to_string(), entry_for(&mono, 32_000, "vbr"));
        recorded.entries.insert(
            "sound/b.mp3".to_string(),
            entry_for(b"other", 32_000, "vbr"),
        );
        pack(
            &root,
            &[
                ("manifest.json", serde_json::to_vec(&recorded).unwrap()),
                ("sound/a.opus", b"a".to_vec()),
                ("sound/b.opus", b"b".to_vec()),
                ("sound/c.opus", b"c".to_vec()),
            ],
        );
        let mut manifest =
            Manifest::load_in(&crate::folder_files::FolderFiles::open(&root, AUDIO_DIR));
        let sources = [
            ("sound/a.mp3", mono.clone()),
            ("sound/b.mp3", stale.clone()),
            ("sound/c.mp3", mono.clone()),
        ];
        let trusted = ["sound/a.opus", "sound/b.opus", "sound/c.opus"];
        let dry = run(&root, &sources, &trusted, &mut manifest, true);
        // `a` is recorded and current, `b` is recorded and stale (the entry wins), `c` is named
        // only by the setup's record and is there: current.
        assert_eq!((dry.would_write, dry.current, dry.kept), (1, 2, 0));
        let real = run(&root, &sources, &trusted, &mut manifest, false);
        assert_eq!((real.written, real.current), (1, 2));
        let _ = std::fs::remove_dir_all(&root);
    }
}
