// SPDX-License-Identifier: GPL-3.0-or-later
//! `ui.run` - the game UI's first slice (WP-13): the HUD's text block and the minimap.
//!
//! Every input the drawing needs already exists, and this module is where they are joined:
//!
//! * the **face** is a shipped `font_*.tga` sheet, measured by [`sf_render::font`] (advance from
//!   the bar, line step = the lowest painted row, baseline = the bar's row in the cell);
//! * the **minimap** is the map's own `0x35` raster and its markers, read by `sf-map`
//!   (`Lightmap::markers`, `evidence/wave-an-04-mapleft.md`);
//! * the **marker labels** are `TextID`s into the game's text chunk (2016). The database is
//!   `sf-data`'s, so this layer (5) reads the names and hands them to the renderer (4), which
//!   never sees `GameData.cff`. When the database is absent the names stay `None`, the legend
//!   shows the ids, and the report says exactly which file is missing.
//!
//! The run composes `frames` frames at `fps` and writes the last one (and a sidecar carrying the
//! measured metrics, the line positions and the marker/label counts) under the **run
//! directory** (`docs/ARCHITECTURE.md` section 5). A drift beyond the tolerance is a named refusal, not a
//! warning. Menus, panels, UI localisation and interaction are **not** part of this slice, and
//! [`sf_render::NOT_IN_SLICE`] is repeated in the report and the sidecar.

