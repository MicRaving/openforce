// SPDX-License-Identifier: GPL-3.0-or-later
//! The command registry — the single vocabulary behind CLI, control channel and MCP
//! (`docs/AGENT_SURFACE.md` §3).
//!
//! A command is data (`id`, `summary`, `params` JSON Schema, `run`). `command list`,
//! `command help <id>` and `command call <id> --params <json>` operate on it; the TCP
//! control channel and the MCP server (WP-08) wrap the same table. A command missing from
//! any front is not done.

use crate::session::{RunDir, Session};
use serde_json::Value;
use sf_core::error::{Error, ErrorKind, R};
use std::path::Path;

/// Everything a command run needs. `cwd` is the run directory: artefacts go there, the
/// installation is read-only (`docs/AGENT_SURFACE.md` §4).
///
/// `session` is the headless sim this context drives. A CLI invocation gets a fresh one; the
/// control channel and the MCP server keep one alive for the life of the connection, so
/// `sim.step` and `sim.state.dump` can see what `sim.world.create` made.
///
/// The session is behind an `Rc`, so a **clone of the context shares the world** rather than
/// copying it. That is what lets a component that must own its context for `'static` - the
/// script host (`crate::simhost`), which the Lua runtime keeps alive inside the VM - drive the
/// same session the registry dispatches into. A clone is otherwise a copy of the run directory
/// and the run-root flag, and nothing in this crate mutates either.
#[derive(Clone)]
pub struct Context {
    pub cwd: std::path::PathBuf,
    pub session: std::rc::Rc<std::cell::RefCell<Session>>,
    /// Whether the caller declared its working directory **as** the run directory.
    ///
    /// A CLI invocation is the user choosing where their files go, so its cwd is a run
    /// directory (`sfkit command call … --params '{"path":"state.json"}'` writes where they
    /// ran it). A long-running front (the control channel, the MCP server) is a *session*, and
    /// a session must not scatter artefacts into whatever directory it was started in: for
    /// those, a command that writes by default lands under `.openforce-runs/<id>`
    /// (`cargo xtask rundirs`, enforced by `xtask rundirs`).
    pub cwd_is_run_root: bool,
}

impl Context {
    pub fn new(cwd: impl Into<std::path::PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            session: std::rc::Rc::new(std::cell::RefCell::new(Session::new())),
            cwd_is_run_root: false,
        }
    }

    /// A context for a CLI invocation: the working directory the user chose is the run
    /// directory, so an explicitly named artefact path is theirs to place.
    pub fn new_cli(cwd: impl Into<std::path::PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            session: std::rc::Rc::new(std::cell::RefCell::new(Session::new())),
            cwd_is_run_root: true,
        }
    }

    /// A context whose session can advance at most `budget` ticks - the bounded run behind
    /// `sfkit control --ticks N` (`docs/ARCHITECTURE.md` section 5).
    pub fn with_budget(cwd: impl Into<std::path::PathBuf>, budget: u64) -> Self {
        Self {
            cwd: cwd.into(),
            session: std::rc::Rc::new(std::cell::RefCell::new(Session::with_budget(budget))),
            cwd_is_run_root: false,
        }
    }
}

/// One command in the registry.
pub struct CommandSpec {
    pub id: &'static str,
    pub summary: &'static str,
    /// JSON Schema (as text) describing the `params` object.
    pub params: &'static str,
    pub run: fn(&Context, &Value) -> R<Value>,
}

fn cmd_tool_version(_ctx: &Context, _params: &Value) -> R<Value> {
    Ok(serde_json::json!({
        "tool": "sfkit",
        "version": env!("CARGO_PKG_VERSION"),
        "product": "openforce",
    }))
}

fn cmd_echo(_ctx: &Context, params: &Value) -> R<Value> {
    let value = params.get("value").and_then(|v| v.as_str()).unwrap_or("");
    Ok(serde_json::json!({ "value": value }))
}

fn cmd_corpus_manifest(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let json = sf_testkit::manifest::manifest_json(&install, &corpus);
    if params.get("require").and_then(|v| v.as_bool()) == Some(true) {
        sf_testkit::manifest::require_present(&json)?;
    }
    // Written next to the evidence the census belongs to; stdout keeps the default quiet.
    if let Some(out) = params.get("out").and_then(|v| v.as_str()) {
        let path = ctx.cwd.join(out);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                    .context(format!("create {}", parent.display()))
                    .context(e.to_string())
            })?;
        }
        let text = serde_json::to_string_pretty(&json).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                .context("serialise manifest")
                .context(e.to_string())
        })?;
        std::fs::write(&path, text).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("write {}", path.display()))
                .context(e.to_string())
        })?;
    }
    Ok(json)
}

/// `assets.hdmesh`: the HD-model conversion ([`crate::hdmesh`], `docs/spec/ASSETS-03-HDMESH.md`).
fn cmd_assets_hdmesh(ctx: &Context, params: &Value) -> R<Value> {
    crate::hdmesh::run(ctx, params)
}

/// `parity.run`: the T17.7 peer-oracle parity runner ([`crate::parity`]). It drives the rewrite's
/// own CLIs as an oracle, so it is a process-spawning command and lives beside the other
/// harness commands rather than in a library crate.
fn cmd_parity_run(ctx: &Context, params: &Value) -> R<Value> {
    crate::parity::run(ctx, params)
}

/// `campaign.walk`: the headless campaign walker ([`crate::walk`]).
fn cmd_campaign_walk(ctx: &Context, params: &Value) -> R<Value> {
    crate::walk::run(ctx, params)
}

/// `campaign.sweep`: every platform of the three campaigns in chain order ([`crate::walk`]).
fn cmd_campaign_sweep(ctx: &Context, params: &Value) -> R<Value> {
    crate::walk::run_sweep(ctx, params)
}

/// `campaign.inspect`: the world and script state a platform starts with ([`crate::walk`]).
fn cmd_campaign_inspect(ctx: &Context, params: &Value) -> R<Value> {
    crate::walk::run_inspect(ctx, params)
}

/// `walk.encode`: encode a numbered PNG frame sequence into an MP4 ([`crate::walk::encode`]).
fn cmd_walk_encode(ctx: &Context, params: &Value) -> R<Value> {
    crate::walk::encode::run(ctx, params)
}

/// `skirmish.run`: computer players against each other ([`crate::skirmish`]).
fn cmd_skirmish_run(ctx: &Context, params: &Value) -> R<Value> {
    crate::skirmish::run(ctx, params)
}

/// `mp.run`: the multiplayer lockstep harness ([`crate::mp`], brief phase P1).
fn cmd_mp_run(ctx: &Context, params: &Value) -> R<Value> {
    crate::mp::run(ctx, params)
}

/// `mp.peer`: one peer of a multi-process session over UDP ([`crate::mp::peer`], brief P7).
fn cmd_mp_peer(ctx: &Context, params: &Value) -> R<Value> {
    crate::mp::peer(ctx, params)
}

/// `mp.udp`: the two-process proof over real UDP ([`crate::mp::udp`], brief P7).
fn cmd_mp_udp(ctx: &Context, params: &Value) -> R<Value> {
    crate::mp::udp(ctx, params)
}

/// `mp.seats2v2`: the LanFreeGame maps' seat counts ([`crate::mp::seats_2v2`], brief P6).
fn cmd_mp_seats_2v2(ctx: &Context, params: &Value) -> R<Value> {
    crate::mp::seats_2v2(ctx, params)
}

/// `perf.run`: the T17.5 performance harness ([`crate::perf`]).
fn cmd_perf_run(ctx: &Context, params: &Value) -> R<Value> {
    crate::perf::run(ctx, params)
}

/// WP-12's playback front. Both handlers live in [`crate::audio`]: they decode a cue through
/// `sf-audio` and either feed a sink (`audio.play`) or write a WAV (`audio.capture`).
fn cmd_audio_play(ctx: &Context, params: &Value) -> R<Value> {
    crate::audio::cmd_audio_play(ctx, params)
}

/// FACE-01: the lipsync analyser on one clip, and the conversion into `<gamedata>/faces`.
fn cmd_face_lipsync(ctx: &Context, params: &Value) -> R<Value> {
    crate::face::cmd_face_lipsync(ctx, params)
}

fn cmd_lua_migrate(ctx: &Context, params: &Value) -> R<Value> {
    crate::lua::cmd_lua_migrate(ctx, params)
}

fn cmd_lua_decompile(ctx: &Context, params: &Value) -> R<Value> {
    crate::lua::cmd_lua_decompile(ctx, params)
}

fn cmd_assets_convert(ctx: &Context, params: &Value) -> R<Value> {
    crate::assets_convert::cmd_assets_convert(ctx, params)
}

/// ASSETS-02-CR4: the HD pack's repair mode and its placed-pack record ([`crate::hdrepair`]).
fn cmd_assets_repair(ctx: &Context, params: &Value) -> R<Value> {
    crate::hdrepair::cmd_assets_repair(ctx, params)
}

fn cmd_face_convert(ctx: &Context, params: &Value) -> R<Value> {
    crate::face::cmd_face_convert(ctx, params)
}

fn cmd_face_insert(ctx: &Context, params: &Value) -> R<Value> {
    crate::face_insert::cmd_face_insert(ctx, params)
}

fn cmd_face_template_pack(ctx: &Context, params: &Value) -> R<Value> {
    crate::face_template::cmd_face_template_pack(ctx, params)
}

fn cmd_audio_capture(ctx: &Context, params: &Value) -> R<Value> {
    crate::audio::cmd_audio_capture(ctx, params)
}

/// D7/D21a's conversion path on the front: the seven Bink cutscenes to MP4, verified against
/// the container and the documented row for each ([`crate::video`]).
fn cmd_video_transcode(ctx: &Context, params: &Value) -> R<Value> {
    crate::video::cmd_video_transcode(ctx, params)
}

/// D22's engine-side form: the Annex-B H.264 + ADTS AAC pair, written and checked against the
/// container ([`crate::video`]).
fn cmd_video_extract(ctx: &Context, params: &Value) -> R<Value> {
    crate::video::cmd_video_extract(ctx, params)
}

/// D22's decode: the pair back to pictures and PCM, verified against the container.
fn cmd_video_decode(ctx: &Context, params: &Value) -> R<Value> {
    crate::video::cmd_video_decode(ctx, params)
}

/// D22's playback: paced frames plus the audio through the one `sf-audio` device path.
fn cmd_video_play(ctx: &Context, params: &Value) -> R<Value> {
    crate::video::cmd_video_play(ctx, params)
}

/// The cutscene by the name the **game** uses: a campaign slot plus intro/outro, or `credits`,
/// resolved through `sf_script::cutscene_cue` and played by the `video.play` path
/// ([`crate::video`]).
fn cmd_video_cue(ctx: &Context, params: &Value) -> R<Value> {
    crate::video::cmd_video_cue(ctx, params)
}

/// WP-11's P-axis instrument on the front: the review sheet (`sf_render::review`).
///
/// `mode` is `render` (render each entry, then write the sheet) or `assemble` (build the sheet
/// from captures already on disk - the library **refuses an entry whose metadata sidecar is
/// missing**, because a picture without its tick, camera and sim hash is not evidence). The
/// `template` mode lives in the `openforce` CLI; it is the same library. The directory defaults
/// to a contained run directory, so a sheet cannot scatter into the working directory.
fn cmd_review_sheet(ctx: &Context, params: &Value) -> R<Value> {
    let mode = params
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("render");
    let spec_path = params.get("spec").and_then(Value::as_str).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context("review.sheet needs params.spec (a spec JSON file)")
    })?;
    let text = std::fs::read_to_string(spec_path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read {spec_path}"))
            .context(e.to_string())
    })?;
    let spec = sf_render::parse_sheet_spec(&text)?;
    let run = crate::commands::run_dir_for(ctx, params, "sheet")?;
    let dir = run.root();
    let report = match mode {
        "render" => sf_render::render_sheet(&spec, dir)?,
        "assemble" => sf_render::assemble_sheet(&spec, dir)?,
        other => {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "unknown review.sheet mode '{other}'; use 'render' or 'assemble'"
            )))
        }
    };
    Ok(serde_json::json!({
        "status": mode,
        "title": report.title,
        "tier": report.tier.label(),
        "tolerance": report.tolerance.describe(),
        "entries": report.entries.len(),
        "signed": report.signed,
        "unsigned": report.unsigned,
        "dir": dir.to_string_lossy(),
        "sheet_json": dir.join("sheet.json").to_string_lossy(),
        "sheet_md": dir.join("sheet.md").to_string_lossy(),
        "effects_note": report.effects_note,
    }))
}

/// WP-16 commands. Each handler lives in [`crate::mods`] because it drives `sf-mod` (layer 4).
fn cmd_mods_list(ctx: &Context, params: &Value) -> R<Value> {
    crate::mods::cmd_mods_list(ctx, params)
}
fn cmd_mods_mount(ctx: &Context, params: &Value) -> R<Value> {
    crate::mods::cmd_mods_mount(ctx, params)
}

fn cmd_mods_inspect(ctx: &Context, params: &Value) -> R<Value> {
    crate::mods::cmd_mods_inspect(ctx, params)
}

fn cmd_verify_containers(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    if require && (!install.is_dir() || !corpus.is_dir()) {
        return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context("verify.containers --require: a corpus root is not present"));
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither root present
    // there is no container to census, so the answer is a stated skip instead of a walk of the
    // tree root's own `game_data` - a multi-gigabyte census in a parameterless call.
    if !install.is_dir() && !corpus.is_dir() {
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!(
                "neither {} nor {} is present; pass install or corpus",
                install.display(),
                corpus.display()
            ),
        }));
    }

    const PAK_EXTS: &[&str] = &["pak"];
    const CHUNK_EXTS: &[&str] = &["sav", "map", "set", "atm", "bin", "cff"];

    let mut pak_files: Vec<std::path::PathBuf> = Vec::new();
    let mut chunk_files: Vec<std::path::PathBuf> = Vec::new();
    for root in [&install, &corpus] {
        if root.is_dir() {
            collect_by_ext(root, PAK_EXTS, &mut pak_files, 0);
            collect_by_ext(root, CHUNK_EXTS, &mut chunk_files, 0);
        }
    }
    pak_files.sort();
    chunk_files.sort();

    let mut pak_archives: u64 = 0;
    let mut pak_entries: u64 = 0;
    let mut pak_hash_matches: u64 = 0;
    let mut pak_crc_ok: u64 = 0;
    let mut chunk_files_total: u64 = 0;
    let mut chunk_descriptors: u64 = 0;
    let mut chunk_zlib: u64 = 0;
    let mut failures: Vec<serde_json::Value> = Vec::new();

    for path in &pak_files {
        match sf_io::pak::census(path) {
            Ok(c) => {
                pak_archives = pak_archives.saturating_add(c.archives as u64);
                pak_entries = pak_entries.saturating_add(c.entries as u64);
                pak_hash_matches = pak_hash_matches.saturating_add(c.hash_matches as u64);
                let crc_ok = c.per_archive.iter().filter(|a| a.crc_ok).count();
                pak_crc_ok = pak_crc_ok.saturating_add(crc_ok as u64);
                for stat in &c.per_archive {
                    if !stat.parse_ok {
                        failures.push(serde_json::json!({
                            "kind": "pak-parse",
                            "archive": stat.name,
                            "error": "archive did not parse"
                        }));
                    }
                }
            }
            Err(e) => failures.push(serde_json::json!({
                "kind": "pak", "path": path.to_string_lossy(), "error": e.to_string()
            })),
        }
    }
    for path in &chunk_files {
        match sf_io::chunkfile::census(path) {
            Ok(c) => {
                chunk_files_total = chunk_files_total.saturating_add(1);
                chunk_descriptors = chunk_descriptors.saturating_add(c.chunks as u64);
                chunk_zlib = chunk_zlib.saturating_add(c.zlib_chunks as u64);
                if let Some(f) = c.failure {
                    failures.push(serde_json::json!({
                        "kind": "chunkfile",
                        "path": path.to_string_lossy(),
                        "error": f
                    }));
                }
            }
            Err(e) => failures.push(serde_json::json!({
                "kind": "chunkfile", "path": path.to_string_lossy(), "error": e.to_string()
            })),
        }
    }

    let report = serde_json::json!({
        "read_semantics": "one census per file over install+unpacked; duplicated shard copies counted raw",
        "install": install.to_string_lossy(),
        "corpus": corpus.to_string_lossy(),
        "pak": {
            "archives": pak_archives,
            "entries": pak_entries,
            "hash_matches": pak_hash_matches,
            "crc_ok_archives": pak_crc_ok,
        },
        "chunkfile": {
            "files": chunk_files_total,
            "descriptors": chunk_descriptors,
            "zlib_chunks": chunk_zlib,
        },
        "failures": failures,
        "failure_count": failures.len(),
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
    });

    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-containers.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;

    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema)
                .context(format!(
                    "verify.containers: {} of {} files failed",
                    failures.len(),
                    pak_files.len().saturating_add(chunk_files.len())
                ))
                .context(format!("report written to {}", path.display())),
        )
    }
}