use crate::commands::{default_path, env_path, run_dir_for, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_map::MapDocument;
use sf_render::hud::{
    hud_layout, refuse_drift, run_ui, FontAtlas, MarkerLabel, Minimap, Rect, UiCaptureRequest,
    UiRunRequest,
};
use sf_render::panel::{Panel, PanelRow};
use sf_render::PanelRequest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The face the HUD is drawn with when the caller names none: the shipped 10-pixel face the
/// font evidence is pinned on (`evidence/wave-y-13-fonts.md`).
const DEFAULT_FACE: &str = "font_fonttable_0512_10px_l9.tga";

/// The default cadence and run length: 18 frames at 30 fps is 0.567 s of HUD, long enough that
/// a run which does not wait for its cadence drifts far outside the tolerance.
const DEFAULT_FPS: f64 = 30.0;
const DEFAULT_FRAMES: u64 = 18;

/// `ui.run`: draw the HUD text and the minimap, then write the frame under the run directory.
pub(crate) fn cmd_ui_run(ctx: &Context, params: &Value) -> R<Value> {
    let map_path = params
        .get("map")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("ui.run needs params.map (a .map)"))?;
    let resolved =
        crate::game::resolve_map_by_name(map_path, env_path("SPELLFORCE_INSTALL").as_deref())
            .ok_or_else(|| {
                Error::new(ErrorKind::Io).context(format!(
                    "ui.run: the map '{map_path}' is neither a file nor a map name"
                ))
            })?;
    let doc = MapDocument::load(&resolved)?;
    let side = doc
        .views
        .tile_layer
        .as_ref()
        .map(|h| h.map_size)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "ui.run: '{map_path}' carries no 0x2 heightmap, so its side (the frame its 0x35 \
                 markers address) is unknown"
            ))
        })?;
    if side == 0 {
        return Err(
            Error::new(ErrorKind::Schema).context("ui.run: the map's heightmap reports side 0")
        );
    }
    let lightmap = doc.views.lightmap.as_ref().ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "ui.run: '{map_path}' carries no 0x35 lightmap, so there is no overview raster to \
             draw"
        ))
    })?;
    if lightmap.markers.is_none() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "ui.run: '{map_path}' carries a 0x35 raster whose prefix did not close under its \
             chunk version, so its markers are not available (the raster is, the markers are not)"
        )));
    }

    let labels_param = params
        .get("labels")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (labels, label_note) = resolve_labels(params, &doc, labels_param)?;
    let minimap = Minimap::from_lightmap(lightmap, side, labels)?;
    let marker_count = minimap.markers().len();
    let legend = minimap.legend();
    let side_tag = lightmap
        .markers
        .as_ref()
        .and_then(|prefix| {
            prefix
                .iter()
                .find_map(|m| (!m.variant.is_empty()).then(|| m.variant.clone()))
        })
        .unwrap_or_default();

    let face_path = face_path(params)?;
    let bytes = std::fs::read(&face_path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read face {}", face_path.display()))
            .context(e.to_string())
    })?;
    let face_name = face_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| face_path.display().to_string());
    let atlas = FontAtlas::from_tga(face_name.clone(), &bytes)?;

    let width = u32_param(params, "width", 640, 1, 4096)?;
    let height = u32_param(params, "height", 480, 1, 4096)?;
    let frames = u64_param(params, "frames", DEFAULT_FRAMES, 1, 100_000)?;
    let fps = match params.get("fps") {
        Some(value) => value
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(
                    "ui.run: params.fps must be a number in (0, 1000]; the HUD needs a cadence",
                )
            })?,
        None => DEFAULT_FPS,
    };
    let realtime = params
        .get("realtime")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    // The windowed path presents at the run's cadence, so the refusals come before the work: a
    // presentation that cannot happen must not spend a run's frames first.
    let window = params
        .get("window")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if window {
        if !realtime {
            return Err(Error::new(ErrorKind::Schema).context(
                "ui.run: params.realtime=false cannot present the HUD; the window shows the \
                 frames at the run's cadence",
            ));
        }
        if !sf_render::video::on_main_thread() {
            return Err(Error::new(ErrorKind::Unsupported).context(
                "ui.run: the windowed presentation needs the main thread (winit's event loop \
                 panics on a worker thread); call it from the CLI or another main thread",
            ));
        }
    }
    let tick = params.get("tick").and_then(Value::as_u64).unwrap_or(0);
    let build = params
        .get("build")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("sfkit {}", env!("CARGO_PKG_VERSION")));

    let map_name = Path::new(map_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| map_path.to_string());
    let hud_lines = match params.get("hud") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_string())
            .collect::<Vec<String>>(),
        Some(_) => {
            return Err(Error::new(ErrorKind::Schema)
                .context("ui.run: params.hud must be an array of strings"))
        }
        None => vec![
            "OpenForce - WP-13 HUD slice".to_string(),
            format!(
                "{map_name}  side {side}  raster {}x{}",
                lightmap.width, lightmap.height
            ),
            format!(
                "{marker_count} markers  {} distinct label{}",
                legend.len(),
                if legend.len() == 1 { "" } else { "s" }
            ),
            format!("{frames} frames at {fps} fps"),
        ],
    };
    let hud_origin = (24i32, 20i32);
    let hud = hud_layout(atlas.table(), &hud_lines, hud_origin);
    let legend_y = hud_origin
        .1
        .saturating_add(i32::try_from(hud.block_height()).unwrap_or(i32::MAX))
        .saturating_add(i32::from(hud.step).saturating_mul(2));
    let box_side = (width.min(height) / 3).clamp(96, 256);
    let minimap_rect = Rect::new(
        i32::try_from(width.saturating_sub(box_side).saturating_sub(24)).unwrap_or(0),
        i32::try_from(height.saturating_sub(box_side).saturating_sub(24)).unwrap_or(0),
        box_side,
        box_side,
    );

    let run_dir = run_dir_for(ctx, params, "ui.run")?;
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .unwrap_or("hud.png");
    let metadata_rel = params
        .get("metadata")
        .and_then(Value::as_str)
        .unwrap_or("hud.json");
    let image_path = run_dir.resolve(out)?;
    let metadata_path = run_dir.resolve(metadata_rel)?;

    // The frame is not the sim's, so the sidecar's hash is of the inputs the drawing used: the
    // map, the side, the tick and every marker cell. Two different HUDs cannot share it.
    let mut hash_input = format!("ui.run|{map_name}|{side}|{tick}|").into_bytes();
    for marker in minimap.markers() {
        hash_input.extend_from_slice(&marker.x.to_le_bytes());
        hash_input.extend_from_slice(&marker.y.to_le_bytes());
        hash_input.extend_from_slice(&marker.label_id.to_le_bytes());
    }
    let sim_hash = format!("{:016x}", sf_core::hash::fnv1a64(&hash_input));
    let legend_origin = (hud_origin.0, legend_y);

    let request = UiRunRequest {
        atlas,
        hud_lines: hud_lines.clone(),
        hud_origin,
        minimap: Some(minimap),
        minimap_rect,
        legend_origin,
        panel: None,
        width,
        height,
        fps,
        frames,
        pace: realtime,
        capture: Some(UiCaptureRequest {
            image_path: image_path.clone(),
            metadata_path: metadata_path.clone(),
        }),
        subject: map_name.clone(),
        tick,
        sim_hash,
        build: build.clone(),
        epoch: Instant::now(),
    };
    let report = if window {
        sf_render::run_ui_windowed(request)?
    } else {
        run_ui(request)?
    };
    // The drift is a refusal, not a warning - but only a run that claimed to keep the cadence
    // can be held to it; `realtime: false` says up front that it did not.
    if realtime {
        refuse_drift(&report, report.tolerance_seconds)?;
    }
    let capture = report.capture.as_ref();
    Ok(json!({
        "command": "ui.run",
        "schema": sf_render::UI_CAPTURE_SCHEMA,
        "map": {
            "path": map_path,
            "side": side,
            "raster": [lightmap.width, lightmap.height],
            "markers": marker_count,
            "groups": lightmap.markers.as_ref().map(|m| m.groups.len()).unwrap_or(0),
            "side_tag": side_tag,
        },
        "font": {
            "path": face_path.to_string_lossy(),
            "sheet": report.layout.metrics.sheet,
            "cell": report.layout.metrics.cell,
            "line_step": report.layout.metrics.line_step,
            "baseline_row": report.layout.metrics.baseline_row,
            "ink_top": report.layout.metrics.ink_top,
            "line_height": report.layout.metrics.line_height,
            "space_advance": report.layout.metrics.space_advance,
            "bar_row": report.layout.metrics.bar_row,
            "read_semantics": "measured from the shipped sheet's pixels by sf_render::font",
        },
        "hud": {
            "origin": [hud_origin.0, hud_origin.1],
            "lines": report.layout.lines,
            "step_used": report.layout.step,
            "block_height": report.layout.block_height(),
            "glyph_texels": report.glyph_texels,
        },
        "minimap": {
            "rect": [minimap_rect.x, minimap_rect.y, minimap_rect.w, minimap_rect.h],
            "report": report.minimap,
        },
        "labels": {
            "source": label_note,
            "ids": report.minimap.label_ids,
            "resolved": report.minimap.labels_resolved,
            "legend": legend,
        },
        "pacing": {
            "realtime": realtime,
            "fps": report.fps,
            "frames": report.frames_presented,
            "wall_seconds": round3(report.wall_seconds),
            "cadence_seconds": round3(report.cadence_seconds),
            "drift_seconds": round3(report.drift_seconds),
            "drift_frames": round3(report.drift_frames),
            "tolerance_seconds": round3(report.tolerance_seconds),
            "within_tolerance": report.within_tolerance,
        },
        "capture": capture.map(|c| json!({
            "image": c.image_path.to_string_lossy(),
            "metadata": c.metadata_path.to_string_lossy(),
            "resolution": c.metadata.resolution,
        })),
        "window": window,
        "presentation": serde_json::to_value(&report.presentation).unwrap_or(Value::Null),
        "not_in_slice": report.not_in_slice,
    }))
}

/// How many fields of one state-machine entry the save leaves unlabelled: the three words the
/// loader stores in its `0x50`-byte object (`evidence/wave-ao-05-states.md` §1, §9.1). They are
/// shown raw and counted; nothing here names them.
const GD_ENTRY_WORDS: usize = 3;

/// Why a state-machine row shows a raw field, worded for the sidecar.
const GD_ENTRY_WORDS_REASON: &str = "the entry's three words are unlabelled: the loader stores \
     them in a 0x50-byte object that does not round-trip field for field with the writer, so \
     their meaning is unestablished and they are shown as raw values (w <a> <b> <c>), never \
     named (evidence/wave-ao-05-states.md 9.1)";

/// `ui.panel`: one list panel built from a savegame's own rows.
///
/// The data path is named in the report: the GD state-machine table is chunk **`0x1770`**,
/// decoded by `sf_save::gdstates` through [`sf_save::SaveFile::gd_state_machines`], and the panel
/// draws each machine's **own name**, the entry id the engine keys it by, and its state and
/// transition counts. The layout is the measured one ([`sf_render::panel`]), the list paginates
/// by its own rectangle, and a page past the last is refused by name.
///
/// With `window: true` the same frame is **presented** and captured through
/// [`sf_render::run_ui_windowed`]; the capture is the presenter's own pixels and the run asserts
/// they are the composed frame's.
pub(crate) fn cmd_ui_panel(ctx: &Context, params: &Value) -> R<Value> {
    let save_path = params.get("save").and_then(Value::as_str).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context("ui.panel needs params.save (a .sav)")
    })?;
    if !Path::new(save_path).is_file() {
        return Err(Error::new(ErrorKind::Io)
            .context(format!("ui.panel: the save '{save_path}' is not a file")));
    }
    let save = sf_save::SaveFile::load(Path::new(save_path))?;
    let (chunk_id, table) = state_machine_table(&save, params)?;

    let mut unnamed = 0usize;
    let mut rows = Vec::with_capacity(table.entries.len());
    for entry in &table.entries {
        let name = entry.machine.name.text();
        if name.is_empty() {
            unnamed = unnamed.saturating_add(1);
        }
        let states = entry.machine.states.len();
        let transitions = entry
            .machine
            .states
            .iter()
            .map(|state| state.transitions.len())
            .fold(0usize, |total, count| total.saturating_add(count));
        let words = entry.words;
        rows.push(
            PanelRow::new(
                name,
                entry.id.to_string(),
                format!(
                    "{states} st  {transitions} tr  w {} {} {}",
                    words.first().copied().unwrap_or_default(),
                    words.get(1).copied().unwrap_or_default(),
                    words.get(2).copied().unwrap_or_default(),
                ),
            )
            .with_unlabelled_fields(GD_ENTRY_WORDS),
        );
    }
    let save_name = Path::new(save_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| save_path.to_string());
    let panel = Panel::new(
        format!("{save_name}  {} state machines", table.entries.len()),
        rows,
    )
    .with_unlabelled_reason(GD_ENTRY_WORDS_REASON);
    let panel_total_unlabelled = panel.unlabelled_fields();

    let face_path = face_path(params)?;
    let bytes = std::fs::read(&face_path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read face {}", face_path.display()))
            .context(e.to_string())
    })?;
    let face_name = face_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| face_path.display().to_string());
    let atlas = FontAtlas::from_tga(face_name.clone(), &bytes)?;

    let width = u32_param(params, "width", 640, 1, 4096)?;
    let height = u32_param(params, "height", 480, 1, 4096)?;
    let frames = u64_param(params, "frames", 6, 1, 100_000)?;
    let fps = match params.get("fps") {
        Some(value) => value
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(
                    "ui.panel: params.fps must be a number in (0, 1000]; the panel needs a cadence",
                )
            })?,
        None => DEFAULT_FPS,
    };
    let realtime = params
        .get("realtime")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let window = params
        .get("window")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if window {
        if !realtime {
            return Err(Error::new(ErrorKind::Schema).context(
                "ui.panel: params.realtime=false cannot present the panel; the window shows the \
                 frames at the run's cadence",
            ));
        }
        if !sf_render::video::on_main_thread() {
            return Err(Error::new(ErrorKind::Unsupported).context(
                "ui.panel: the windowed presentation needs the main thread (winit's event loop \
                 panics on a worker thread)",
            ));
        }
    }
    let page = match params.get("page") {
        Some(value) => usize::try_from(value.as_u64().ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("ui.panel: params.page must be an integer")
        })?)
        .unwrap_or(usize::MAX),
        None => 0,
    };
    let panel_rect = panel_rect(params, width, height)?;
    let hud_lines = match params.get("hud") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_string())
            .collect::<Vec<String>>(),
        Some(_) => {
            return Err(Error::new(ErrorKind::Schema)
                .context("ui.panel: params.hud must be an array of strings"))
        }
        None => Vec::new(),
    };
    let tick = params.get("tick").and_then(Value::as_u64).unwrap_or(0);
    let build = params
        .get("build")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("sfkit {}", env!("CARGO_PKG_VERSION")));

    let run_dir = run_dir_for(ctx, params, "ui.panel")?;
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .unwrap_or("panel.png");
    let metadata_rel = params
        .get("metadata")
        .and_then(Value::as_str)
        .unwrap_or("panel.json");
    let image_path = run_dir.resolve(out)?;
    let metadata_path = run_dir.resolve(metadata_rel)?;

    // The frame is not the sim's, so the hash is of the inputs the drawing used: the save, the
    // container, the page and every row's id and name. Two different panels cannot share it.
    let mut hash_input = format!("ui.panel|{save_name}|{chunk_id:08X}|{page}|{tick}|").into_bytes();
    for entry in &table.entries {
        hash_input.extend_from_slice(&entry.id.to_le_bytes());
        hash_input.extend_from_slice(entry.machine.name.text().as_bytes());
    }
    let sim_hash = format!("{:016x}", sf_core::hash::fnv1a64(&hash_input));

    let request = UiRunRequest {
        atlas,
        hud_lines: hud_lines.clone(),
        hud_origin: (24, 20),
        // A panel frame draws no minimap; its report block is the empty one (`side` 0).
        minimap: None,
        minimap_rect: Rect::new(0, 0, 0, 0),
        legend_origin: (24, 20),
        panel: Some(PanelRequest {
            panel,
            rect: panel_rect,
            page,
        }),
        width,
        height,
        fps,
        frames,
        pace: realtime,
        capture: Some(UiCaptureRequest {
            image_path: image_path.clone(),
            metadata_path: metadata_path.clone(),
        }),
        subject: save_name.clone(),
        tick,
        sim_hash,
        build: build.clone(),
        epoch: Instant::now(),
    };
    let report = if window {
        sf_render::run_ui_windowed(request)?
    } else {
        run_ui(request)?
    };
    if realtime {
        refuse_drift(&report, report.tolerance_seconds)?;
    }
    let layout = report.panel.as_ref();
    let capture = report.capture.as_ref();
    Ok(json!({
        "command": "ui.panel",
        "schema": sf_render::UI_CAPTURE_SCHEMA,
        "data_path": {
            "chunk": format!("0x{:04X}", sf_save::gdstates::GD_STATE_MACHINES_CHUNK_ID),
            "chunk_version": table.version,
            "container_chunk": "0x24 (the per-map container the table sits in)",
            "container": chunk_id,
            "parser": "sf_save::gdstates::GdStateMachineTable, through SaveFile::gd_state_machines",
            "fields": [
                "entry id (u32, the engine's map key)",
                "entry words w0..w2 (u32 x 3, unlabelled)",
                "machine name (wstr, the save's own text)",
                "state count, transition count (measured from the decoded states)",
            ],
            "note": "the entry words have no established meaning; they are shown raw and \
                     counted, never named",
        },
        "save": {
            "path": save_path,
            "kind": save.kind.label(),
            "containers": save.gd_map_views().len(),
        },
        "table": {
            "entries": table.entry_count(),
            "states": table.state_count(),
            "transitions": table.transition_count(),
            "conditions": table.condition_count(),
            "actions": table.action_count(),
            "text_count": table.text_count(),
            "unnamed_machines": unnamed,
        },
        "font": {
            "path": face_path.to_string_lossy(),
            "sheet": report.layout.metrics.sheet,
            "cell": report.layout.metrics.cell,
            "line_step": report.layout.metrics.line_step,
            "baseline_row": report.layout.metrics.baseline_row,
            "ink_top": report.layout.metrics.ink_top,
            "line_height": report.layout.metrics.line_height,
            "space_advance": report.layout.metrics.space_advance,
            "read_semantics": "measured from the shipped sheet's pixels by sf_render::font",
        },
        "panel": serde_json::to_value(layout).unwrap_or(Value::Null),
        "panel_summary": {
            "rect": [panel_rect.x, panel_rect.y, panel_rect.w, panel_rect.h],
            "rows": layout.map(|l| l.row_count),
            "rows_per_page": layout.map(|l| l.rows_per_page),
            "page": layout.map(|l| l.page),
            "page_count": layout.map(|l| l.page_count),
            "last_page": layout.map(|l| l.last_page()),
            "holds_last_row": layout.map(|l| l.holds_last_row()),
            "unlabelled_fields_on_page": layout.map(|l| l.unlabelled_fields),
            "unlabelled_fields_in_panel": panel_total_unlabelled,
            "unlabelled_reason": GD_ENTRY_WORDS_REASON,
        },
        "pacing": {
            "realtime": realtime,
            "fps": report.fps,
            "frames": report.frames_presented,
            "wall_seconds": round3(report.wall_seconds),
            "cadence_seconds": round3(report.cadence_seconds),
            "drift_seconds": round3(report.drift_seconds),
            "drift_frames": round3(report.drift_frames),
            "tolerance_seconds": round3(report.tolerance_seconds),
            "within_tolerance": report.within_tolerance,
        },
        "capture": capture.map(|c| json!({
            "image": c.image_path.to_string_lossy(),
            "metadata": c.metadata_path.to_string_lossy(),
            "resolution": c.metadata.resolution,
        })),
        "window": window,
        "presentation": serde_json::to_value(&report.presentation).unwrap_or(Value::Null),
        "hud_lines": hud_lines,
        "not_in_slice": report.not_in_slice,
    }))
}