/// Collect files whose extension is in `exts` (read-only walk, bounded depth).
pub(crate) fn collect_by_ext(
    dir: &std::path::Path,
    exts: &[&str],
    out: &mut Vec<std::path::PathBuf>,
    depth: usize,
) {
    if depth >= 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            collect_by_ext(&path, exts, out, depth.saturating_add(1));
        } else if ft.is_file() {
            let matches = path
                .extension()
                .map(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    exts.contains(&e.as_str())
                })
                .unwrap_or(false);
            if matches {
                out.push(path);
            }
        }
    }
}

fn cmd_verify_maps(ctx: &Context, params: &Value) -> R<Value> {
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    if !corpus.is_dir() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.maps --require: the corpus root is not present"));
        }
        return Ok(
            serde_json::json!({ "status": "skipped", "reason": format!("{} is not present", corpus.display()) }),
        );
    }
    // The documented census: 158 under `map` + 23 editor samples under `Editor\maps`.
    let mut files = 0u64;
    let mut chunks = 0u64;
    let mut undecoded = 0u64;
    let mut roots = Vec::new();
    let mut failures: Vec<serde_json::Value> = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let root = corpus.join(rel);
        if !root.is_dir() {
            continue;
        }
        match sf_map::census(&root) {
            Ok(c) => {
                files += c.files() as u64;
                chunks += c.chunks() as u64;
                undecoded += c
                    .files
                    .iter()
                    .map(|f| f.undecoded_chunks as u64)
                    .sum::<u64>();
                for e in &c.failures {
                    failures
                        .push(serde_json::json!({ "root": root.to_string_lossy(), "error": e }));
                }
                roots.push(serde_json::json!({ "root": root.to_string_lossy(), "files": c.files(), "chunks": c.chunks() }));
            }
            Err(e) => {
                failures.push(serde_json::json!({ "root": root.to_string_lossy(), "error": e }))
            }
        }
    }
    let report = serde_json::json!({
        "read_semantics": "sf_map::census over map + Editor\\maps; a chunk stays undecoded (preserved) when its version does not close",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "files": files,
        "chunks": chunks,
        "undecoded": undecoded,
        "roots": roots,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-maps.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.maps: {} failures; report at {}",
                failures.len(),
                path.display()
            )),
        )
    }
}

fn cmd_verify_database(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    // A parameterless probe is a reach, not a job (`crate::probe`): an install root that is not
    // there is a stated skip. The base is looked for under that root only - the previous shape
    // fell back to the tree root's own `game_data`, so a probe censused the real database.
    if !install.is_dir() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.database --require: the install root is not present"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", install.display())
        }));
    }
    // shard0's copy when the doubled tree is present, else the install's own `data/` (or the
    // original its setup record names, SETUP-01-1).
    let base = {
        let shard = install.join("shard0").join("data").join("GameData.cff");
        if shard.is_file() {
            shard
        } else {
            sf_install::game_files(&install).data().join("GameData.cff")
        }
    };
    if !base.is_file() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.database --require: GameData.cff is not present"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", base.display())
        }));
    }

    let mut failures: Vec<serde_json::Value> = Vec::new();
    let mut bases: Vec<serde_json::Value> = Vec::new();
    let db = sf_data::Database::load(&base)?;
    let c = sf_data::dump::census(&db);
    if let Some(f) = &c.failure {
        failures.push(serde_json::json!({ "file": "GameData.cff", "error": f }));
    }
    bases.push(serde_json::json!({
        "file": base.to_string_lossy(),
        "chunks": c.chunks,
        "tables": c.tables,
        "records": c.records,
        "undecoded": c.undecoded,
        "closure_failures": c.rows.iter().filter(|r| !r.closure_exact).count(),
        "failure": c.failure,
    }));

    // The released mod example, when present: its census confirms the mod-database path.
    let mod_cff = install
        .parent()
        .map(|p| {
            p.join("mods")
                .join("examples")
                .join("dwarf_tower")
                .join("dwarf_tower_dependency.cff")
        })
        .unwrap_or_default();
    let mut mods: Vec<serde_json::Value> = Vec::new();
    if mod_cff.is_file() {
        match sf_data::Database::load(&mod_cff) {
            Ok(mdb) => {
                let mc = sf_data::dump::census(&mdb);
                if let Some(f) = &mc.failure {
                    failures
                        .push(serde_json::json!({ "file": mod_cff.to_string_lossy(), "error": f }));
                }
                mods.push(serde_json::json!({
                    "file": mod_cff.to_string_lossy(),
                    "chunks": mc.chunks,
                    "tables": mc.tables,
                    "records": mc.records,
                }));
            }
            Err(e) => failures.push(serde_json::json!({
                "file": mod_cff.to_string_lossy(), "error": e.to_string()
            })),
        }
    }

    let report = serde_json::json!({
        "read_semantics": "sf_data::Database::load + census; one row per chunk",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "base": bases,
        "mods": mods,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-database.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.database: {} failures; report at {}",
                failures.len(),
                path.display()
            )),
        )
    }
}

fn cmd_verify_vfs(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither root present
    // there is nothing to mount, so the answer is a stated skip instead of a walk of the tree
    // root's own `game_data` - a multi-gigabyte census in a parameterless call.
    if !install.is_dir() && !corpus.is_dir() {
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!(
                "neither {} nor {} is present; pass install or corpus",
                install.display(),
                corpus.display()
            ),
        }));
    }
    let mut failures: Vec<serde_json::Value> = Vec::new();
    let mut roots: Vec<serde_json::Value> = Vec::new();
    let mut probed = 0u64;
    for root in [install.clone(), corpus.clone()] {
        if !root.is_dir() {
            continue;
        }
        match sf_io::vfs::census(&root) {
            Ok(c) => {
                if !c.ok() {
                    for (path, why) in &c.skipped {
                        failures.push(serde_json::json!({ "file": path, "error": why }));
                    }
                }
                // Prove the read-through on the real database chunk, not just the counts.
                let gamedata = root.join("shard0").join("data").join("GameData.cff");
                let gamedata = if gamedata.is_file() {
                    Some(gamedata)
                } else {
                    let alt = root.join("data").join("GameData.cff");
                    alt.is_file().then_some(alt)
                };
                if let Some(g) = gamedata {
                    // Prove the read-through on the real database chunk, not just the counts.
                    let mut vfs = sf_io::vfs::Vfs::new();
                    if let Err(e) = vfs.add_chunk_file("gamedata", &g) {
                        failures.push(serde_json::json!({
                            "file": g.to_string_lossy(), "error": e.to_string()
                        }));
                    }
                    match vfs.read_virtual("gamedata/0000-07e0-v3") {
                        Ok(bytes) => {
                            let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                            if bytes.len() == 176_318 * 566 {
                                probed += len;
                            } else {
                                failures.push(serde_json::json!({
                                    "file": g.to_string_lossy(),
                                    "error": format!(
                                        "the text chunk read {len} bytes, expected 99795988"
                                    )
                                }));
                            }
                        }
                        Err(e) => failures.push(serde_json::json!({
                            "file": g.to_string_lossy(), "error": e.to_string()
                        })),
                    }
                }
                roots.push(serde_json::json!({
                    "root": root.to_string_lossy(),
                    "mounts": c.mounts,
                    "paks": c.paks,
                    "containers": c.containers,
                    "directory_files": c.directory_files,
                    "pak_entries": c.pak_entries,
                    "container_chunks": c.container_chunks,
                    "keys": c.keys,
                    "skipped": c.skipped.len(),
                    "walk_ms": c.walk_ms,
                }));
            }
            Err(e) => failures.push(
                serde_json::json!({ "root": root.to_string_lossy(), "error": e.to_string() }),
            ),
        }
    }
    if roots.is_empty() {
        if require {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(
                    "verify.vfs --require: neither the install nor the corpus root is present",
                ),
            );
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} and {} are both absent", install.display(), corpus.display())
        }));
    }
    let report = serde_json::json!({
        "read_semantics": "sf_io::vfs::census mounts every PAK (46/119,174 entries) and container found and indexes the tree; a skip would be a defect, so nothing is skipped",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "probe_bytes": probed,
        "roots": roots,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-vfs.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.vfs: {} failures; report at {}",
                failures.len(),
                path.display()
            )),
        )
    }
}

fn cmd_verify_saves(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    // A parameterless probe is a reach, not a job (`crate::probe`): an install root that is not
    // there is a stated skip. The saves are looked for under that root only - the previous shape
    // fell back to the tree root's own `game_data`, so a probe walked the real save tree.
    if !install.is_dir() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.saves --require: the install root is not present"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", install.display())
        }));
    }
    // The retail save tree: `save` at the install root, or inside a doubled shard.
    let root = {
        let direct = install.join("save");
        if direct.is_dir() {
            direct
        } else {
            let shard = install.join("shard0").join("save");
            if shard.is_dir() {
                shard
            } else {
                install.clone()
            }
        }
    };
    let has_saves = sf_save::census::census(&root)
        .map(|c| c.files_walked() > 0)
        .unwrap_or(false);
    if !has_saves {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.saves --require: no .sav files under the install tree"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("no .sav files under {}", root.display())
        }));
    }
    let c = sf_save::census::census_r(&root)?;
    let report = serde_json::json!({
        "read_semantics": "sf_save::census over the install .sav tree; classification is by chunk set, not by the header word; reseal and coverage are per-file proofs",
        "status": if c.failures.is_empty() { "ok" } else { "FAIL" },
        "files_walked": c.files_walked(),
        "distinct_images": c.distinct_images(),
        "char_saves": c.char_saves(),
        "map_saves": c.map_saves(),
        "unknown": c.unknown(),
        "decoded_char_saves": c.decoded_char_saves(),
        "reseal_identical": c.reseal_identical(),
        "coverage_exact": c.coverage_exact(),
        "decoded_payload_bytes": c.decoded_payload_bytes(),
        "stored_payload_bytes": c.stored_payload_bytes(),
        "failure_count": c.failures.len(),
        "failures": c.failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-saves.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if c.failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.saves: {} failures; report at {}",
                c.failures.len(),
                path.display()
            )),
        )
    }
}

fn cmd_verify_assets(ctx: &Context, params: &Value) -> R<Value> {
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    // The MSB population: 5,080 under `mesh` + 781 under `skinning` (FORMMATS.md §8).
    let roots = [corpus.join("mesh"), corpus.join("skinning")];
    let present: Vec<&std::path::PathBuf> = roots.iter().filter(|r| r.is_dir()).collect();
    if present.is_empty() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.assets --require: no mesh corpus directory is present"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} and {} are both absent", roots[0].display(), roots[1].display())
        }));
    }

    let mut failures: Vec<serde_json::Value> = Vec::new();
    let mut rows: Vec<serde_json::Value> = Vec::new();
    let mut files = 0u64;
    let mut submeshes = 0u64;
    let mut vertices = 0u64;
    let mut triangles = 0u64;
    let mut reencode_failures = 0u64;
    let mut limit_hits = 0u64;
    let mut material_names = 0u64;
    let mut inverted = 0u64;
    let mut left_handed = 0u64;
    for root in present {
        match sf_assets::census(root) {
            Ok(c) => {
                files += c.files() as u64;
                let audit = c.aggregate();
                submeshes += audit.submeshes as u64;
                vertices += audit.vertices;
                triangles += audit.triangles;
                left_handed += audit.triangles_left_handed;
                inverted += audit.triangles_inverted;
                material_names += audit.material_names as u64;
                limit_hits += audit.over_limit_submeshes as u64;
                reencode_failures += c.preservation_failures() as u64;
                if !c.ok() {
                    for f in &c.failures {
                        failures.push(
                            serde_json::json!({ "root": root.to_string_lossy(), "error": f }),
                        );
                    }
                }
                rows.push(serde_json::json!({
                    "root": root.to_string_lossy(),
                    "files": c.files(),
                    "submeshes": audit.submeshes,
                    "vertices": audit.vertices,
                    "triangles": audit.triangles,
                    "reencode_failures": c.preservation_failures(),
                    "limit_hits": audit.over_limit_submeshes,
                }));
            }
            Err(e) => {
                failures.push(serde_json::json!({ "root": root.to_string_lossy(), "error": e }));
            }
        }
    }

    let report = serde_json::json!({
        "read_semantics": "sf_assets::census over mesh + skinning; a failure is a parse/validation/closure/re-encode mismatch, nothing is skipped",
        "status": if failures.is_empty() && reencode_failures == 0 { "ok" } else { "FAIL" },
        "files": files,
        "submeshes": submeshes,
        "vertices": vertices,
        "triangles": triangles,
        "triangles_left_handed": left_handed,
        "triangles_inverted": inverted,
        "material_names": material_names,
        "limit_hits": limit_hits,
        "reencode_failures": reencode_failures,
        "roots": rows,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-assets.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() && reencode_failures == 0 {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.assets: {} failures ({} re-encode mismatches); report at {}",
                failures.len(),
                reencode_failures,
                path.display()
            )),
        )
    }
}

fn cmd_verify_textures(ctx: &Context, params: &Value) -> R<Value> {
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    if !corpus.is_dir() {
        if require {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context("verify.textures --require: the corpus root is not present"));
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", corpus.display())
        }));
    }

    // Walk the whole corpus, recurse into directories, and decode every `.dds` / `.tga`.
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    collect_textures(&corpus, &mut files, 0);
    files.sort();
    let mut failures: Vec<serde_json::Value> = Vec::new();
    let mut dds = 0u64;
    let mut tga = 0u64;
    let mut reencode_failures = 0u64;
    let mut histogram: std::collections::BTreeMap<&'static str, u64> = Default::default();
    for file in &files {
        let Some(kind) = file
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
        else {
            continue;
        };
        let kind = kind.as_str();
        if kind != "dds" && kind != "tga" {
            continue;
        }
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                failures.push(
                    serde_json::json!({ "file": file.to_string_lossy(), "error": e.to_string() }),
                );
                continue;
            }
        };
        let label = match sf_image::detect(&bytes) {
            Some(sf_image::ImageFormat::Dds) => "dds",
            Some(sf_image::ImageFormat::Tga) => "tga",
            _ => "",
        };
        let decoded = match label {
            "dds" => sf_image::decode_dds(&bytes),
            "tga" => sf_image::decode_tga(&bytes),
            _ => Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Parse)
                .context(format!("{}: unrecognised container", file.display()))),
        };
        match decoded {
            Ok(img) => {
                *histogram.entry(img.format.label()).or_insert(0) += 1;
                if label == "dds" {
                    dds += 1;
                    // The container re-encode must be byte-exact for the shipped variants.
                    match sf_image::Dds::parse(&bytes) {
                        Ok(container) if container.encode() != bytes => {
                            reencode_failures += 1;
                            failures.push(serde_json::json!({
                                "file": file.to_string_lossy(), "error": "dds re-encode not byte-identical"
                            }));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            reencode_failures += 1;
                            failures.push(serde_json::json!({ "file": file.to_string_lossy(), "error": e.to_string() }));
                        }
                    }
                } else {
                    tga += 1;
                    match sf_image::Tga::parse(&bytes) {
                        Ok(container) if container.encode() != bytes => {
                            reencode_failures += 1;
                            failures.push(serde_json::json!({
                                "file": file.to_string_lossy(), "error": "tga re-encode not byte-identical"
                            }));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            reencode_failures += 1;
                            failures.push(serde_json::json!({ "file": file.to_string_lossy(), "error": e.to_string() }));
                        }
                    }
                }
            }
            Err(e) => {
                failures.push(serde_json::json!({
                    "file": file.to_string_lossy(), "error": e.to_string()
                }));
            }
        }
    }

    let report = serde_json::json!({
        "read_semantics": "whole-corpus walk; every .dds/.tga decoded to RGBA8 and its container re-encode compared byte-for-byte; a skip would be a defect, so nothing is skipped",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "dds": dds,
        "tga": tga,
        "files_walked": files.len(),
        "format_histogram": histogram,
        "reencode_failures": reencode_failures,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-textures.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.textures: {} failures; report at {}",
                failures.len(),
                path.display()
            )),
        )
    }
}