/// The container's state-machine table: `params.container` when named, else the first container
/// whose `0x1770` chunk decodes - with every refusal collected so a save whose only tables are
/// another version says so by name.
fn state_machine_table(
    save: &sf_save::SaveFile,
    params: &Value,
) -> R<(u32, sf_save::gdstates::GdStateMachineTable)> {
    if let Some(named) = params.get("container") {
        let id = named
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("ui.panel: params.container must be a non-negative integer")
            })?;
        return match save.gd_state_machines(id) {
            Some(Ok(table)) => Ok((id, table)),
            Some(Err(e)) => Err(e.context(format!("ui.panel: container 0x{id:08X}"))),
            None => Err(Error::new(ErrorKind::Schema).context(format!(
                "ui.panel: container 0x{id:08X} holds no 0x1770 state-machine chunk"
            ))),
        };
    }
    let views = save.gd_map_views();
    let mut refusals: Vec<String> = Vec::new();
    for view in &views {
        match save.gd_state_machines(view.chunk_id) {
            Some(Ok(table)) => return Ok((view.chunk_id, table)),
            Some(Err(e)) => refusals.push(format!("container 0x{:08X}: {e}", view.chunk_id)),
            None => {}
        }
    }
    let mut message = format!(
        "ui.panel: no container of '{}' carries a 0x1770 state-machine table this crate decodes \
         ({} container(s) walked)",
        save.kind.label(),
        views.len()
    );
    for refusal in &refusals {
        message.push_str("; ");
        message.push_str(refusal);
    }
    Err(Error::new(ErrorKind::Schema).context(message))
}

/// The panel's rectangle: `params.panel` as `{x, y, w, h}`, else the frame inset by 16 px.
fn panel_rect(params: &Value, width: u32, height: u32) -> R<Rect> {
    let Some(value) = params.get("panel") else {
        let inset = 16u32;
        return Ok(Rect::new(
            i32::try_from(inset).unwrap_or(0),
            i32::try_from(inset).unwrap_or(0),
            width.saturating_sub(inset.saturating_mul(2)).max(1),
            height.saturating_sub(inset.saturating_mul(2)).max(1),
        ));
    };
    let read = |name: &str| -> R<i64> {
        value.get(name).and_then(Value::as_i64).ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("ui.panel: params.panel.{name} must be an integer"))
        })
    };
    let x = i32::try_from(read("x")?).unwrap_or(i32::MAX);
    let y = i32::try_from(read("y")?).unwrap_or(i32::MAX);
    let w = u32::try_from(read("w")?).unwrap_or(0);
    let h = u32::try_from(read("h")?).unwrap_or(0);
    Ok(Rect::new(x, y, w, h))
}

/// Resolve the markers' TextIDs through the game's text chunk, and say where the names came from.
fn resolve_labels(
    params: &Value,
    doc: &MapDocument,
    enabled: bool,
) -> R<(Vec<MarkerLabel>, String)> {
    let ids: BTreeSet<u16> = doc
        .views
        .lightmap
        .as_ref()
        .and_then(|lm| lm.markers.as_ref())
        .map(|prefix| prefix.iter().map(|m| m.label_id).collect())
        .unwrap_or_default();
    if !enabled {
        return Ok((
            ids.into_iter()
                .map(|id| MarkerLabel { id, name: None })
                .collect(),
            "unresolved: params.labels=false; the legend shows the TextIDs".to_string(),
        ));
    }
    let Some(base) = labelled_database(params) else {
        return Ok((
            ids.into_iter()
                .map(|id| MarkerLabel { id, name: None })
                .collect(),
            "unresolved: no GameData.cff under the named install, the corpus' neighbour or \
             SPELLFORCE_INSTALL; the legend shows the TextIDs (chunk 2016 was not read)"
                .to_string(),
        ));
    };
    let db = sf_data::Database::load(&base)?;
    let mut resolved = 0usize;
    let labels: Vec<MarkerLabel> = ids
        .iter()
        .map(|id| {
            let name = db.text(*id, 1);
            if name.is_some() {
                resolved = resolved.saturating_add(1);
            }
            MarkerLabel { id: *id, name }
        })
        .collect();
    let note = format!(
        "resolved: {resolved} of {} TextIDs at language 1 of {}",
        ids.len(),
        base.display()
    );
    Ok((labels, note))
}