fn collect_textures(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_textures(&path, out, depth.saturating_add(1));
        } else if ft.is_file() {
            let is_texture = path
                .extension()
                .map(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    e == "dds" || e == "tga"
                })
                .unwrap_or(false);
            if is_texture {
                out.push(path);
            }
        }
    }
}

pub(crate) fn env_path(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
}

/// `verify.lua`: compile every official `.lua` under the script corpus. The 10,523 files
/// under `game_data/lua_sources` are the engine's shipped gameplay logic (a GPL release),
/// so the gate is exact: one parse failure is a failure.
fn cmd_verify_lua(ctx: &Context, params: &Value) -> R<Value> {
    let corpus = default_path(params.get("corpus"), env_path("SPELLFORCE_LUA"), |root| {
        root.join("game_data").join("lua_sources")
    });
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    if !corpus.is_dir() {
        if require {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(format!(
                    "verify.lua --require: the script corpus is not present: {}",
                    corpus.display()
                )),
            );
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", corpus.display())
        }));
    }

    let mut files: Vec<std::path::PathBuf> = Vec::new();
    collect_scripts(&corpus, &mut files, 0);
    files.sort();
    let mut failures: Vec<serde_json::Value> = Vec::new();
    // Bucketed by the leading phrase of the error, as the other censuses bucket, so the
    // histogram stays about causes rather than paths.
    let mut kinds: std::collections::BTreeMap<String, u64> = Default::default();
    let mut parsed = 0u64;
    for file in &files {
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                *kinds.entry("read error".to_string()).or_insert(0) += 1;
                failures.push(
                    serde_json::json!({ "file": file.to_string_lossy(), "error": e.to_string() }),
                );
                continue;
            }
        };
        // A relative label keeps the report readable; the reference itself names chunks
        // with backquoted names like "file `x.lua'".
        let name = match file.strip_prefix(&corpus) {
            Ok(rel) => format!("file `{}'", rel.display()),
            Err(_) => format!("file `{}'", file.display()),
        };
        match sf_lua::check(&name, &bytes) {
            Ok(()) => parsed += 1,
            Err(e) => {
                let text = e.to_string();
                let key = text
                    .split(';')
                    .next()
                    .unwrap_or("(unknown)")
                    .trim()
                    .to_string();
                *kinds.entry(key).or_insert(0) += 1;
                failures.push(serde_json::json!({ "file": file.to_string_lossy(), "error": text }));
            }
        }
    }

    let report = serde_json::json!({
        "read_semantics": "every .lua under the script corpus compiled with the parser's own check; a failure is never skipped, and the count is exact",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "parsed": parsed,
        "total": files.len(),
        "error_histogram": kinds,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-lua.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.lua: {} of {} scripts did not compile; report at {}",
                failures.len(),
                files.len(),
                path.display()
            )),
        )
    }
}

/// `verify.luac`: load every compiled chunk the retail PAKs carry. This is the T6.6 load
/// path (the game runs bytecode, not source): the gate is that all of it reads.
fn cmd_verify_luac(ctx: &Context, params: &Value) -> R<Value> {
    let install = default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let require = params.get("require").and_then(|v| v.as_bool()) == Some(true);
    if !install.is_dir() {
        if require {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(format!(
                    "verify.luac --require: the installation root is not present: {}",
                    install.display()
                )),
            );
        }
        return Ok(serde_json::json!({
            "status": "skipped",
            "reason": format!("{} is not present", install.display())
        }));
    }

    let mut paks: Vec<std::path::PathBuf> = Vec::new();
    collect_ext(&install, "pak", &mut paks, 0);
    paks.sort();

    // One census per distinct stored path: the shard ships duplicated copies of several
    // archives, and counting those raw would double every number.
    let mut seen: std::collections::BTreeSet<String> = Default::default();
    let mut compiled = 0u64;
    let mut source_entries = 0u64;
    let mut other_entries = 0u64;
    let mut failures: Vec<serde_json::Value> = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            failures
                .push(serde_json::json!({ "pak": pak.to_string_lossy(), "error": "unreadable" }));
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            failures
                .push(serde_json::json!({ "pak": pak.to_string_lossy(), "error": "not a PAK" }));
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            let lower = stored.to_ascii_lowercase();
            if !lower.ends_with(".lua") && !lower.ends_with(".luac") {
                continue;
            }
            if !seen.insert(lower.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                failures.push(serde_json::json!({ "path": stored, "error": "unreadable entry" }));
                continue;
            };
            let is_compiled = data
                .get(..5)
                .map(|head| head == [0x1b, 0x4c, 0x75, 0x61, 0x40])
                .unwrap_or(false);
            if is_compiled {
                match sf_lua::undump(&format!("pak `{stored}'"), data) {
                    Ok(_) => compiled += 1,
                    Err(e) => {
                        failures.push(serde_json::json!({ "path": stored, "error": e.to_string() }))
                    }
                }
            } else if lower.ends_with(".lua") {
                // A plain-source entry is legitimate (the install ships exactly one); it is
                // counted, never converted, and the source gate owns its parse.
                source_entries += 1;
            } else {
                other_entries += 1;
            }
        }
    }

    let report = serde_json::json!({
        "read_semantics": "one census per distinct stored path across the install's PAK archives; every chunk with the Lua 4.0 dump signature is undumped and structurally checked (code ends in OP_END); source and other entries are counted, not converted",
        "status": if failures.is_empty() { "ok" } else { "FAIL" },
        "archives": paks.len(),
        "distinct_script_paths": seen.len(),
        "compiled_loaded": compiled,
        "source_entries": source_entries,
        "other_entries": other_entries,
        "failure_count": failures.len(),
        "failures": failures,
    });
    let out = params
        .get("out")
        .and_then(|v| v.as_str())
        .unwrap_or("reports/verify-luac.json");
    let path = ctx.cwd.join(out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("create {}", parent.display()))
                .context(e.to_string())
        })?;
    }
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
            .context("serialise report")
            .context(e.to_string())
    })?;
    std::fs::write(&path, text).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string())
    })?;
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                "verify.luac: {} chunks did not load; report at {}",
                failures.len(),
                path.display()
            )),
        )
    }
}

/// `verify.package`: check one `.ofpak` — or every `.ofpak` directly in a folder — end to end:
/// the archive reads, every name and index path is a plain relative path, the index lists exactly
/// the entries the archive holds, and every entry has its listed size and FNV-1a hash. That is the
/// check the game's boot does **not** run (`sf_mod::package::open` reads the index and the
/// manifest only); importing, installing or unpacking a package runs this first. The report names
/// the bytes the reader actually read, so "index only" and "end to end" are distinguishable.
fn cmd_verify_package(ctx: &Context, params: &Value) -> R<Value> {
    let _ = ctx;
    let given = params
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("verify.package: \"path\" is required")
        })?;
    let mut packages: Vec<std::path::PathBuf> = Vec::new();
    if given.is_dir() {
        let mut found = Vec::new();
        collect_ext(&given, "ofpak", &mut found, 0);
        found.sort();
        packages = found;
    } else {
        packages.push(given.clone());
    }
    let mut rows: Vec<Value> = Vec::new();
    let mut failures = 0usize;
    for package in &packages {
        let before = sf_pack::bytes_read();
        match sf_mod::package::verify(package) {
            Ok(opened) => rows.push(serde_json::json!({
                "path": package.to_string_lossy(),
                "ok": true,
                "id": opened.index.mod_id.clone(),
                "version": opened.index.version.clone(),
                "entries": opened.index.files.len(),
                "entries_bytes": opened.index.files.iter().map(|f| f.bytes).sum::<u64>(),
                "read_bytes": sf_pack::bytes_read().saturating_sub(before),
            })),
            Err(e) => {
                failures = failures.saturating_add(1);
                rows.push(serde_json::json!({
                    "path": package.to_string_lossy(),
                    "ok": false,
                    "error": e,
                    "read_bytes": sf_pack::bytes_read().saturating_sub(before),
                }));
            }
        }
    }
    let report = serde_json::json!({
        "status": if failures == 0 { "ok" } else { "failed" },
        "packages": rows,
        "checked": packages.len(),
        "failures": failures,
    });
    let path = match params.get("out").and_then(|v| v.as_str()) {
        Some(out) => std::path::PathBuf::from(out),
        None => std::path::PathBuf::from("reports/verify-package.json"),
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
    if let Err(e) = std::fs::write(&path, text) {
        return Err(Error::new(ErrorKind::Io)
            .context(format!("write {}", path.display()))
            .context(e.to_string()));
    }
    if failures == 0 {
        Ok(report)
    } else {
        Err(Error::new(ErrorKind::Schema).context(format!(
            "verify.package: {failures} of {} package(s) failed; report at {}",
            packages.len(),
            path.display()
        )))
    }
}

fn collect_ext(dir: &std::path::Path, ext: &str, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_ext(&path, ext, out, depth.saturating_add(1));
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

fn collect_scripts(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_scripts(&path, out, depth.saturating_add(1));
        } else if ft.is_file() {
            let is_script = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase() == "lua")
                .unwrap_or(false);
            if is_script {
                out.push(path);
            }
        }
    }
}

pub(crate) fn default_path(
    param: Option<&Value>,
    env: Option<std::path::PathBuf>,
    fallback: impl Fn(&std::path::Path) -> std::path::PathBuf,
) -> std::path::PathBuf {
    if let Some(p) = param.and_then(|v| v.as_str()) {
        return std::path::PathBuf::from(p);
    }
    if let Some(e) = env {
        return e;
    }
    tree_root()
        .map(|r| fallback(&r))
        .unwrap_or_else(|| fallback(std::path::Path::new(".")))
}

/// `command.list` and `command.help` make the surface discoverable without reading code
/// (`docs/AGENT_SURFACE.md` §3). They are themselves commands, so they reach every front.
fn cmd_command_list(_ctx: &Context, _params: &Value) -> R<Value> {
    let commands: Vec<Value> = COMMANDS
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id,
                "summary": c.summary,
                "params": params_schema(c),
            })
        })
        .collect();
    Ok(serde_json::json!({ "commands": commands }))
}

fn cmd_command_help(_ctx: &Context, params: &Value) -> R<Value> {
    let id = require_str(params, "id", "command.help requires params.id")?;
    match by_id(id) {
        Some(c) => Ok(serde_json::json!({
            "id": c.id,
            "summary": c.summary,
            "params": params_schema(c),
        })),
        None => Err(unknown_command(id)),
    }
}

/// `render.capture` (WP-11): render the session's world offscreen at a named tick and camera,
/// write the image and its metadata sidecar under the run directory, and return the paths.
///
/// Offscreen-first (`docs/AGENT_SURFACE.md` §3, rule 2): the frame is rendered into a texture and
/// read back to host memory, never taken from a window's swapchain. A machine with no adapter
/// answers `status: "skipped"` with the reason — the command never panics and never fabricates an
/// image. The scene is built device-lessly first, so its counts (and the refusal to claim
/// geometry for an empty scene) are the same numbers the tests assert.
fn cmd_render_capture(ctx: &Context, params: &Value) -> R<Value> {
    use sf_render::{
        build_scene, capture_scene, CameraSpec, CaptureOutcome, CaptureRequest, FigureAssets,
        MeshSource, SceneBuildOptions,
    };

    // The world first, before any parameter is read: a session with no world has nothing to
    // capture, and that refusal must not wait behind a scene build (a parameterless probe is a
    // reach, not a job - `crate::probe`).
    let map_path = params.get("map_path").and_then(Value::as_str);
    let session = ctx.session.borrow();
    let temporary_world;
    let world: &sf_game::World = if session.is_active() {
        session.world()?
    } else if let Some(path) = map_path {
        temporary_world = sf_render::world_from_map_file(Path::new(path))?;
        &temporary_world
    } else {
        return Err(Error::new(ErrorKind::Schema).context(
            "render.capture: the session has no world; call game.world.create first, or pass \
             map_path",
        ));
    };

    let tick_param = params.get("tick").and_then(Value::as_u64);
    let ticks_per_second = params
        .get("ticks_per_second")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(sf_render::DEFAULT_TICKS_PER_SECOND));
    let ticks_per_second = u32::try_from(ticks_per_second).map_err(|_| {
        Error::new(ErrorKind::Limit).context("render.capture: ticks_per_second does not fit u32")
    })?;
    let width = u32::try_from(params.get("width").and_then(Value::as_u64).unwrap_or(640)).map_err(
        |_| Error::new(ErrorKind::Limit).context("render.capture: width does not fit u32"),
    )?;
    let height = u32::try_from(params.get("height").and_then(Value::as_u64).unwrap_or(480))
        .map_err(|_| {
            Error::new(ErrorKind::Limit).context("render.capture: height does not fit u32")
        })?;

    let tick = match tick_param {
        Some(t) if session.is_active() && t != world.tick => {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "render.capture: tick {t} does not match the session's tick {}; a capture \
                     cannot rewind the world (step it to the tick you want)",
                world.tick
            )))
        }
        Some(t) => t,
        None => world.tick,
    };

    let camera = match params.get("camera") {
        Some(value) => Some(CameraSpec::from_json(value)?),
        None => None,
    };

    let mut options = SceneBuildOptions {
        tick,
        ticks_per_second,
        camera,
        placeholder_objects: params
            .get("placeholder")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..SceneBuildOptions::default()
    };
    options.content.object = params.get("object_mesh").and_then(Value::as_str).map(|p| {
        let mut source = MeshSource::new(p);
        source.texture = params
            .get("object_texture")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        source
    });
    if let Some(mesh) = params.get("figure_mesh").and_then(Value::as_str) {
        let mut figure = FigureAssets::new(mesh);
        figure.skin = params
            .get("figure_skin")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        figure.skeleton = params
            .get("figure_skeleton")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        figure.animation = params
            .get("figure_animation")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        figure.texture = params
            .get("figure_texture")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        options.content.figure = Some(figure);
    }
    options.content.terrain_texture = params
        .get("terrain_texture")
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from);
    // Where a material's texture *name* is resolved to a file: the tree the install ships
    // (`texture\`). Without it a scene can only use textures named explicitly, which is why
    // the auto-resolution this parameter feeds was invisible on the three fronts.
    options.content.texture_root = params
        .get("texture_root")
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from);

    let scene = build_scene(world, &options)?;
    let stats = scene.stats.clone();
    let camera_spec = scene.camera.clone();
    let sim_hash = format!("{:016x}", world.state_hash());

    let image_rel = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("frame.png");
    let metadata_rel = match params.get("metadata").and_then(Value::as_str) {
        Some(p) => p.to_string(),
        None => Path::new(image_rel)
            .with_extension("json")
            .to_string_lossy()
            .into_owned(),
    };
    // Its own run directory, never the process working directory: the capture of a map is
    // identified by the map, so two captures of different maps do not overwrite each other.
    let run_id = map_path
        .and_then(|p| Path::new(p).file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "render".to_string());
    let run = crate::commands::run_dir_for(ctx, params, &run_id)?;
    let image_path = run.resolve(image_rel)?;
    let metadata_path = run.resolve(&metadata_rel)?;

    let request = CaptureRequest {
        scene,
        image_path,
        metadata_path,
        width,
        height,
        tick,
        sim_hash: sim_hash.clone(),
        build: format!("openforce-sfkit-{}", env!("CARGO_PKG_VERSION")),
    };
    match capture_scene(&request)? {
        CaptureOutcome::Captured(result) => Ok(serde_json::json!({
            "status": "captured",
            "image": result.image_path.to_string_lossy(),
            "metadata": result.metadata_path.to_string_lossy(),
            "tick": tick,
            "sim_hash": sim_hash,
            "build": result.metadata.build,
            "resolution": result.metadata.resolution,
            "camera": camera_spec,
            "stats": stats,
            "backend": result.metadata.backend,
            "adapter": result.metadata.adapter,
        })),
        CaptureOutcome::Skipped { reason } => Ok(serde_json::json!({
            "status": "skipped",
            "reason": reason,
            "tick": tick,
            "sim_hash": sim_hash,
            "resolution": [width, height],
            "camera": camera_spec,
            "stats": stats,
        })),
    }
}

fn require_str<'a>(params: &'a Value, key: &str, message: &str) -> R<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context(message.to_string()))
}

/// The params schema of a command as JSON, with a conservative fallback if the registry text
/// ever stops parsing. Used by `command.list`/`command.help` and by MCP's `tools/list`.
pub fn params_schema(spec: &CommandSpec) -> Value {
    serde_json::from_str(spec.params).unwrap_or_else(|_| serde_json::json!({ "type": "object" }))
}

/// Run one registry command. This is the single routing point the CLI, the control channel and
/// The tuning a run would resolve (round 47, second pass): the mods at the mount root, then the
/// user's file. Shared by `config.list` and the app's own boot path in spirit; this is the read-only
/// view a modder inspects before starting the game.
fn tuning_resolution(ctx: &Context, params: &Value) -> R<sf_config::Resolution> {
    let root = default_path(params.get("install"), env_path("SPELLFORCE_INSTALL"), |r| {
        r.join("game_data").join("gamefiles_shard")
    });
    let mut layers: Vec<sf_config::Layer> = Vec::new();
    if let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) {
        layers.extend(sf_mod::tuning_layers(&plan).layers);
    }
    let want_user = params.get("user").and_then(Value::as_bool).unwrap_or(true);
    if want_user {
        let path = params
            .get("tuning")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from)
            .or_else(sf_config::user_path);
        if let Some(path) = path {
            if let Ok(text) = std::fs::read_to_string(&path) {
                layers.push(sf_config::Layer::of_user(&path, text));
            }
        }
    }
    let _ = ctx;
    Ok(sf_config::resolve(&layers))
}

fn cmd_config_list(ctx: &Context, params: &Value) -> R<Value> {
    let resolution = tuning_resolution(ctx, params)?;
    let mut keys = Vec::new();
    for key in sf_config::keys::all() {
        let value = resolution
            .config
            .get(key)
            .map(sf_config::Value::render)
            .unwrap_or_default();
        // The last layer that set it is the one in force; nothing set means the default.
        let source = resolution
            .applied
            .iter()
            .rev()
            .find(|a| a.key == key)
            .map(|a| a.origin.label())
            .unwrap_or_else(|| "default".to_string());
        keys.push(serde_json::json!({
            "path": key.path(),
            "section": key.section.name(),
            "key": key.key,
            "kind": key.kind.name(),
            "scope": key.scope.name(),
            "default": key.default_text(),
            "value": value,
            "source": source,
        }));
    }
    let warnings: Vec<String> = resolution
        .diagnostics
        .iter()
        .map(sf_config::Diagnostic::render)
        .collect();
    Ok(serde_json::json!({
        "count": keys.len(),
        "applied": resolution.applied_count(),
        "warnings": warnings,
        "reference": "docs/CONFIG-REFERENCE.md",
        "keys": keys,
    }))
}

fn cmd_config_reference(ctx: &Context, params: &Value) -> R<Value> {
    let text = sf_config::reference();
    match params.get("out").and_then(Value::as_str) {
        Some(rel) => {
            let run = run_dir_for(ctx, params, "config.reference")?;
            let path = run.resolve(rel)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    Error::new(ErrorKind::Io)
                        .context(format!("create {}", parent.display()))
                        .context(e.to_string())
                })?;
            }
            std::fs::write(&path, &text).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("write {}", path.display()))
                    .context(e.to_string())
            })?;
            Ok(serde_json::json!({
                "path": path.display().to_string(),
                "keys": sf_config::count(),
            }))
        }
        None => Ok(serde_json::json!({
            "keys": sf_config::count(),
            "markdown": text,
        })),
    }
}

/// the MCP server all use; an id absent from the table is the same refusal everywhere
/// (`docs/AGENT_SURFACE.md` §3).
pub fn dispatch(ctx: &Context, id: &str, params: &Value) -> R<Value> {
    match by_id(id) {
        Some(c) => {
            validate_params(c, params)?;
            (c.run)(ctx, params)
        }
        None => Err(unknown_command(id)),
    }
}

/// The run directory a command writes into: `params.run_dir` when the caller names one
/// (relative to the session's working directory, refused when absolute or escaping), else a
/// directory of its own under `.openforce-runs/<id>`.
///
/// **No command may use the session's working directory as its run root.** Four commands did
/// — the scenario runner, the perf harness, `audio.capture` and `render.capture` — and each
/// scattered its artefacts into whatever directory the process happened to sit in
/// (`cargo xtask rundirs`: a session writes only into its own run directory). The rule is enforced
/// by `xtask rundirs`, which fails on the old shape.
pub(crate) fn run_dir_for(ctx: &Context, params: &Value, id: &str) -> R<RunDir> {
    match params.get("run_dir").and_then(Value::as_str) {
        Some(rel) if !rel.trim().is_empty() => {
            // The same rule `RunDir::resolve` applies to an artefact path: no absolute paths,
            // no components that leave the root.
            let candidate = Path::new(rel);
            if candidate.is_absolute() {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "run_dir '{rel}' is absolute; a session writes only under its run directory"
                )));
            }
            for component in candidate.components() {
                if !matches!(
                    component,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                ) {
                    return Err(Error::new(ErrorKind::Schema)
                        .context(format!("run_dir '{rel}' leaves the run directory")));
                }
            }
            RunDir::new(ctx.cwd.join(candidate))
        }
        // A CLI invocation declared its directory as the run root; a long-running front did
        // not, and gets a directory of its own.
        _ if ctx.cwd_is_run_root => RunDir::new(ctx.cwd.clone()),
        _ => RunDir::new(ctx.cwd.join(".openforce-runs").join(safe_component(id))),
    }
}

/// A run id reduced to one path component: a name from a file must not walk out of the run
/// root it names.
pub(crate) fn safe_component(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "run".to_string()
    } else {
        cleaned
    }
}

/// Check `params` against the command's own published schema before running it.
///
/// The schema is the contract the three fronts advertise (`command list --json` /
/// `command schema <id>`), so it is enforced where every front converges — here — rather
/// than trusted per front. The checks that matter are the ones a typo violates: an unknown
/// key would otherwise be *silently ignored* (so `{"map_id": …}` would quietly build the
/// default world) and a missing required key would reach a handler that has no value to
/// work with. Types and enums are the next layer of the same check.
///
/// `video.cue` calls this on the params it hands to `video.play`, so a sibling that forwards
/// its caller's object is checked by the same contract as a direct call.
pub(crate) fn validate_params(spec: &CommandSpec, params: &Value) -> R<()> {
    // A registry entry with an unreadable schema is a defect in the registry, not in the
    // caller; surface it as such instead of guessing.
    let schema: Value = serde_json::from_str(spec.params).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context(format!(
                "command '{}' has an unreadable params schema",
                spec.id
            ))
            .context(e.to_string())
    })?;
    let Some(obj) = params.as_object() else {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!("'{}': params must be a JSON object", spec.id)));
    };
    let properties = schema.get("properties").and_then(|p| p.as_object());
    // `additionalProperties: false` closes the object: a key outside `properties` is a
    // typo, not something to ignore. Absent or true means the object is open.
    let allows_extra = schema
        .get("additionalProperties")
        .and_then(|a| a.as_bool())
        .unwrap_or(true);
    if !allows_extra {
        let accepted: Vec<&str> = properties
            .map(|p| p.keys().map(String::as_str).collect())
            .unwrap_or_default();
        for key in obj.keys() {
            if !accepted.contains(&key.as_str()) {
                let hint = if accepted.is_empty() {
                    format!("'{}' takes no parameters", spec.id)
                } else {
                    format!("'{}' accepts: {}", spec.id, accepted.join(", "))
                };
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!("'{}': unknown parameter '{key}'", spec.id))
                    .context(hint));
            }
        }
    }
    if let Some(required) = schema.get("required").and_then(|r| r.as_array()) {
        for name in required.iter().filter_map(|v| v.as_str()) {
            if !obj.contains_key(name) {
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!(
                        "'{}': missing required parameter '{name}'",
                        spec.id
                    ))
                    .context(format!("see: sfkit command schema {}", spec.id)));
            }
        }
    }
    Ok(())
}

pub fn unknown_command(id: &str) -> Error {
    Error::new(ErrorKind::Schema)
        .context(format!("unknown command '{id}'"))
        .context("see: sfkit command list")
}