/// The game database, when one is reachable: `params.database`, then the named install, then the
/// corpus' own neighbour (`<corpus>/../gamefiles_shard/...`), then `SPELLFORCE_INSTALL`.
///
/// The installation is read **only**; nothing is written beside it. The candidates are the four
/// shapes the tree uses (`shard0/data`, `data`, and the doubled `game_data/gamefiles_shard/...`),
/// tried in order, so a caller does not have to know which one this checkout has.
fn labelled_database(params: &Value) -> Option<PathBuf> {
    if let Some(named) = params.get("database").and_then(Value::as_str) {
        let path = PathBuf::from(named);
        return path.is_file().then_some(path);
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(install) = params.get("install").and_then(Value::as_str) {
        roots.push(PathBuf::from(install));
    }
    if let Some(corpus) = params.get("corpus").and_then(Value::as_str) {
        if let Some(parent) = Path::new(corpus).parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if let Some(corpus) = env_path("SPELLFORCE_CORPUS") {
        if let Some(parent) = corpus.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if let Some(install) = env_path("SPELLFORCE_INSTALL") {
        roots.push(install);
    }
    roots.into_iter().find_map(|root| {
        [
            root.join("shard0").join("data").join("GameData.cff"),
            root.join("data").join("GameData.cff"),
            root.join("gamefiles_shard")
                .join("shard0")
                .join("data")
                .join("GameData.cff"),
            root.join("gamefiles_shard")
                .join("data")
                .join("GameData.cff"),
            root.join("game_data")
                .join("gamefiles_shard")
                .join("shard0")
                .join("data")
                .join("GameData.cff"),
            root.join("game_data")
                .join("gamefiles_shard")
                .join("data")
                .join("GameData.cff"),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    })
}

/// The face to draw with: `params.font`, else the shipped 10-pixel face under the corpus.
fn face_path(params: &Value) -> R<PathBuf> {
    if let Some(named) = params.get("font").and_then(Value::as_str) {
        let path = PathBuf::from(named);
        if !path.is_file() {
            return Err(Error::new(ErrorKind::Io).context(format!(
                "ui.run: the named font '{}' is not a file",
                path.display()
            )));
        }
        return Ok(path);
    }
    let corpus = default_path(
        params.get("corpus"),
        env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let path = corpus.join("texture").join(DEFAULT_FACE);
    if !path.is_file() {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "ui.run: no face at {}; pass params.font (a font_*.tga) or set SPELLFORCE_CORPUS",
            path.display()
        )));
    }
    Ok(path)
}

fn u32_param(params: &Value, name: &str, default: u32, min: u32, max: u32) -> R<u32> {
    let value = match params.get(name) {
        Some(value) => value.as_u64().ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("ui.run: params.{name} must be an integer"))
        })?,
        None => u64::from(default),
    };
    let value = u32::try_from(value).map_err(|_| {
        Error::new(ErrorKind::Limit).context(format!("ui.run: {name} does not fit u32"))
    })?;
    if !(min..=max).contains(&value) {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "ui.run: {name} is {value}; the accepted range is {min}..={max}"
        )));
    }
    Ok(value)
}

fn u64_param(params: &Value, name: &str, default: u64, min: u64, max: u64) -> R<u64> {
    let value = match params.get(name) {
        Some(value) => value.as_u64().ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("ui.run: params.{name} must be an integer"))
        })?,
        None => default,
    };
    if !(min..=max).contains(&value) {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "ui.run: {name} is {value}; the accepted range is {min}..={max}"
        )));
    }
    Ok(value)
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}