/// Workspace root, resolved from the running binary: the nearest ancestor of the exe that is a
/// Cargo workspace with an `apps/` folder, else this binary's own compile-time location (a
/// development tool started from somewhere else still finds its tree).
///
/// A shipped binary must not depend on a build-machine path: the walk-up answers first, so a
/// release build finds the tree it sits in (or none, when it sits in `dist/`), and this
/// binary's own build location only serves a `cargo run` from an unusual working directory.
pub fn repo_root() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("OPENFORCE_TREE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.join("Cargo.toml").is_file())
    {
        return Some(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("Cargo.toml").is_file() && ancestor.join("apps").is_dir() {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    // This binary's build location: `Rust/apps/sfkit` → the workspace two parents up.
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let rust = manifest.ancestors().nth(2)?;
    Some(rust.to_path_buf())
}

/// The workspace tree root (`Rust/..`) — where `game_data` lives.
pub fn tree_root() -> Option<std::path::PathBuf> {
    repo_root()?.parent().map(|p| p.to_path_buf())
}

/// The registry. Order is the documented order of `command list`.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "tool.version",
        summary: "Tool identity: name and build version.",
        params: "{\"type\":\"object\",\"additionalProperties\":false}",
        run: cmd_tool_version,
    },
    CommandSpec {
        id: "echo",
        summary: "Identity command used to prove the registry and control path work.",
        params: "{\"type\":\"object\",\"properties\":{\"value\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_echo,
    },
    CommandSpec {
        id: "command.list",
        summary: "List every command in the registry, with its params schema.",
        params: "{\"type\":\"object\",\"additionalProperties\":false}",
        run: cmd_command_list,
    },
    CommandSpec {
        id: "command.help",
        summary: "Print one command's summary and params schema.",
        params: "{\"type\":\"object\",\"properties\":{\"id\":{\"type\":\"string\"}},\"required\":[\"id\"],\"additionalProperties\":false}",
        run: cmd_command_help,
    },
    CommandSpec {
        id: "corpus.manifest",
        summary: "Walk the corpora and write the pinned manifest (counts, extensions, hash).",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_corpus_manifest,
    },
    CommandSpec {
        id: "assets.hdmesh",
        summary: "Subdivide the install's models into <gamedata>/models_hd/*.glb (ASSETS-03).",
        params: "{\"type\":\"object\",\"properties\":{\"corpus\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"names\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"category\":{\"enum\":[\"building\",\"nature\",\"figure\"]},\"limit\":{\"type\":\"integer\",\"minimum\":1},\"force\":{\"type\":\"boolean\"},\"max_levels\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":4},\"figure_segments\":{\"type\":\"integer\",\"minimum\":3,\"maximum\":4},\"extreme\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: cmd_assets_hdmesh,
    },
    CommandSpec {
        id: "parity.run",
        summary: "Compare our readers with the peer CLIs (sfchunk/sfvfs/sfconv) field by field on a sampled corpus; pins the peer revision.",
        params: "{\"type\":\"object\",\"properties\":{\"peer_root\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"chunk_files\":{\"type\":\"integer\",\"minimum\":0},\"paks\":{\"type\":\"integer\",\"minimum\":0},\"meshes\":{\"type\":\"integer\",\"minimum\":0},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_parity_run,
    },
    // T17.5 — the performance harness. Frame time needs WP-11's renderer, so the harness measures
    // the workloads that exist and states what it defers.
    CommandSpec {
        id: "perf.run",
        summary: "Measure load times, sim throughput and scenario overhead, best-of-N, and list what is deferred.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"maps\":{\"type\":\"integer\",\"minimum\":0},\"files\":{\"type\":\"integer\",\"minimum\":0},\"ticks\":{\"type\":\"integer\",\"minimum\":0},\"n\":{\"type\":\"integer\",\"minimum\":1},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_perf_run,
    },
    CommandSpec {
        id: "skirmish.run",
        summary: "Play computer players against each other on a multiplayer map headless and report the winner, time, buildings, armies and causes.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"inspect\":{\"type\":\"boolean\"},\"seats\":{\"type\":\"array\",\"items\":{\"enum\":[\"easy\",\"medium\",\"hard\",\"extreme\"]}},\"places\":{\"type\":\"array\",\"items\":{\"type\":\"integer\",\"minimum\":0}},\"seed\":{\"type\":\"integer\",\"minimum\":0},\"seeds\":{\"type\":\"array\",\"items\":{\"type\":\"integer\",\"minimum\":0}},\"rotate\":{\"type\":\"boolean\"},\"races\":{\"type\":\"array\",\"items\":{\"type\":[\"integer\",\"null\"]}},\"ticks\":{\"type\":\"integer\",\"minimum\":1},\"knowledge\":{\"enum\":[\"fair\",\"faithful\"]},\"log\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: cmd_skirmish_run,
    },
    // The multiplayer harness (brief phase P1, assessment L7): N lockstep peers in one process
    // over a chaos'd fake link, `sync_report` compared every 16 ticks, the first divergence
    // named by subsystem.
    CommandSpec {
        id: "mp.seats2v2",
        summary: "List the LanFreeGame maps' seat counts and the ones that seat 2v2 (the lobby's team games).",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_mp_seats_2v2,
    },
    CommandSpec {
        id: "mp.run",
        summary: "Run N lockstep peers (the multiplayer harness) on one map over a chaos'd fake link and report divergence by subsystem.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"humans\":{\"type\":\"integer\",\"minimum\":2,\"maximum\":4},\"seed\":{\"type\":\"integer\",\"minimum\":0},\"ticks\":{\"type\":\"integer\",\"minimum\":1},\"loss\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":1000},\"dup\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":1000},\"reorder\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":1000},\"latency\":{\"type\":\"integer\",\"minimum\":0},\"difficulty\":{\"enum\":[\"easy\",\"medium\",\"hard\",\"extreme\"]},\"tilt\":{\"type\":\"boolean\"},\"expect_clean\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: cmd_mp_run,
    },
    CommandSpec {
        id: "mp.peer",
        summary: "One lockstep peer of a multi-process session over real UDP (sf-net's Session); spawned by mp.udp.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"humans\":{\"type\":\"integer\",\"minimum\":2,\"maximum\":4},\"seed\":{\"type\":\"integer\",\"minimum\":0},\"ticks\":{\"type\":\"integer\",\"minimum\":1},\"me\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":4},\"peers\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"difficulty\":{\"enum\":[\"easy\",\"medium\",\"hard\",\"extreme\"]}},\"required\":[\"me\",\"peers\"],\"additionalProperties\":false}",
        run: cmd_mp_peer,
    },
    CommandSpec {
        id: "mp.udp",
        summary: "The two-process proof: this process plays player 1 and spawns players 2..n (mp.peer) over loopback UDP; compares every hashed tick's subsystem hashes.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"humans\":{\"type\":\"integer\",\"minimum\":2,\"maximum\":4},\"seed\":{\"type\":\"integer\",\"minimum\":0},\"ticks\":{\"type\":\"integer\",\"minimum\":1},\"port\":{\"type\":\"integer\",\"minimum\":1024,\"maximum\":65000},\"out_dir\":{\"type\":\"string\"},\"tilt\":{\"type\":\"boolean\"},\"expect_clean\":{\"type\":\"boolean\"},\"difficulty\":{\"enum\":[\"easy\",\"medium\",\"hard\",\"extreme\"]}},\"additionalProperties\":false}",
        run: cmd_mp_udp,
    },
    CommandSpec {
        id: "campaign.walk",
        summary: "Walk campaign maps headless from a new game, chained through their portals, and report quests, portals and stalls.",
        params: "{\"type\":\"object\",\"properties\":{\"platform\":{\"type\":\"integer\"},\"ticks\":{\"type\":\"integer\",\"minimum\":0},\"maps\":{\"type\":\"integer\",\"minimum\":1},\"flags\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"honest\":{\"type\":\"boolean\"},\"mode\":{\"enum\":[\"assisted\",\"honest\"]},\"assists\":{\"type\":\"object\",\"properties\":{\"heal\":{\"type\":\"boolean\"},\"teleport\":{\"type\":\"boolean\"},\"smite\":{\"type\":\"boolean\"},\"object_talk\":{\"type\":\"boolean\"}},\"additionalProperties\":false}},\"required\":[\"platform\"],\"additionalProperties\":false}",
        run: cmd_campaign_walk,
    },
    CommandSpec {
        id: "campaign.sweep",
        summary: "Walk every platform of the three campaigns in chain order (honest by default, each from the state the platform before it left) and report per-platform quests, stalls and assists.",
        params: "{\"type\":\"object\",\"properties\":{\"ticks\":{\"type\":\"integer\",\"minimum\":0},\"platforms\":{\"type\":\"array\",\"items\":{\"type\":\"integer\"}},\"campaigns\":{\"type\":\"array\",\"items\":{\"type\":\"integer\"}},\"flags\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"expected_level\":{\"type\":\"boolean\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"honest\":{\"type\":\"boolean\"},\"mode\":{\"enum\":[\"assisted\",\"honest\"]},\"assists\":{\"type\":\"object\",\"properties\":{\"heal\":{\"type\":\"boolean\"},\"teleport\":{\"type\":\"boolean\"},\"smite\":{\"type\":\"boolean\"},\"object_talk\":{\"type\":\"boolean\"}},\"additionalProperties\":false}},\"additionalProperties\":false}",
        run: cmd_campaign_sweep,
    },
    CommandSpec {
        id: "campaign.inspect",
        summary: "Read a campaign platform's world and script state (placed figures and their flags, objects, buildings, chests, inventory, a flag's setters and waiters, an NPC's machines) after N ticks. Read-only.",
        params: "{\"type\":\"object\",\"properties\":{\"platform\":{\"type\":\"integer\"},\"ticks\":{\"type\":\"integer\",\"minimum\":0},\"npc\":{\"type\":\"integer\"},\"flag\":{\"type\":\"string\"},\"chest\":{\"type\":\"integer\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"platform\"],\"additionalProperties\":false}",
        run: cmd_campaign_inspect,
    },
    CommandSpec {
        id: "walk.encode",
        summary: "Encode a numbered PNG frame sequence (a scenario's `set frame_dir`) into an MP4 with ffmpeg (H15).",
        params: "{\"type\":\"object\",\"properties\":{\"frames\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"fps\":{\"type\":\"integer\",\"minimum\":1},\"pattern\":{\"type\":\"string\"},\"ffmpeg\":{\"type\":\"string\"}},\"required\":[\"frames\",\"out\"],\"additionalProperties\":false}",
        run: cmd_walk_encode,
    },
    // The live playtest front (`docs/TESTING.md`, "Live playtest driver"): the real game as its own
    // process, driven one request at a time (`crate::play`).
    CommandSpec {
        id: "play.start",
        summary: "Start a live playtest session: the real game in its own hidden window with its own run and save folder under target/playtest; returns {session, addr, run_dir}.",
        params: "{\"type\":\"object\",\"properties\":{\"campaign\":{\"enum\":[\"OrderOfDawn\",\"BreathOfWinter\",\"ShadowOfThePhoenix\"]},\"map\":{\"type\":\"string\"},\"save\":{\"type\":\"string\"},\"autostart\":{\"type\":\"boolean\"},\"hero\":{\"type\":\"array\",\"items\":{\"type\":\"integer\"}},\"window\":{\"type\":\"array\",\"items\":{\"type\":\"integer\"}},\"hd\":{\"type\":\"boolean\"},\"hidden\":{\"type\":\"boolean\"},\"speed\":{\"type\":\"number\"},\"settings\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"id\":{\"type\":\"string\"},\"exe\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"timeout_s\":{\"type\":\"integer\",\"minimum\":1}},\"additionalProperties\":false}",
        run: crate::play::run_start,
    },
    CommandSpec {
        id: "play.step",
        summary: "Run scenario lines (click, key, wait_until, setup, expect, quicksave, load...) in a live session; stops at the first failing line and says which.",
        params: "{\"type\":\"object\",\"properties\":{\"session\":{\"type\":\"string\"},\"line\":{\"type\":\"string\"},\"lines\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"timeout_s\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"session\"],\"additionalProperties\":false}",
        run: crate::play::run_step,
    },
    CommandSpec {
        id: "play.read",
        summary: "Read probe paths (map.platform, hero.cell, quests.book, script.waits, errors, cheats, ...) or the whole snapshot from a live session.",
        params: "{\"type\":\"object\",\"properties\":{\"session\":{\"type\":\"string\"},\"path\":{\"type\":\"string\"},\"paths\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"snapshot\":{\"type\":\"boolean\"},\"timeout_s\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"session\"],\"additionalProperties\":false}",
        run: crate::play::run_read,
    },
    CommandSpec {
        id: "play.capture",
        summary: "Take a picture of the live game window at its native resolution; the reply's `png` is the file's absolute path.",
        params: "{\"type\":\"object\",\"properties\":{\"session\":{\"type\":\"string\"},\"name\":{\"type\":\"string\"},\"timeout_s\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"session\"],\"additionalProperties\":false}",
        run: crate::play::run_capture,
    },
    CommandSpec {
        id: "play.report",
        summary: "The live session's log so far, its error and cheat ledgers and the path of the replayable .scn of every step run.",
        params: "{\"type\":\"object\",\"properties\":{\"session\":{\"type\":\"string\"},\"timeout_s\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"session\"],\"additionalProperties\":false}",
        run: crate::play::run_report,
    },
    CommandSpec {
        id: "play.stop",
        summary: "End a live session: the game writes its report and replay and quits (stopped by its pid if it does not leave in 30 s).",
        params: "{\"type\":\"object\",\"properties\":{\"session\":{\"type\":\"string\"}},\"required\":[\"session\"],\"additionalProperties\":false}",
        run: crate::play::run_stop,
    },
    CommandSpec {
        id: "play.list",
        summary: "List the live playtest sessions (running or ended) under target/playtest.",
        params: "{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}",
        run: crate::play::run_list,
    },
    CommandSpec {
        id: "verify.containers",
        summary: "Census the containers: PAKs, ChunkFiles, per-format parse failures.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_containers,
    },
    CommandSpec {
        id: "verify.database",
        summary: "Census the game database: GameData.cff (all 49 chunk types) + the mod sample.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_database,
    },
    CommandSpec {
        id: "verify.saves",
        summary: "Census the retail savegames: parse, classify, reseal and coverage.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_saves,
    },
    CommandSpec {
        id: "verify.maps",
        summary: "Census the maps: 181 files (map + Editor) with projections and preservation.",
        params: "{\"type\":\"object\",\"properties\":{\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_maps,
    },
    CommandSpec {
        id: "verify.assets",
        summary: "Census the meshes: 5,861 .msb (mesh + skinning) parsed, validated and re-encoded.",
        params: "{\"type\":\"object\",\"properties\":{\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_assets,
    },
    CommandSpec {
        id: "verify.vfs",
        summary: "Mount the whole corpus through the VFS and read a real chunk end to end.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_vfs,
    },
    CommandSpec {
        id: "verify.textures",
        summary: "Decode every .dds/.tga in the corpus to RGBA8 and check the container re-encode.",
        params: "{\"type\":\"object\",\"properties\":{\"corpus\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_textures,
    },
    CommandSpec {
        id: "verify.lua",
        summary: "Compile every official .lua script; the gate is 10,523 / 10,523 with zero failures.",
        params: "{\"type\":\"object\",\"properties\":{\"corpus\":{\"type\":\"string\",\"description\":\"the script corpus; defaults to SPELLFORCE_LUA, then the tree's game_data/lua_sources\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_lua,
    },
    CommandSpec {
        id: "verify.luac",
        summary: "Load every compiled Lua 4.0 chunk in the install's PAKs (the retail script format).",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_verify_luac,
    },
    CommandSpec {
        id: "verify.package",
        summary: "Check one .ofpak (or every .ofpak in a folder) end to end: names, the index against the archive's entries, every entry's size and hash. Import and install run it; the game's boot does not.",
        params: "{\"type\":\"object\",\"properties\":{\"path\":{\"type\":\"string\",\"description\":\"an .ofpak file, or a folder whose .ofpak files are all checked\"},\"out\":{\"type\":\"string\"}},\"required\":[\"path\"],\"additionalProperties\":false}",
        run: cmd_verify_package,
    },
    // The sf-game world (replaces the retired `sim.*` vocabulary; `archive/sf-sim/README.md`, archived, local only).
    CommandSpec {
        id: "game.world.create",
        summary: "Build the session's game world from a .map (real grid, GameData footprints, JobData.des) or a flat grid; figure-free.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\"},\"size\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":1024},\"install\":{\"type\":\"string\"},\"footprints\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: crate::game::cmd_world_create,
    },
    CommandSpec {
        id: "game.figure.spawn",
        summary: "Put a bare idle figure on a cell of the world (a tool convenience; maps' own figure placements are not read yet).",
        params: "{\"type\":\"object\",\"properties\":{\"cell\":{\"type\":\"object\",\"properties\":{\"x\":{\"type\":\"integer\",\"minimum\":0},\"y\":{\"type\":\"integer\",\"minimum\":0}},\"required\":[\"x\",\"y\"],\"additionalProperties\":false},\"index\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":65534},\"owner\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":65534}},\"required\":[\"cell\"],\"additionalProperties\":false}",
        run: crate::game::cmd_figure_spawn,
    },
    CommandSpec {
        id: "game.figure.list",
        summary: "List the world's live figures in index order (cell, owner, job, flags).",
        params: "{\"type\":\"object\",\"properties\":{\"limit\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":1000}},\"additionalProperties\":false}",
        run: crate::game::cmd_figure_list,
    },
    CommandSpec {
        id: "game.figure.inspect",
        summary: "Show one figure's record: cell, destination, height, job records, countdown, route length.",
        params: "{\"type\":\"object\",\"properties\":{\"index\":{\"type\":\"integer\",\"minimum\":0}},\"required\":[\"index\"],\"additionalProperties\":false}",
        run: crate::game::cmd_figure_inspect,
    },
    CommandSpec {
        id: "game.order.walk",
        summary: "Order a figure to walk (or run) to a cell: writes its pending walking job.",
        params: "{\"type\":\"object\",\"properties\":{\"index\":{\"type\":\"integer\",\"minimum\":0},\"to\":{\"type\":\"object\",\"properties\":{\"x\":{\"type\":\"integer\",\"minimum\":0},\"y\":{\"type\":\"integer\",\"minimum\":0}},\"required\":[\"x\",\"y\"],\"additionalProperties\":false},\"run\":{\"type\":\"boolean\"}},\"required\":[\"index\",\"to\"],\"additionalProperties\":false}",
        run: crate::game::cmd_order_walk,
    },
    CommandSpec {
        id: "game.step",
        summary: "Advance the game world by N ticks (default 1) within the session's tick budget.",
        params: "{\"type\":\"object\",\"properties\":{\"ticks\":{\"type\":\"integer\",\"minimum\":0}},\"additionalProperties\":false}",
        run: crate::game::cmd_step,
    },
    CommandSpec {
        id: "game.state",
        summary: "Summarise the game world: map, grid size, tick, figure count, tick budget and the state digest.",
        params: "{\"type\":\"object\",\"additionalProperties\":false}",
        run: crate::game::cmd_state,
    },
    // WP-11 — the renderer skeleton. `render.capture` is the offscreen capture the P-axis review
    // method needs (`docs/PARITY.md` §5): a named tick and camera, an image and a metadata
    // sidecar. The scene is built device-lessly, so the command works headless and skips loudly
    // when no adapter exists. Reachable from all three fronts like every other registry entry.
    CommandSpec {
        id: "render.capture",
        summary: "Render the session's world offscreen at a named tick and camera; write the image and a metadata sidecar.",
        params: "{\"type\":\"object\",\"properties\":{\"path\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"metadata\":{\"type\":\"string\"},\"tick\":{\"type\":\"integer\",\"minimum\":0},\"camera\":{\"type\":\"object\"},\"width\":{\"type\":\"integer\",\"minimum\":1},\"height\":{\"type\":\"integer\",\"minimum\":1},\"ticks_per_second\":{\"type\":\"integer\",\"minimum\":1},\"map_path\":{\"type\":\"string\"},\"object_mesh\":{\"type\":\"string\"},\"object_texture\":{\"type\":\"string\"},\"figure_mesh\":{\"type\":\"string\"},\"figure_skin\":{\"type\":\"string\"},\"figure_skeleton\":{\"type\":\"string\"},\"figure_animation\":{\"type\":\"string\"},\"figure_texture\":{\"type\":\"string\"},\"terrain_texture\":{\"type\":\"string\"},\"texture_root\":{\"type\":\"string\"},\"placeholder\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: cmd_render_capture,
    },
    // WP-13 (first slice) - the game UI. The HUD text and the minimap are drawn from inputs that
    // already exist: the measured font metrics, the map's own 0x35 markers and the TextIDs its
    // cells carry (resolved here through sf-data, which the renderer may not read). The report
    // states the cadence, the drift and the named refusal; the sidecar carries the numbers.
    CommandSpec {
        id: "ui.run",
        summary: "Draw the game HUD's text (the measured font metrics) and the minimap (the map's own 0x35 raster and markers, labels resolved from text chunk 2016) at a stated frame rate; write the frame and a sidecar under the run directory. Menus, panels, localisation and interaction are not in this slice.",
        params: "{\"type\":\"object\",\"properties\":{\"map\":{\"type\":\"string\",\"description\":\"a .map carrying a 0x35 lightmap and markers\"},\"font\":{\"type\":\"string\",\"description\":\"a font_*.tga face; defaults to the shipped 10-pixel face under params.corpus\"},\"corpus\":{\"type\":\"string\",\"description\":\"the unpacked corpus root; defaults to SPELLFORCE_CORPUS\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root, read-only; resolves GameData.cff for the marker labels\"},\"database\":{\"type\":\"string\",\"description\":\"a GameData.cff to resolve the marker TextIDs from; defaults to the install's, the corpus' neighbour's or SPELLFORCE_INSTALL's\"},\"labels\":{\"type\":\"boolean\",\"description\":\"resolve marker TextIDs through chunk 2016 (default true); when the database is absent the legend shows the ids\"},\"hud\":{\"type\":\"array\",\"items\":{\"type\":\"string\"},\"description\":\"the HUD text block, one entry per line (default: four lines naming the map, the markers and the cadence)\"},\"width\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":4096},\"height\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":4096},\"fps\":{\"type\":\"number\",\"exclusiveMinimum\":0,\"description\":\"the cadence in frames per second (default 30)\"},\"frames\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"how many frames to compose (default 18)\"},\"realtime\":{\"type\":\"boolean\",\"description\":\"wait for the cadence (default true); false is an unpaced run the drift report shows as short\"},\"window\":{\"type\":\"boolean\",\"description\":\"present the frames in a window at the run's cadence instead of only capturing them (default false); needs the main thread and realtime=true\"},\"tick\":{\"type\":\"integer\",\"minimum\":0},\"build\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"out\":{\"type\":\"string\",\"description\":\"the image, relative to the run directory (default hud.png)\"},\"metadata\":{\"type\":\"string\",\"description\":\"the sidecar, relative to the run directory (default hud.json)\"}},\"required\":[\"map\"],\"additionalProperties\":false}",
        run: crate::ui::cmd_ui_run,
    },
    // WP-13 (second slice) - a panel built from the savegame's own rows. The GD state-machine
    // table (`0x1770`, decoded by `sf-save`) is the list this slice can make true: every row's
    // name is the save's own string, the id is the entry's map key, and the three entry words the
    // layout exposes without meaning are shown raw and counted rather than named. The list
    // paginates by the panel's rectangle at the measured metrics, and the same windowed path
    // `ui.run` grew presents it.
    CommandSpec {
        id: "ui.panel",
        summary: "Draw one list panel from a savegame's own rows - the GD state-machine table (chunk 0x1770): each machine's name, its entry id, its state and transition counts, with the unlabelled entry words shown raw and counted. Paginates at the measured font metrics; writes the frame and a sidecar under the run directory, and presents it with window:true.",
        params: "{\"type\":\"object\",\"properties\":{\"save\":{\"type\":\"string\",\"description\":\"a .sav whose GD container carries a 0x1770 state-machine table\"},\"container\":{\"type\":\"integer\",\"minimum\":0,\"description\":\"the outer 0x24 chunk's id word to read; defaults to the first container whose 0x1770 decodes\"},\"page\":{\"type\":\"integer\",\"minimum\":0,\"description\":\"which page to draw, 0-based (default 0); a page past the last is refused by name\"},\"panel\":{\"type\":\"object\",\"properties\":{\"x\":{\"type\":\"integer\"},\"y\":{\"type\":\"integer\"},\"w\":{\"type\":\"integer\",\"minimum\":1},\"h\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"x\",\"y\",\"w\",\"h\"],\"additionalProperties\":false,\"description\":\"the panel's rectangle (default: the frame inset by 16 px)\"},\"hud\":{\"type\":\"array\",\"items\":{\"type\":\"string\"},\"description\":\"HUD lines drawn above nothing else (default: none - the panel carries its own title)\"},\"font\":{\"type\":\"string\",\"description\":\"a font_*.tga face; defaults to the shipped 10-pixel face under params.corpus\"},\"corpus\":{\"type\":\"string\",\"description\":\"the unpacked corpus root; defaults to SPELLFORCE_CORPUS\"},\"width\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":4096},\"height\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":4096},\"fps\":{\"type\":\"number\",\"exclusiveMinimum\":0,\"description\":\"the cadence in frames per second (default 30)\"},\"frames\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"how many frames to compose (default 6)\"},\"realtime\":{\"type\":\"boolean\",\"description\":\"wait for the cadence (default true); false is an unpaced run the drift report shows as short\"},\"window\":{\"type\":\"boolean\",\"description\":\"present the frames in a window at the run's cadence instead of only capturing them (default false); needs the main thread and realtime=true\"},\"tick\":{\"type\":\"integer\",\"minimum\":0},\"build\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"out\":{\"type\":\"string\",\"description\":\"the image, relative to the run directory (default panel.png)\"},\"metadata\":{\"type\":\"string\",\"description\":\"the sidecar, relative to the run directory (default panel.json)\"}},\"required\":[\"save\"],\"additionalProperties\":false}",
        run: crate::ui::cmd_ui_panel,
    },
    CommandSpec {
        id: "review.sheet",
        summary: "The P-axis review sheet: render or assemble a sheet of named entries, stating the tier judged, the tolerance and the retail side as an owner fill-in.",
        params: "{\"type\":\"object\",\"properties\":{\"spec\":{\"type\":\"string\"},\"mode\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"spec\"],\"additionalProperties\":false}",
        run: cmd_review_sheet,
    },
    // WP-16: mods and content compatibility. Discovery, the mount list and mount order are
    // T16.1; the database composition is T16.2 and the mod script load is T16.3. All three
    // read the installation only and write under the run directory.
    CommandSpec {
        id: "config.list",
        summary: "Every tuning key with its kind, scope, default, current value and the layer that set it (mod or the user's file; docs/MODS.md 6).",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\",\"description\":\"the mount root whose mods.json names the mods (default SPELLFORCE_INSTALL or the tree)\"},\"tuning\":{\"type\":\"string\",\"description\":\"the user file (default %LOCALAPPDATA%/OpenForce/tuning.conf)\"},\"user\":{\"type\":\"boolean\",\"description\":\"read the user's file (default true); false shows the mod layer alone\"}},\"additionalProperties\":false}",
        run: cmd_config_list,
    },
    CommandSpec {
        id: "config.reference",
        summary: "The generated reference of every tuning key (docs/CONFIG-REFERENCE.md): returned as markdown, or written under the run directory with out.",
        params: "{\"type\":\"object\",\"properties\":{\"out\":{\"type\":\"string\",\"description\":\"a relative path under the run directory\"},\"run_dir\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_config_reference,
    },
    CommandSpec {
        id: "mods.list",
        summary: "Discover the mods an installation declares and build the mount list in the recorded order.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"mod_paths\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"base_tree\":{\"type\":\"boolean\"},\"loose_trees\":{\"type\":\"boolean\"},\"hash_base\":{\"type\":\"boolean\"},\"measure_base\":{\"type\":\"boolean\",\"description\":\"stat every file under the install root for the base tree's size (12 s and 23 thousand files on the retail install); off by default, which reports it as null\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_mods_list,
    },
    CommandSpec {
        id: "mods.mount",
        summary: "Mount the plan through the VFS and report contributions, shadowing and a probe read.",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"mod_paths\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"order\":{\"type\":\"string\",\"enum\":[\"recorded\",\"inverted\"]},\"base_tree\":{\"type\":\"boolean\"},\"loose_trees\":{\"type\":\"boolean\"},\"probe\":{\"type\":\"string\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_mods_mount,
    },
    CommandSpec {
        id: "mods.inspect",
        summary: "Measure a mod's contribution to the merged database (T16.2) and the merged scripts (T16.3).",
        params: "{\"type\":\"object\",\"properties\":{\"install\":{\"type\":\"string\"},\"mod_paths\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"base\":{\"type\":\"string\"},\"database\":{\"type\":\"string\"},\"scripts\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"reads\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"mod_scripts\":{\"type\":\"boolean\"},\"order\":{\"type\":\"string\",\"enum\":[\"recorded\",\"inverted\"]},\"base_tree\":{\"type\":\"boolean\"},\"loose_trees\":{\"type\":\"boolean\"},\"require\":{\"type\":\"boolean\"},\"out\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_mods_inspect,
    },
    // ASSETS-04-PACK: the curated game folder as one archive (the owner's round-44 suggestion),
    // and the measurement that decides whether it pays.
    CommandSpec {
        id: "pack.build",
        summary: "Pack the curated game folder (textures, textures_hd/*.ktx2, models_hd, faces; .png only with include_png) into <gamedata>/openforce.ofpak: sorted index, per-entry crc32, zstd level 3 where it pays and stored for already-compressed data. With install true the install's loose trees (mesh, script, object, skinning, animation, figure_template, data) are packed as install/...; the install is only read. Writes a temporary file and renames it. gamedata defaults to OPENFORCE_GAMEDATA, then %LOCALAPPDATA%/OpenForce/gamedata.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"include_png\":{\"type\":\"boolean\"},\"install\":{\"type\":\"boolean\"},\"install_root\":{\"type\":\"string\"},\"install_trees\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}},\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_build,
    },
    CommandSpec {
        id: "pack.measure",
        summary: "Measure the curated game folder and its archive on this machine: file counts and sizes per family, then every textures_hd .ktx2 read twice from the loose folder and twice from the archive, split into open, read and decode (decode false skips the KTX2 parse). The numbers docs/spec/ASSETS-04-PACK.md records.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"archive\":{\"type\":\"string\"},\"decode\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_measure,
    },
    CommandSpec {
        id: "pack.folder",
        summary: "Pack one game folder into a single .ofpak as <as>/<file> entries, with the folder's record (manifest.json) inside: stored for formats that are already compressed, zstd level 3 for the rest, every entry verified before the temporary file is renamed over out. The folder-pack form (textures_hd.ofpak or a ready-made pack), unlike pack.build's whole-folder openforce.ofpak. .png working files, *.tmp and *.log stay out unless include_png.",
        params: "{\"type\":\"object\",\"properties\":{\"folder\":{\"type\":\"string\"},\"as\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"include_png\":{\"type\":\"boolean\"}},\"required\":[\"folder\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_folder,
    },
    CommandSpec {
        id: "pack.patch",
        summary: "Change one .ofpak without unpacking it (ASSETS-04-PACK-12): drop the entries in remove and write the entries in replace from files (each {\"name\",\"file\"}; a name the archive already holds is replaced, one it does not is added), copying every other payload by its byte range. replace_dir writes every file of a folder as <prefix><file name>; with prune it also drops the archive's entries under the prefix that end in prune_suffix and that the folder no longer holds, for a whole family of entries without listing each. The result is verified entry by entry (size and crc32) and a temporary beside the target is renamed over it only then, so a stop or a failure leaves the pack as it was; out writes a patched copy instead of changing the pack, allow_missing reports an absent removal instead of refusing it.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"remove\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"replace\":{\"type\":\"array\",\"items\":{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\"},\"file\":{\"type\":\"string\"}},\"required\":[\"name\",\"file\"],\"additionalProperties\":false}},\"replace_dir\":{\"type\":\"object\",\"properties\":{\"prefix\":{\"type\":\"string\"},\"folder\":{\"type\":\"string\"},\"prune\":{\"type\":\"boolean\"},\"prune_suffix\":{\"type\":\"string\"}},\"required\":[\"prefix\",\"folder\"],\"additionalProperties\":false},\"out\":{\"type\":\"string\"},\"allow_missing\":{\"type\":\"boolean\"}},\"required\":[\"pack\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_patch,
    },
    CommandSpec {
        id: "pack.list",
        summary: "List an .ofpak: every entry with its compression (stored or zstd), original and stored sizes and crc32, the totals, the file's size and whether a ZIP reader finds a central directory at its end (docs/FORMATS.md §7A). prefix keeps only the entries under it. The browsing half of pack.patch's family.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"prefix\":{\"type\":\"string\"}},\"required\":[\"pack\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_list,
    },
    CommandSpec {
        id: "pack.verify",
        summary: "Verify an .ofpak end to end: every entry read back through its crc32, and (zip_readable in the report; require_zip true refuses a pack with no ZIP directory) the ZIP central directory a ZIP reader finds at the file's end checked against the OFPACK index, with one zstd member read through the ZIP reader. A legacy pack with no ZIP side verifies as an OFPACK and reports zip_readable false.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"require_zip\":{\"type\":\"boolean\"}},\"required\":[\"pack\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_verify,
    },
    CommandSpec {
        id: "pack.extract",
        summary: "Extract entries of an .ofpak under out, keeping their archive names as paths (all entries, or the ones named in entries). Every entry is verified against its crc32 as it is read; destinations are all checked before the first file is written, and an existing file is refused unless overwrite is true.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"entries\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"overwrite\":{\"type\":\"boolean\"}},\"required\":[\"pack\",\"out\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_extract,
    },
    CommandSpec {
        id: "pack.add",
        summary: "Add or replace entries of an .ofpak from files (files: {name, file} objects): the add-or-replace half of pack.patch on its own. Kept payloads are copied by byte range, the result verified entry by entry and a temporary beside the target renamed over it only then; out writes a patched copy instead of changing the pack.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"files\":{\"type\":\"array\",\"items\":{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\"},\"file\":{\"type\":\"string\"}},\"required\":[\"name\",\"file\"],\"additionalProperties\":false}},\"out\":{\"type\":\"string\"}},\"required\":[\"pack\",\"files\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_add,
    },
    CommandSpec {
        id: "pack.remove",
        summary: "Remove entries from an .ofpak (remove: the entry names): the remove half of pack.patch on its own. The result is verified entry by entry and a temporary beside the target is renamed over it only then; out writes a patched copy instead of changing the pack, allow_missing reports an absent name in missing instead of refusing it.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"remove\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"out\":{\"type\":\"string\"},\"allow_missing\":{\"type\":\"boolean\"}},\"required\":[\"pack\",\"remove\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_remove,
    },
    CommandSpec {
        id: "pack.export-zip",
        summary: "Write a plain ZIP of an .ofpak's entries to out for readers that know neither OFPACK nor zstd-in-ZIP: stored entries as stored, zstd entries inflated and deflated, every entry verified as it is read. Written to a temporary beside out and renamed over it. A conversion of convenience for a current pack (7-Zip opens those as they are); the way in for a legacy pack with no ZIP side.",
        params: "{\"type\":\"object\",\"properties\":{\"pack\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"}},\"required\":[\"pack\",\"out\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_export_zip,
    },
    CommandSpec {
        id: "pack.from-zip",
        summary: "Pack an ordinary ZIP (stored, deflate or zstd members) as an .ofpak at out, optionally under prefix: the import half of export-zip, for a mod pack that arrives as a .zip. The archive is written by the in-memory packer (a mod-sized archive), to a temporary beside out renamed over it.",
        params: "{\"type\":\"object\",\"properties\":{\"zip\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"prefix\":{\"type\":\"string\"}},\"required\":[\"zip\",\"out\"],\"additionalProperties\":false}",
        run: crate::pack::cmd_pack_from_zip,
    },
    CommandSpec {
        id: "pack.hrt",
        summary: "One textures_hd.ofpak from a ready-made texture set (HRT) and an existing HD pack for what the set lacks: set (folder, .zip, .7z or Workshop .pak) and/or overlays (packs already made from the set, copied as they are; their outdated outputs are made again from set), base (the HD pack that fills the gaps, may be out), out. Own pictures no reader asks the HD tier for and UI sheets the HUD refuses are left out. Resumable through work (default <out>.work), every entry verified before the temporary file is renamed over out. plan decides and measures, writes <work>/plan.json and no pack. assets.convert's alpha rules apply.",
        params: "{\"type\":\"object\",\"properties\":{\"set\":{\"type\":\"string\"},\"overlays\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"base\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"work\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"threads\":{\"type\":\"integer\",\"minimum\":1},\"plan\":{\"type\":\"boolean\"}},\"required\":[\"out\"],\"additionalProperties\":false}",
        run: crate::hdcombine::cmd_pack_hrt,
    },
    // ASSETS-02-CURATED: the one-time texture conversion into the curated game folder.
    CommandSpec {
        id: "assets.convert",
        summary: "Convert every texture of the install into <gamedata>/textures/<stem>.ktx2 (BC7 colour, full mips with the renderer's cut-out bleed baked in, zstd; grey and normal maps also get a BC4/BC5 sidecar) and every textures_hd/*.png into textures_hd/*.ktx2. Resumable and incremental through textures/manifest.json; prints progress to stderr. gamedata defaults to OPENFORCE_GAMEDATA, then %LOCALAPPDATA%/OpenForce/gamedata.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"install_textures\":{\"type\":\"boolean\"},\"hd\":{\"type\":\"boolean\"},\"sidecars\":{\"type\":\"boolean\"},\"all\":{\"type\":\"boolean\"},\"alpha_only\":{\"type\":\"boolean\"},\"force\":{\"type\":\"boolean\"},\"filter\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\",\"minimum\":0},\"threads\":{\"type\":\"integer\",\"minimum\":1},\"hd_upscale\":{\"type\":\"integer\",\"enum\":[0,2,4,8]},\"hd_downscale\":{\"type\":\"integer\",\"enum\":[1,2]},\"hd_detail\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":100},\"hd_blend\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":100},\"hd_cache\":{\"type\":\"string\"},\"pack_source\":{\"type\":\"string\"},\"dry\":{\"type\":\"boolean\"},\"allow_cpu_upscale\":{\"type\":\"boolean\"},\"strict_upscale\":{\"type\":\"boolean\"},\"normal_maps\":{\"type\":\"boolean\"},\"trusted\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}},\"additionalProperties\":false}",
        run: cmd_assets_convert,
    },
    // ASSETS-02-CR4 / ASSETS-04-PACK-8: the HD pack's per-output record and its repair.
    CommandSpec {
        id: "assets.repair",
        summary: "Re-make selected HD outputs from the shipped textures and rewrite textures_hd.ofpak with the record: rule cut-out-mask flags the copies that draw texels their shipped cut-out leaves empty, rule grounds flags the grounds upscaled from the far chart's thumbnail while the install ships the ground's own .dds (ASSETS-02-7 - about 240 files, the rest of the set kept), list names outputs. Real-ESRGAN is used when configured; the CPU only with allow_cpu_upscale (a visible warning), and strict_upscale turns a CPU run or a per-texture GPU refusal into a failure. No PNG sources are needed.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"rule\":{\"enum\":[\"cut-out-mask\",\"mask\",\"grounds\"]},\"list\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"upscale\":{\"type\":\"integer\",\"enum\":[2,4,8]},\"limit\":{\"type\":\"integer\",\"minimum\":0},\"dry\":{\"type\":\"boolean\"},\"repack\":{\"type\":\"boolean\"},\"allow_cpu_upscale\":{\"type\":\"boolean\"},\"strict_upscale\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: cmd_assets_repair,
    },
    CommandSpec {
        id: "assets.audio",
        summary: "Convert the install's MP3 sounds to Ogg Opus in <gamedata>/audio/sound/...: music tracks (the files SndTracks.lua names) at 320 kbps but never above the source's bitrate, every other mono MP3 at 32 kbps, 48 kHz; stereo non-music MP3s and WAVs stay. A .flac/.wav beside the install's sound path is encoded instead of the MP3 (music at 320 kbps). Incremental through audio/manifest.json (source hash + converter version); stale outputs are removed. The game plays the .opus when present, else the MP3. dry reports exactly what a real run would write (it plans every source, it encodes none) and writes nothing, record included.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"filter\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\",\"minimum\":0},\"all\":{\"type\":\"boolean\"},\"force\":{\"type\":\"boolean\"},\"opus_complexity\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":10},\"dry\":{\"type\":\"boolean\"},\"trusted\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}},\"additionalProperties\":false}",
        run: crate::audio_convert::cmd_assets_audio,
    },
    // FACE-01: facial animation data. `face.lipsync` analyses one speech clip (file, virtual
    // path or tag) into a lipsync track plus its timeline picture under the run directory;
    // `face.convert` fills `<gamedata>/faces` (tracks of every speech clip, rigs of every figure
    // mesh with a findable face), resumable through `faces/manifest.json`.
    CommandSpec {
        id: "lua.migrate",
        summary: "Rewrite Lua 4.0 sources (custom maps, campaigns, SFSF-style mods) as Lua 5.5 source with the --!lua55 marker: %name upvalues, the table for-loop, the implicit arg table and 4.0 and/or precedence are made explicit (LUA-55). input is a .lua file or a folder, output the file or folder to write.",
        params: "{\"type\":\"object\",\"properties\":{\"input\":{\"type\":\"string\"},\"output\":{\"type\":\"string\"},\"freeze_globals\":{\"type\":\"boolean\"}},\"required\":[\"input\",\"output\"],\"additionalProperties\":false}",
        run: cmd_lua_migrate,
    },
    CommandSpec {
        id: "lua.decompile",
        summary: "Decompile compiled Lua 4.0 bytecode to Lua 5.5 source with the --!lua55 marker (LUA-55 section 9). input is a compiled .lua/.luac chunk or a folder; output is the .lua file or folder to write.",
        params: "{\"type\":\"object\",\"properties\":{\"input\":{\"type\":\"string\"},\"output\":{\"type\":\"string\"}},\"required\":[\"input\",\"output\"],\"additionalProperties\":false}",
        run: cmd_lua_decompile,
    },
    CommandSpec {
        id: "face.lipsync",
        summary: "Analyse one speech clip into a lipsync track (.lip: jaw, lip and emphasis channels at 50 Hz plus viseme segments) and its viseme timeline picture, both written under the run directory. clip is a file, a virtual path (sound/speech/...) or a tag looked up in bank npc|male|female.",
        params: "{\"type\":\"object\",\"properties\":{\"clip\":{\"type\":\"string\"},\"bank\":{\"type\":\"string\",\"enum\":[\"npc\",\"male\",\"female\"]},\"install\":{\"type\":\"string\"},\"plot\":{\"type\":\"boolean\"},\"caption\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"clip\"],\"additionalProperties\":false}",
        run: cmd_face_lipsync,
    },
    CommandSpec {
        id: "face.convert",
        summary: "Convert the install's speech clips into <gamedata>/faces/lipsync/<bank>/<tag>.lip and its figure meshes into <gamedata>/faces/rigs/<stem>.facerig; entries whose source hash and tool version are unchanged are skipped (faces/manifest.json). gamedata defaults to OPENFORCE_GAMEDATA, then %LOCALAPPDATA%/OpenForce/gamedata.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"lipsync\":{\"type\":\"boolean\"},\"rigs\":{\"type\":\"boolean\"},\"filter\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\",\"minimum\":0},\"threads\":{\"type\":\"integer\",\"minimum\":1}},\"additionalProperties\":false}",
        run: cmd_face_convert,
    },
    CommandSpec {
        id: "face.insert",
        summary: "FACE-02-17: fit the template face insert to figure meshes (speakers: the 174 speaking meshes, default; else every figure mesh) and write the packed head asset <gamedata>/faces/heads/<stem>.glb; a head that fails the quality gate is recorded with its reasons in faces/manifest.json and not written; heads whose sources (mesh, HD mesh, texture, rig, overrides, template) and tool version are unchanged are skipped. pictures writes read-back pictures under the run directory; full writes the unpacked version 1; cut cuts the heads that have lines out of their own model (version 3, FACE-02-72); dry only counts what would be written.",
        params: "{\"type\":\"object\",\"properties\":{\"gamedata\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"speakers\":{\"type\":\"boolean\"},\"filter\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\",\"minimum\":0},\"threads\":{\"type\":\"integer\",\"minimum\":1},\"budget_seconds\":{\"type\":\"integer\",\"minimum\":1},\"pictures\":{\"type\":\"boolean\"},\"keep_failed\":{\"type\":\"boolean\"},\"full\":{\"type\":\"boolean\"},\"cut\":{\"type\":\"boolean\"},\"dry\":{\"type\":\"boolean\"},\"ict\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: cmd_face_insert,
    },
    CommandSpec {
        id: "face.template_pack",
        summary: "Pack the face template the fitter reads (generic_neutral_mesh.obj, the 100 identity and 53 expression OBJ files, vertex_indices.json: ~385 MB of the 398 MB ICT-FaceKit FaceXModel folder) with the MIT LICENSE and CREDITS.md into one ict-facekit.ofpak (release time; ships beside openforce-setup). ict is the FaceXModel folder (default: ICT_FACEKIT, then the development checkout), out (required) the file to write. The pack is read back byte for byte before it replaces the file.",
        params: "{\"type\":\"object\",\"properties\":{\"ict\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"}},\"required\":[\"out\"],\"additionalProperties\":false}",
        run: cmd_face_template_pack,
    },
    // WP-12's playback front (the audio half of T12.x, D19: sound must correctly play).
    // `audio.play` feeds the machine's device (or a memory sink with `device: false`, which is
    // the headless path) and skips loudly with a reason when no device exists; `audio.capture`
    // renders the same decode to a WAV under the run directory with a metadata sidecar — the
    // audible, verifiable evidence a review sheet reads (`docs/PARITY.md` §5).
    CommandSpec {
        id: "audio.play",
        summary: "Decode a cue and hand it to the output device; skips loudly (with the reason) when no device exists. cue_kind resolves the cue through the game's own naming rule (mod-aware mount) instead of a file path.",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\"},\"cue_kind\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"device\":{\"type\":\"boolean\"},\"position\":{\"type\":\"object\"},\"entity\":{\"type\":\"integer\",\"minimum\":0},\"listener\":{\"type\":\"object\"},\"ref_distance\":{\"type\":\"number\"},\"max_distance\":{\"type\":\"number\"}},\"required\":[\"cue\"],\"additionalProperties\":false}",
        run: cmd_audio_play,
    },
    CommandSpec {
        id: "audio.capture",
        summary: "Render a cue's playback to a WAV under the run directory, with a metadata sidecar; works with no device. cue_kind resolves the cue through the game's own naming rule (mod-aware mount) instead of a file path.",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\"},\"cue_kind\":{\"type\":\"string\"},\"corpus\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"metadata\":{\"type\":\"string\"},\"sample_rate\":{\"type\":\"integer\",\"minimum\":1},\"channels\":{\"type\":\"integer\",\"minimum\":1},\"position\":{\"type\":\"object\"},\"entity\":{\"type\":\"integer\",\"minimum\":0},\"listener\":{\"type\":\"object\"},\"ref_distance\":{\"type\":\"number\"},\"max_distance\":{\"type\":\"number\"}},\"required\":[\"cue\"],\"additionalProperties\":false}",
        run: cmd_audio_capture,
    },
    // D7/D21a — the sanctioned conversion path. One cutscene per call; the report carries the
    // container's numbers and the produced file's so a caller can see them agree.
    CommandSpec {
        id: "video.transcode",
        summary: "Transcode one Bink cutscene to MP4 (H.264 High + Opus) under the run directory with ffmpeg, then refuse by name unless the produced duration, picture size and audio presence equal the container's - and, for a shipped cutscene, the documented row.",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\",\"description\":\"a cutscene name (credits, extro, extro2, extro3, intro, intro2, intro3) or a path to a .bik\"},\"out_dir\":{\"type\":\"string\",\"description\":\"directory for the .mp4, relative to the run directory\"},\"run_dir\":{\"type\":\"string\",\"description\":\"the run directory this command writes under\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root; read-only, defaults to SPELLFORCE_INSTALL\"},\"ffmpeg\":{\"type\":\"string\",\"description\":\"the ffmpeg executable; defaults to SPELLFORCE_FFMPEG, then PATH\"},\"timeout_seconds\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"bound on one ffmpeg run; 1800 by default\"}},\"required\":[\"cue\",\"out_dir\"],\"additionalProperties\":false}",
        run: cmd_video_transcode,
    },
    // D22 / the owner's 11-08 ruling - the engine-side pair. `video.extract` writes a low-overhead
    // OBU AV1 stream + Ogg Opus, the form `rav1d` and sf-audio read without a demuxer; an older
    // install's Annex-B H.264 + ADTS AAC pair is still read.
    CommandSpec {
        id: "video.extract",
        summary: "Extract one Bink cutscene to the engine-side stream pair under the run directory: an H.264 Annex-B stream (<stem>.h264) and, when the container has audio, Ogg Opus (<stem>.opus), plus the <stem>.crop sidecar recording the bars the stage cropped. Refuses by name unless the access-unit count equals the container's frames and the audio decodes to the container's exact duration x rate sample window. (An install converted before the 2026-11-24 ruling holds AV1 pairs; the player still reads them, but this stage writes H.264.)",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\",\"description\":\"a cutscene name (credits, extro, extro2, extro3, intro, intro2, intro3) or a path to a .bik\"},\"out_dir\":{\"type\":\"string\",\"description\":\"directory for the pair, relative to the run directory\"},\"run_dir\":{\"type\":\"string\",\"description\":\"the run directory this command writes under\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root; read-only, defaults to SPELLFORCE_INSTALL\"},\"ffmpeg\":{\"type\":\"string\",\"description\":\"the ffmpeg executable; defaults to SPELLFORCE_FFMPEG, then PATH\"},\"timeout_seconds\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"bound on one ffmpeg run; 3600 by default\"}},\"required\":[\"cue\",\"out_dir\"],\"additionalProperties\":false}",
        run: cmd_video_extract,
    },
    CommandSpec {
        id: "video.decode",
        summary: "Decode a cutscene's H.264 Annex-B or AV1 OBU stream (chosen from the first bytes) and its Ogg Opus with sf-audio (an older install's ADTS AAC is decoded instead), and refuse by name unless the frame count and the post-crop picture size equal the .bik container's and the delivered PCM is exactly the container's duration x sample rate. Reports the per-stream determinism hash chain, the first/last frame hashes and the crop the stage recorded; no device is opened.",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\",\"description\":\"the cutscene name or .bik path whose container is the expectation\"},\"video\":{\"type\":\"string\",\"description\":\"the .h264 or .av1 stream video.extract wrote\"},\"audio\":{\"type\":\"string\",\"description\":\"the .opus stream; required when the container has audio, refused when it has none\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root used to resolve a cutscene name\"}},\"required\":[\"cue\",\"video\"],\"additionalProperties\":false}",
        run: cmd_video_decode,
    },
    CommandSpec {
        id: "video.play",
        summary: "Decode and verify a cutscene, then pace the frames at the stream's cadence and play the audio through the same device layer audio.play uses. With present=true the frames are also drawn: a window opens, every decoded frame is uploaded as a texture and presented at the cadence, the audio waits for the first picture, and the report carries what was presented, the wall time, the drift against the cadence (a drift beyond the tolerance is a refusal) and the capture that proves a frame was drawn.",
        params: "{\"type\":\"object\",\"properties\":{\"cue\":{\"type\":\"string\",\"description\":\"the cutscene name or .bik path whose container is the expectation\"},\"video\":{\"type\":\"string\",\"description\":\"the .h264 or .av1 stream video.extract wrote\"},\"audio\":{\"type\":\"string\",\"description\":\"the .opus stream; required when the container has audio\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root used to resolve a cutscene name\"},\"device\":{\"type\":\"boolean\",\"description\":\"play through the machine's output device (default true); false renders into a memory sink\"},\"realtime\":{\"type\":\"boolean\",\"description\":\"pace the frames at the stream's cadence (default true); false decodes without waiting\"},\"present\":{\"type\":\"boolean\",\"description\":\"draw the frames in a window at the stream's cadence (default false); needs the main thread and realtime\"},\"capture_frame\":{\"type\":\"integer\",\"minimum\":0,\"description\":\"the frame to capture as the proof of the drawing (default: the middle of the stream)\"},\"run_dir\":{\"type\":\"string\",\"description\":\"the run directory this command writes under\"}},\"required\":[\"cue\",\"video\"],\"additionalProperties\":false}",
        run: cmd_video_play,
    },
    // Wave AL-11 measured what starts a cutscene: the engine's campaign slot index, and two plain
    // file names (`credits`, `prelude`). `video.play` names a file; this names the **trigger**,
    // so the app can ask for a cutscene the way the game does. It is a sibling and not a
    // parameter of `video.play` because the two names are exclusive (`cue` xor `trigger`), which
    // this registry's validator cannot express: `video.play` keeps `cue` required, so a trigger
    // there could only corroborate, never name.
    CommandSpec {
        id: "video.cue",
        summary: "Play the cutscene the game's own trigger names: a 0-based campaign slot plus intro or outro, or credits, resolved through sf_script::cutscene_cue, then run the video.play path. Refuses an unknown trigger and an out-of-range slot by name, refuses the prelude because v1.66 ships no prelude.bik, and reports which trigger produced which file (with the campaign folder the same slot index selects).",
        params: "{\"type\":\"object\",\"properties\":{\"trigger\":{\"type\":\"string\",\"enum\":[\"campaign:0:intro\",\"campaign:0:outro\",\"campaign:1:intro\",\"campaign:1:outro\",\"campaign:2:intro\",\"campaign:2:outro\",\"credits\",\"prelude\"],\"description\":\"the game's own trigger: a 0-based campaign slot plus intro or outro, or credits - the eight triggers of the shipped engine. The prelude is listed because the engine has the slot; it is refused by name because no prelude.bik ships. There is no cue parameter here: the trigger is the name\"},\"video\":{\"type\":\"string\",\"description\":\"the .h264 or .av1 stream video.extract wrote for the file this trigger names\"},\"audio\":{\"type\":\"string\",\"description\":\"the .opus stream; required when the container has audio, refused when it has none (credits is silent)\"},\"install\":{\"type\":\"string\",\"description\":\"the installation root the trigger is resolved against; read-only\"},\"device\":{\"type\":\"boolean\",\"description\":\"play through the machine's output device (default true); false renders into a memory sink\"},\"realtime\":{\"type\":\"boolean\",\"description\":\"pace the frames at the stream's cadence (default true); false decodes without waiting\"},\"present\":{\"type\":\"boolean\",\"description\":\"draw the frames in a window at the stream's cadence (default false); needs the main thread and realtime\"},\"capture_frame\":{\"type\":\"integer\",\"minimum\":0,\"description\":\"the frame to capture as the proof of the drawing (default: the middle of the stream)\"},\"run_dir\":{\"type\":\"string\",\"description\":\"the run directory this command writes under\"}},\"required\":[\"trigger\",\"video\"],\"additionalProperties\":false}",
        run: cmd_video_cue,
    },
    // MODREPO (docs/spec/MOD-REPO.md): the mod repository's authoring, browsing and
    // maintenance commands. The handlers live in crate::mods_repo (sf-modrepo, layer 7).
    CommandSpec {
        id: "mods.repo.keygen",
        summary: "Generate a throwaway Ed25519 minisign key pair for a mod repository (author, index or root): the public box and the optionally password-encrypted secret box under the run directory.",
        params: "{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\",\"description\":\"file name prefix (default modrepo)\"},\"password\":{\"type\":\"string\",\"description\":\"encrypt the secret key with it\"},\"run_dir\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_keygen,
    },
    CommandSpec {
        id: "mods.repo.sign",
        summary: "Sign one file with a secret minisign key and append the signature box to its .minisig (or out): several holders can sign one root in turn.",
        params: "{\"type\":\"object\",\"properties\":{\"file\":{\"type\":\"string\"},\"key\":{\"type\":\"string\",\"description\":\"the secret key box\"},\"password\":{\"type\":\"string\"},\"out\":{\"type\":\"string\",\"description\":\"the signature file (default <file>.minisig)\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"file\",\"key\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_sign,
    },
    CommandSpec {
        id: "mods.repo.verify",
        summary: "Verify a file against a minisign .minisig with a public key (bare base64, key, or the .pub box at public), reporting the key id.",
        params: "{\"type\":\"object\",\"properties\":{\"file\":{\"type\":\"string\"},\"sig\":{\"type\":\"string\"},\"key\":{\"type\":\"string\"},\"public\":{\"type\":\"string\"}},\"required\":[\"file\",\"sig\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_verify,
    },
    CommandSpec {
        id: "mods.repo.release-json",
        summary: "Turn a built .ofpak into a signed index release entry: the outer SHA-256 and mod hash from the package, the author's signature over the six-line release statement, written as JSON.",
        params: "{\"type\":\"object\",\"properties\":{\"package\":{\"type\":\"string\"},\"id\":{\"type\":\"string\"},\"version\":{\"type\":\"string\"},\"key\":{\"type\":\"string\"},\"password\":{\"type\":\"string\"},\"urls\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"requires_openforce\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"package\",\"id\",\"version\",\"key\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_release_json,
    },
    CommandSpec {
        id: "mods.repo.index-check",
        summary: "Parse an index.json under every bound of MOD-REPO and report its repository, serial, expiry, mod and release counts and the entries dropped with a note.",
        params: "{\"type\":\"object\",\"properties\":{\"index\":{\"type\":\"string\"}},\"required\":[\"index\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_index_check,
    },
    CommandSpec {
        id: "mods.repo.index-build",
        summary: "Validate an index document and write its normalised form to out (the index CI's build step).",
        params: "{\"type\":\"object\",\"properties\":{\"index\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"index\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_index_build,
    },
    CommandSpec {
        id: "mods.repo.index-sign",
        summary: "Append one index-role signature to index.json.minisig (the same signing path as mods.repo.sign).",
        params: "{\"type\":\"object\",\"properties\":{\"file\":{\"type\":\"string\"},\"key\":{\"type\":\"string\"},\"password\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"file\",\"key\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_index_sign,
    },
    CommandSpec {
        id: "mods.repo.root-new",
        summary: "Write a root.json from a root object (identity, keys, roles, thresholds, mirrors, expiry), validated by the root parser first.",
        params: "{\"type\":\"object\",\"properties\":{\"root\":{\"type\":\"object\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"root\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_root_new,
    },
    CommandSpec {
        id: "mods.repo.root-sign",
        summary: "Append one root-role signature to root.json.minisig (the same signing path as mods.repo.sign).",
        params: "{\"type\":\"object\",\"properties\":{\"file\":{\"type\":\"string\"},\"key\":{\"type\":\"string\"},\"password\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"file\",\"key\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_root_sign,
    },
    CommandSpec {
        id: "mods.repo.root-verify",
        summary: "Verify a stored repository folder: the pinned root's own signatures, the latest root of its chain, and the stored index's signature under that root's index role.",
        params: "{\"type\":\"object\",\"properties\":{\"dir\":{\"type\":\"string\"},\"repo\":{\"type\":\"string\"}},\"required\":[\"dir\",\"repo\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_root_verify,
    },
    CommandSpec {
        id: "mods.repo.repo-add",
        summary: "Add a repository by URL: fetch its root and signature, verify the root against itself and the pinned fingerprint, and record it in the trust store.",
        params: "{\"type\":\"object\",\"properties\":{\"url\":{\"type\":\"string\"},\"fingerprint\":{\"type\":\"string\",\"description\":\"the fingerprint the player saw; default: the served root's own\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"loopback\":{\"type\":\"boolean\",\"description\":\"tests only: allow a loopback http mirror\"}},\"required\":[\"url\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_repo_add,
    },
    CommandSpec {
        id: "mods.repo.repo-remove",
        summary: "Remove a repository from the trust store.",
        params: "{\"type\":\"object\",\"properties\":{\"repo\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"repo\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_repo_remove,
    },
    CommandSpec {
        id: "mods.repo.repo-list",
        summary: "List every repository in the trust store with its URL, pin, serials, last refresh and the number of mods in its cached index.",
        params: "{\"type\":\"object\",\"properties\":{\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_repo_list,
    },
    CommandSpec {
        id: "mods.repo.refresh",
        summary: "Refresh one repository (or every enabled one): walk the root chain, verify the index and revoked documents, check serials, and store the generation atomically. A failing repository is named and the others are unaffected.",
        params: "{\"type\":\"object\",\"properties\":{\"repo\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"loopback\":{\"type\":\"boolean\",\"description\":\"tests only: allow a loopback http mirror\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_refresh,
    },
    CommandSpec {
        id: "mods.repo.search",
        summary: "Search the stored verified indexes by text, kind and tag; no network is contacted.",
        params: "{\"type\":\"object\",\"properties\":{\"query\":{\"type\":\"string\"},\"kind\":{\"type\":\"string\"},\"tag\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\",\"minimum\":1},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_search,
    },
    CommandSpec {
        id: "mods.repo.install",
        summary: "Install or update the named mods from the verified indexes: resolve dependencies, check the author signature and pin, download and verify every package, classify hot or restart, then apply the transaction (or prepare it when the game runs and the change is not hot).",
        params: "{\"type\":\"object\",\"properties\":{\"ids\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"author_key\":{\"type\":\"string\",\"description\":\"the author's public key (bare base64) for a first install\"},\"accept_key\":{\"type\":\"boolean\",\"description\":\"confirm pinning that key\"},\"game_running\":{\"type\":\"boolean\"},\"lan\":{\"type\":\"boolean\"},\"loopback\":{\"type\":\"boolean\"}},\"required\":[\"ids\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_install,
    },
    CommandSpec {
        id: "mods.repo.update",
        summary: "Update every installed mod that is not pinned and has a release in the verified indexes (the mods.repo.install path).",
        params: "{\"type\":\"object\",\"properties\":{\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"author_key\":{\"type\":\"string\"},\"accept_key\":{\"type\":\"boolean\"},\"game_running\":{\"type\":\"boolean\"},\"lan\":{\"type\":\"boolean\"},\"loopback\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_update,
    },
    CommandSpec {
        id: "mods.repo.remove",
        summary: "Remove the named mods: their packages move to their rollback slots in one transaction.",
        params: "{\"type\":\"object\",\"properties\":{\"ids\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"ids\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_remove,
    },
    CommandSpec {
        id: "mods.repo.rollback",
        summary: "Restore one mod's previous version from its rollback slot after re-verifying its SHA-256.",
        params: "{\"type\":\"object\",\"properties\":{\"id\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"id\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_rollback,
    },
    CommandSpec {
        id: "mods.repo.pin",
        summary: "Pin or unpin one mod: a pinned mod gets no update offers.",
        params: "{\"type\":\"object\",\"properties\":{\"id\":{\"type\":\"string\"},\"pinned\":{\"type\":\"boolean\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"id\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_pin,
    },
    CommandSpec {
        id: "mods.repo.recover",
        summary: "Undo an interrupted transaction from its journal (file operations only).",
        params: "{\"type\":\"object\",\"properties\":{\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_recover,
    },
    CommandSpec {
        id: "mods.repo.handover-show",
        summary: "Read the LAN handover list the game wrote and report the diff against the local mods, the stale checks and the exact plan (nothing changes).",
        params: "{\"type\":\"object\",\"properties\":{\"handover\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_handover_show,
    },
    CommandSpec {
        id: "mods.repo.handover-apply",
        summary: "Save the restore point, apply the exact handover plan (downloads from verified repositories only), delete the handover and report the --join-lan relaunch command.",
        params: "{\"type\":\"object\",\"properties\":{\"handover\":{\"type\":\"string\"},\"fix_what_can\":{\"type\":\"boolean\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"},\"loopback\":{\"type\":\"boolean\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_handover_apply,
    },
    CommandSpec {
        id: "mods.repo.gc",
        summary: "Collect the download cache under its budget: unreferenced blobs least-recently-used first, parts older than 14 days.",
        params: "{\"type\":\"object\",\"properties\":{\"budget\":{\"type\":\"integer\",\"minimum\":1},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_gc,
    },
    CommandSpec {
        id: "mods.repo.bundle-export",
        summary: "Copy the named mods' cached packages and their index entries into a folder (offline LAN parties).",
        params: "{\"type\":\"object\",\"properties\":{\"ids\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"out\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"out\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_bundle_export,
    },
    CommandSpec {
        id: "mods.repo.bundle-import",
        summary: "Re-verify a bundle's packages by SHA-256 into the cache and parse its index entries.",
        params: "{\"type\":\"object\",\"properties\":{\"in\":{\"type\":\"string\"},\"mount\":{\"type\":\"string\"},\"install\":{\"type\":\"string\"}},\"required\":[\"in\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_bundle_import,
    },
    CommandSpec {
        id: "mods.repo.originals-hashlist",
        summary: "The SHA-256 list of a folder of original game files (hashes only), for the index CI's originals check.",
        params: "{\"type\":\"object\",\"properties\":{\"dir\":{\"type\":\"string\"},\"out\":{\"type\":\"string\"},\"run_dir\":{\"type\":\"string\"}},\"required\":[\"dir\"],\"additionalProperties\":false}",
        run: crate::mods_repo::cmd_originals_hashlist,
    },
];

pub fn by_id(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod schema_tests {
    use super::*;

    fn ctx() -> Context {
        Context::new(std::env::temp_dir())
    }

    /// A parameter the command does not publish is a typo, and a typo must be refused — not
    /// silently ignored while the command runs with defaults. This is the check the first
    /// version of `validate_params` got backwards (it tested `additionalProperties` as if
    /// `true` meant closed), and a manual probe, not a test, is what caught it.
    #[test]
    fn an_unknown_parameter_is_refused() {
        let err = dispatch(
            &ctx(),
            "echo",
            &serde_json::json!({"value": "x", "bogus": 1}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("unknown parameter 'bogus'"), "{err}");
        assert!(err.contains("accepts: value"), "{err}");
    }

    /// The same typo on the game vocabulary: `map_id` is not `map`, and the difference must
    /// not be a silently defaulted world.
    #[test]
    fn a_misspelled_game_parameter_is_refused() {
        let err = dispatch(
            &ctx(),
            "game.world.create",
            &serde_json::json!({"size": 8, "map_id": "skirmish_probe"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("unknown parameter 'map_id'"), "{err}");
        assert!(err.contains("map"), "{err}");
    }

    #[test]
    fn a_missing_required_parameter_is_refused() {
        let err = dispatch(&ctx(), "command.help", &serde_json::json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("missing required parameter 'id'"), "{err}");
    }

    /// The positive control: the documented shapes still run.
    #[test]
    fn the_documented_parameters_are_accepted() {
        assert!(dispatch(&ctx(), "tool.version", &serde_json::json!({})).is_ok());
        assert!(dispatch(&ctx(), "echo", &serde_json::json!({"value": "ok"})).is_ok());
        assert!(dispatch(&ctx(), "command.help", &serde_json::json!({"id": "echo"})).is_ok());
    }

    /// Every registry entry's schema must be readable JSON, and no command may publish a
    /// parameter it does not name in `properties` — the CLI builds params from the same names.
    #[test]
    fn every_schema_is_readable_and_closed() {
        for spec in COMMANDS {
            let schema: Value = serde_json::from_str(spec.params)
                .unwrap_or_else(|e| panic!("{}: unreadable schema: {e}", spec.id));
            assert_eq!(
                schema.get("type").and_then(|t| t.as_str()),
                Some("object"),
                "{}: schema is not an object type",
                spec.id
            );
            assert_eq!(
                schema.get("additionalProperties").and_then(|a| a.as_bool()),
                Some(false),
                "{}: schema is not closed",
                spec.id
            );
        }
    }

    /// A parameterless probe is a reach, not a job: every command in the registry is classified
    /// in [`crate::probe`], so a new command cannot join the table without saying how it answers
    /// `{}` (`apps/sfkit/tests/fronts.rs` holds each front to it, with a time budget).
    #[test]
    fn every_command_says_how_it_answers_a_parameterless_probe() {
        let unclassified = crate::probe::unclassified();
        assert!(
            unclassified.is_empty(),
            "unclassified parameterless probes: {unclassified:?} (add them to src/probe.rs)"
        );
    }

    /// The game commands are the whole world vocabulary now: a world is made, a figure is put
    /// on it, ordered to walk and stepped, all through the registry.
    #[test]
    fn a_game_session_runs_through_the_registry() {
        let ctx = Context::new(std::env::temp_dir());
        let run = |id: &str, params: Value| dispatch(&ctx, id, &params).unwrap();
        run(
            "game.world.create",
            serde_json::json!({"size": 32, "install": "no-install"}),
        );
        run(
            "game.figure.spawn",
            serde_json::json!({"index": 1, "cell": {"x": 2, "y": 2}}),
        );
        run(
            "game.order.walk",
            serde_json::json!({"index": 1, "to": {"x": 10, "y": 2}}),
        );
        let before = run("game.state", serde_json::json!({}));
        run("game.step", serde_json::json!({"ticks": 30}));
        let after = run("game.state", serde_json::json!({}));
        assert_eq!(after["tick"], 30);
        assert_ne!(before["state_hash"], after["state_hash"]);
        let figure = run("game.figure.inspect", serde_json::json!({"index": 1}));
        assert_ne!(
            figure["cell"],
            serde_json::json!({"x": 2, "y": 2}),
            "{figure}"
        );
        let listed = run("game.figure.list", serde_json::json!({}));
        assert_eq!(listed["total"], 1);
    }

    /// A cell off the grid and a figure that is not there are named refusals.
    #[test]
    fn the_game_commands_refuse_what_the_world_does_not_hold() {
        let ctx = Context::new(std::env::temp_dir());
        assert!(dispatch(&ctx, "game.step", &serde_json::json!({})).is_err());
        dispatch(
            &ctx,
            "game.world.create",
            &serde_json::json!({"size": 8, "install": "no-install"}),
        )
        .unwrap();
        let off = dispatch(
            &ctx,
            "game.figure.spawn",
            &serde_json::json!({"cell": {"x": 8, "y": 0}}),
        )
        .unwrap_err()
        .to_string();
        assert!(off.contains("outside the 8x8 grid"), "{off}");
        let none = dispatch(
            &ctx,
            "game.figure.inspect",
            &serde_json::json!({"index": 9}),
        )
        .unwrap_err()
        .to_string();
        assert!(none.contains("no live figure"), "{none}");
    }
}
