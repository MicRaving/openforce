// SPDX-License-Identifier: GPL-3.0-or-later
//! The P-axis review-sheet instrument: named scenes at named ticks and cameras, each with its
//! metadata sidecar, laid out for side-by-side comparison against the owner's retail screenshots.
//!
//! # What a sheet is, and what it is not (`docs/PARITY.md` §4, §5)
//!
//! A sheet is the P-axis method made reproducible. It records **the tier being judged** (T0–T3)
//! and **the stated tolerance** for that tier, renders each entry through the real offscreen
//! path (`crate::capture::capture_scene`), and lays the images out beside a slot for the retail
//! side. The retail images are the **owner's** to supply (taken under the parent harness,
//! local-only): a missing retail image is a fill-in, not an error, and the verdict line is
//! unsigned until a person signs it.
//!
//! # The two rules that keep a sheet honest
//!
//! * **An entry without its sidecar is refused.** A sheet assembled from captures in which one
//!   image has no metadata sidecar fails with the entry named — a picture with no tick, camera
//!   or sim hash is not evidence (`docs/AGENT_SURFACE.md` §6).
//! * **An effects difference is never a failed sheet** (D19). The document says so, and no
//!   automatic comparison is attempted: the verdict is a person's, against the stated
//!   tolerance.
//!
//! # Where it lives
//!
//! This module is the **library** instrument. `apps/openforce sheet` is the CLI front that
//! drives it; `apps/sfkit`'s `review` command (another lane) can drive the same functions, and
//! the sheet spec is the shared vocabulary.

use crate::camera::CameraSpec;
use crate::capture::{capture_scene, CaptureMetadata, CaptureOutcome, CaptureRequest};
use crate::error::{err, path_err, ErrorKind, R};
use crate::scene::{build_scene, FigureAssets, MeshSource, SceneBuildOptions, SceneContent};
use serde::{Deserialize, Serialize};
use sf_game::{Figure, JobTable, MapGrid, World};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The sheet document's schema id, so a consumer can tell one revision from another.
pub const REVIEW_SHEET_SCHEMA: &str = "openforce.review.sheet.v1";

/// The most entries a sheet may hold; a count read from a spec is bounded before allocating.
pub const MAX_SHEET_ENTRIES: usize = 1024;

/// The largest capture side a sheet entry may ask for.
pub const MAX_SHEET_RESOLUTION: u32 = 8192;

/// The longest an entry name may be, and it must be usable as a file stem.
pub const MAX_ENTRY_NAME: usize = 128;

/// The P-axis tier a sheet judges (`docs/PARITY.md` §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SheetTier {
    #[default]
    T0,
    T1,
    T2,
    T3,
}

impl SheetTier {
    pub fn label(self) -> &'static str {
        match self {
            SheetTier::T0 => "T0",
            SheetTier::T1 => "T1",
            SheetTier::T2 => "T2",
            SheetTier::T3 => "T3",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SheetTier::T0 => "absent",
            SheetTier::T1 => "content-equivalent",
            SheetTier::T2 => "layout-equivalent",
            SheetTier::T3 => "visual-match",
        }
    }

    /// The tier's own tolerance, as `docs/PARITY.md` §4 states it. An entry may override it.
    pub fn default_tolerance(self) -> Tolerance {
        match self {
            SheetTier::T0 => Tolerance {
                axis: "presence".to_string(),
                value: None,
                unit: String::new(),
                note: "T0 is absent; nothing is judged.".to_string(),
            },
            SheetTier::T1 => Tolerance {
                axis: "content".to_string(),
                value: None,
                unit: String::new(),
                note: "the right objects/units/sounds exist and place correctly, asserted by \
                       scenario state — not by pixels."
                    .to_string(),
            },
            SheetTier::T2 => Tolerance {
                axis: "element position".to_string(),
                value: Some(2.0),
                unit: "px".to_string(),
                note: "UI element positions and sizes within the tolerance at the reference \
                       resolution; world object placement is exact by construction from the map \
                       data (docs/PARITY.md §4)."
                    .to_string(),
            },
            SheetTier::T3 => Tolerance {
                axis: "side-by-side".to_string(),
                value: None,
                unit: String::new(),
                note: "visual match against a stated threshold; the threshold and the images are \
                       kept with the sheet."
                    .to_string(),
            },
        }
    }
}

/// The stated tolerance a sheet is judged against. `value: None` means "exact by construction"
/// or "not a numeric threshold"; the `note` carries the read rule either way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tolerance {
    /// What is measured, e.g. `element position`.
    pub axis: String,
    /// The tolerance, when it is a number.
    pub value: Option<f64>,
    /// The unit, e.g. `px`.
    pub unit: String,
    /// The read rule / why this tolerance.
    pub note: String,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            axis: "content".to_string(),
            value: None,
            unit: String::new(),
            note: String::new(),
        }
    }
}

impl Tolerance {
    pub fn describe(&self) -> String {
        match self.value {
            Some(v) => {
                if self.unit.is_empty() {
                    format!("{} ±{v}", self.axis)
                } else {
                    format!("{} ±{v} {}", self.axis, self.unit)
                }
            }
            None => format!("{}: {}", self.axis, self.note),
        }
    }
}

/// One named scene in a sheet: what to draw, at which tick and camera, and where the retail
/// side will go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheetEntry {
    /// The entry's name; also the image and sidecar file stem.
    pub name: String,
    /// Which D19 row this entry judges: `models`, `animations` or `sound` (`docs/PARITY.md` §4).
    pub subject: String,
    pub tick: u64,
    /// The named camera; absent means the scene frames itself.
    pub camera: Option<CameraSpec>,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub map: Option<PathBuf>,
    pub object_mesh: Option<PathBuf>,
    pub object_texture: Option<PathBuf>,
    pub figure_mesh: Option<PathBuf>,
    pub figure_skin: Option<PathBuf>,
    pub figure_skeleton: Option<PathBuf>,
    pub figure_animation: Option<PathBuf>,
    pub figure_texture: Option<PathBuf>,
    pub terrain_texture: Option<PathBuf>,
    pub texture_root: Option<PathBuf>,
    pub placeholder: bool,
    /// The retail screenshot the owner supplies; `None` is a fill-in slot, not an error.
    pub retail: Option<PathBuf>,
    /// A per-entry tolerance; absent uses the sheet's.
    pub tolerance: Option<Tolerance>,
    /// A free note the reviewer reads.
    pub note: String,
}

impl Default for SheetEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            subject: String::new(),
            tick: 0,
            camera: None,
            width: 640,
            height: 480,
            seed: 0,
            map: None,
            object_mesh: None,
            object_texture: None,
            figure_mesh: None,
            figure_skin: None,
            figure_skeleton: None,
            figure_animation: None,
            figure_texture: None,
            terrain_texture: None,
            texture_root: None,
            placeholder: false,
            retail: None,
            tolerance: None,
            note: String::new(),
        }
    }
}

/// A whole sheet: the tier and tolerance it is judged against, and its entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewSheetSpec {
    pub schema: String,
    pub title: String,
    pub tier: SheetTier,
    pub tolerance: Tolerance,
    pub entries: Vec<SheetEntry>,
}

impl Default for ReviewSheetSpec {
    fn default() -> Self {
        Self {
            schema: REVIEW_SHEET_SCHEMA.to_string(),
            title: "untitled review sheet".to_string(),
            tier: SheetTier::T1,
            tolerance: SheetTier::T1.default_tolerance(),
            entries: Vec::new(),
        }
    }
}

/// One rendered entry, with the metadata its sidecar carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetEntryResult {
    pub name: String,
    pub subject: String,
    pub tier: SheetTier,
    pub tolerance: Tolerance,
    pub tick: u64,
    pub image: PathBuf,
    pub metadata_path: PathBuf,
    pub metadata: CaptureMetadata,
    /// The retail side, when the owner has supplied one.
    pub retail: Option<PathBuf>,
    /// The reviewer's verdict; `None` until a person signs the sheet.
    pub verdict: Option<String>,
    pub note: String,
}

/// The assembled sheet: the spec, the entries with their metadata, and the signing state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetReport {
    pub schema: String,
    pub title: String,
    pub tier: SheetTier,
    pub tolerance: Tolerance,
    pub entries: Vec<SheetEntryResult>,
    /// Entries a person has signed.
    pub signed: usize,
    /// Entries still unsigned.
    pub unsigned: usize,
    /// The D19 note every sheet carries: effects are free.
    pub effects_note: String,
}

impl SheetReport {
    /// The D19 note: a difference in effects is never a failed sheet.
    pub fn effects_note() -> String {
        "Effects are free by D19 (docs/PARITY.md §4): a difference in particles, trails, lens \
         flares, fog, the lighting model or post is NEVER a failed sheet. A model, animation or \
         sound difference IS one."
            .to_string()
    }
}

/// Parse and validate a sheet spec. A spec whose schema is unknown, whose entry count is
/// unbounded, or whose entry would be an unsafe file stem is refused.
pub fn parse_sheet_spec(text: &str) -> R<ReviewSheetSpec> {
    let spec: ReviewSheetSpec = serde_json::from_str(text).map_err(|e| {
        err(
            ErrorKind::Schema,
            format!("review sheet spec is not valid JSON: {e}"),
        )
    })?;
    validate_spec(&spec)?;
    Ok(spec)
}

/// Validate a parsed spec in place.
pub fn validate_spec(spec: &ReviewSheetSpec) -> R<()> {
    if spec.schema != REVIEW_SHEET_SCHEMA {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "review sheet schema '{}' is not '{REVIEW_SHEET_SCHEMA}'",
                spec.schema
            ),
        ));
    }
    if spec.entries.is_empty() {
        return Err(err(
            ErrorKind::Schema,
            "a review sheet must have at least one entry",
        ));
    }
    if spec.entries.len() > MAX_SHEET_ENTRIES {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "review sheet has {} entries; the cap is {MAX_SHEET_ENTRIES}",
                spec.entries.len()
            ),
        ));
    }
    validate_tolerance(&spec.tolerance, "sheet.tolerance")?;
    for entry in &spec.entries {
        validate_entry(entry)?;
    }
    Ok(())
}

fn validate_tolerance(tolerance: &Tolerance, field: &str) -> R<()> {
    if let Some(v) = tolerance.value {
        if !v.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                format!("{field}.value is not finite"),
            ));
        }
    }
    Ok(())
}

fn validate_entry(entry: &SheetEntry) -> R<()> {
    if entry.name.is_empty() {
        return Err(err(ErrorKind::Schema, "a sheet entry has an empty name"));
    }
    if entry.name.len() > MAX_ENTRY_NAME {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "sheet entry name '{}' is {} chars; the cap is {MAX_ENTRY_NAME}",
                entry.name,
                entry.name.len()
            ),
        ));
    }
    if !entry
        .name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "sheet entry name '{}' must be a plain file stem (letters, digits, '-' or '_')",
                entry.name
            ),
        ));
    }
    if entry.subject.is_empty() {
        return Err(err(
            ErrorKind::Schema,
            format!("sheet entry '{}' has no subject", entry.name),
        ));
    }
    if entry.width == 0 || entry.height == 0 {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "sheet entry '{}' has a zero dimension ({}x{})",
                entry.name, entry.width, entry.height
            ),
        ));
    }
    if entry.width > MAX_SHEET_RESOLUTION || entry.height > MAX_SHEET_RESOLUTION {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "sheet entry '{}' is {}x{}; the cap is {MAX_SHEET_RESOLUTION}",
                entry.name, entry.width, entry.height
            ),
        ));
    }
    if let Some(camera) = &entry.camera {
        camera.to_camera().validate()?;
    }
    if let Some(tolerance) = &entry.tolerance {
        validate_tolerance(
            tolerance,
            &format!("sheet entry '{}'.tolerance", entry.name),
        )?;
    }
    Ok(())
}

/// The image path an entry's capture is written to.
pub fn entry_image_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.png"))
}

/// The sidecar path an entry's capture is written to.
pub fn entry_metadata_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

/// Render every entry of a sheet through the real offscreen path and write the sheet.
///
/// The build id recorded in each sidecar is `openforce-review-sheet`. A machine with no adapter
/// fails loudly, naming the entry and the skip reason — never a fabricated image, and no sheet
/// document is written for an incomplete sheet.
pub fn render_sheet(spec: &ReviewSheetSpec, out_dir: &Path) -> R<SheetReport> {
    validate_spec(spec)?;
    std::fs::create_dir_all(out_dir).map_err(|e| path_err(ErrorKind::Io, out_dir, e))?;
    let mut entries = Vec::with_capacity(spec.entries.len());
    for entry in &spec.entries {
        let world = build_world(entry)?;
        let scene = build_scene(&world, &scene_options(entry))?;
        let image = entry_image_path(out_dir, &entry.name);
        let metadata_path = entry_metadata_path(out_dir, &entry.name);
        let request = CaptureRequest {
            scene,
            image_path: image.clone(),
            metadata_path: metadata_path.clone(),
            width: entry.width,
            height: entry.height,
            tick: entry.tick,
            sim_hash: format!("{:016x}", world.state_hash()),
            build: "openforce-review-sheet".to_string(),
        };
        match capture_scene(&request)? {
            CaptureOutcome::Captured(result) => entries.push(SheetEntryResult {
                name: entry.name.clone(),
                subject: entry.subject.clone(),
                tier: spec.tier,
                tolerance: entry
                    .tolerance
                    .clone()
                    .unwrap_or_else(|| spec.tolerance.clone()),
                tick: entry.tick,
                image: result.image_path,
                metadata_path: result.metadata_path,
                metadata: result.metadata,
                retail: entry.retail.clone(),
                verdict: None,
                note: entry.note.clone(),
            }),
            CaptureOutcome::Skipped { reason } => {
                return Err(err(
                    ErrorKind::Unsupported,
                    format!("sheet entry '{}' was skipped: {reason}", entry.name),
                ))
            }
        }
    }
    let report = sheet_report(spec, entries);
    write_sheet_document(&report, out_dir)?;
    Ok(report)
}

/// Assemble a sheet from captures already on disk. **An entry whose metadata sidecar (or image)
/// is missing is refused** — a picture with no tick, camera and sim hash is not evidence.
pub fn assemble_sheet(spec: &ReviewSheetSpec, dir: &Path) -> R<SheetReport> {
    validate_spec(spec)?;
    let mut entries = Vec::with_capacity(spec.entries.len());
    for entry in &spec.entries {
        let image = entry_image_path(dir, &entry.name);
        let metadata_path = entry_metadata_path(dir, &entry.name);
        if !image.is_file() {
            return Err(err(
                ErrorKind::Io,
                format!(
                    "sheet entry '{}' has no image at {}",
                    entry.name,
                    image.display()
                ),
            ));
        }
        if !metadata_path.is_file() {
            return Err(err(
                ErrorKind::Io,
                format!(
                    "sheet entry '{}' has no metadata sidecar at {}; a capture without its \
                     tick/camera/sim-hash sidecar is not evidence",
                    entry.name,
                    metadata_path.display()
                ),
            ));
        }
        let text = std::fs::read_to_string(&metadata_path)
            .map_err(|e| path_err(ErrorKind::Io, &metadata_path, e))?;
        let metadata: CaptureMetadata = serde_json::from_str(&text).map_err(|e| {
            path_err(
                ErrorKind::Schema,
                &metadata_path,
                format!("unreadable capture sidecar: {e}"),
            )
        })?;
        let image_name = image
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if metadata.image != image_name {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "sheet entry '{}': the sidecar describes image '{}', not '{image_name}'",
                    entry.name, metadata.image
                ),
            ));
        }
        entries.push(SheetEntryResult {
            name: entry.name.clone(),
            subject: entry.subject.clone(),
            tier: spec.tier,
            tolerance: entry
                .tolerance
                .clone()
                .unwrap_or_else(|| spec.tolerance.clone()),
            tick: metadata.tick,
            image,
            metadata_path,
            metadata,
            retail: entry.retail.clone(),
            verdict: None,
            note: entry.note.clone(),
        });
    }
    let report = sheet_report(spec, entries);
    write_sheet_document(&report, dir)?;
    Ok(report)
}

fn sheet_report(spec: &ReviewSheetSpec, entries: Vec<SheetEntryResult>) -> SheetReport {
    let signed = entries.iter().filter(|e| e.verdict.is_some()).count();
    let unsigned = entries.len().saturating_sub(signed);
    SheetReport {
        schema: REVIEW_SHEET_SCHEMA.to_string(),
        title: spec.title.clone(),
        tier: spec.tier,
        tolerance: spec.tolerance.clone(),
        entries,
        signed,
        unsigned,
        effects_note: SheetReport::effects_note(),
    }
}

/// Write `sheet.json` and `sheet.md` beside the captures.
pub fn write_sheet_document(report: &SheetReport, dir: &Path) -> R<()> {
    std::fs::create_dir_all(dir).map_err(|e| path_err(ErrorKind::Io, dir, e))?;
    let json = serde_json::to_string_pretty(report)
        .map_err(|e| err(ErrorKind::Internal, format!("serialise review sheet: {e}")))?;
    write_text(&dir.join("sheet.json"), &json)?;
    write_text(&dir.join("sheet.md"), &render_sheet_markdown(report))?;
    Ok(())
}

fn write_text(path: &Path, text: &str) -> R<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| path_err(ErrorKind::Io, parent, e))?;
    }
    let mut file = std::fs::File::create(path).map_err(|e| path_err(ErrorKind::Io, path, e))?;
    file.write_all(text.as_bytes())
        .map_err(|e| path_err(ErrorKind::Io, path, e))?;
    Ok(())
}

/// The human sheet: the tier and tolerance, the fill-in table, and the signing state.
pub fn render_sheet_markdown(report: &SheetReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Review sheet — {}\n\n", report.title));
    out.push_str(&format!("Schema: `{}`\n\n", report.schema));
    out.push_str(&format!(
        "**Tier judged (`docs/PARITY.md` §4): {} — {}.**\n\n",
        report.tier.label(),
        report.tier.description()
    ));
    out.push_str(&format!(
        "**Stated tolerance: {}.** {}\n\n",
        report.tolerance.describe(),
        report.tolerance.note
    ));
    out.push_str(&format!("**{}**\n\n", report.effects_note));
    out.push_str(&format!(
        "Signed {}/{}; {} unsigned. The retail side is the owner's to supply; a blank verdict is \
         an unsigned sheet.\n\n",
        report.signed,
        report.entries.len(),
        report.unsigned
    ));

    out.push_str(
        "| # | entry | subject | tick | camera | Rust image | Retail image | tier | tolerance | \
         verdict |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|---|---|---|\n");
    for (i, entry) in report.entries.iter().enumerate() {
        let retail = match &entry.retail {
            Some(path) => format!("`{}`", path.display()),
            None => "_(owner supplies)_".to_string(),
        };
        let verdict = match &entry.verdict {
            Some(v) => v.clone(),
            None => "_(unsigned)_".to_string(),
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | `{}` | {} | {} | {} | {} |\n",
            i + 1,
            entry.name,
            entry.subject,
            entry.tick,
            entry.metadata.camera.name,
            entry.image.display(),
            retail,
            entry.tier.label(),
            entry.tolerance.describe(),
            verdict
        ));
    }
    out.push('\n');

    out.push_str("## What each entry measured (from its sidecar)\n\n");
    for entry in &report.entries {
        out.push_str(&format!(
            "- **{}** — subject {}, {} {} at tick {}; sim hash `{}`; {}×{}; backend `{}`; adapter \
             `{}`; {} drawn triangles, {} textures, {}/{} materials resolved, {} skinned figures \
             ({} skinned vertices).\n",
            entry.name,
            entry.subject,
            entry.tier.label(),
            entry.tier.description(),
            entry.tick,
            entry.metadata.sim_hash,
            entry.metadata.resolution[0],
            entry.metadata.resolution[1],
            entry.metadata.backend,
            entry.metadata.adapter,
            entry.metadata.stats.drawn_triangles,
            entry.metadata.stats.textures,
            entry.metadata.stats.materials_textured,
            entry.metadata.stats.materials,
            entry.metadata.stats.skinned_figures,
            entry.metadata.stats.skinned_vertices
        ));
        if !entry.note.is_empty() {
            out.push_str(&format!("  - note: {}\n", entry.note));
        }
        if entry.metadata.notes.is_empty() {
            out.push_str("  - the sidecar carries no scene notes.\n");
        } else {
            out.push_str("  - the scene's own notes:\n");
            for note in &entry.metadata.notes {
                out.push_str(&format!("    - {note}\n"));
            }
        }
    }
    out.push('\n');
    out.push_str(
        "## Verdict\n\nSign each entry above against the stated tolerance. An effects difference \
         is never a failure (D19). A model, animation or sound difference is.\n",
    );
    out
}

fn build_world(entry: &SheetEntry) -> R<World> {
    match &entry.map {
        Some(path) => crate::scene::world_from_map_file(path),
        None => {
            // A probe world with one figure and no terrain, so a mesh-only entry has a node to draw at.
            let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
            world.insert(1, Figure::default());
            Ok(world)
        }
    }
}

fn scene_options(entry: &SheetEntry) -> SceneBuildOptions {
    let mut object = entry.object_mesh.clone().map(MeshSource::new);
    if let Some(source) = object.as_mut() {
        source.texture = entry.object_texture.clone();
    }
    let figure = entry.figure_mesh.clone().map(|mesh| {
        let mut figure = FigureAssets::new(mesh);
        figure.skin = entry.figure_skin.clone();
        figure.skeleton = entry.figure_skeleton.clone();
        figure.animation = entry.figure_animation.clone();
        figure.texture = entry.figure_texture.clone();
        figure
    });
    SceneBuildOptions {
        content: SceneContent {
            object,
            figure,
            terrain_texture: entry.terrain_texture.clone(),
            texture_root: entry.texture_root.clone(),
        },
        tick: entry.tick,
        placeholder_objects: entry.placeholder,
        camera: entry.camera.clone(),
        ..SceneBuildOptions::default()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn spec_json() -> String {
        serde_json::json!({
            "schema": REVIEW_SHEET_SCHEMA,
            "title": "probe",
            "tier": "T2",
            "tolerance": { "axis": "element position", "value": 2.0, "unit": "px", "note": "n" },
            "entries": [ { "name": "a", "subject": "models", "width": 32, "height": 32 } ]
        })
        .to_string()
    }

    #[test]
    fn a_sheet_spec_round_trips_and_an_unknown_schema_is_refused() {
        let spec = parse_sheet_spec(&spec_json()).unwrap();
        assert_eq!(spec.tier, SheetTier::T2);
        assert_eq!(spec.entries.len(), 1);
        let bad = spec_json().replace(REVIEW_SHEET_SCHEMA, "openforce.review.sheet.v0");
        assert!(parse_sheet_spec(&bad).is_err());
    }

    #[test]
    fn a_sheet_entry_name_that_is_not_a_file_stem_is_refused() {
        let bad = serde_json::json!({
            "schema": REVIEW_SHEET_SCHEMA,
            "title": "probe",
            "tier": "T1",
            "tolerance": { "axis": "content", "value": null, "unit": "", "note": "n" },
            "entries": [ { "name": "../escape", "subject": "models" } ]
        })
        .to_string();
        let e = parse_sheet_spec(&bad).unwrap_err().to_string();
        assert!(e.contains("file stem"), "{e}");
    }

    /// The tier's tolerance is the one `docs/PARITY.md` §4 states, and it is overridable.
    #[test]
    fn the_tier_default_tolerance_is_the_parity_tolerance() {
        assert_eq!(SheetTier::T2.default_tolerance().value, Some(2.0));
        assert!(SheetTier::T2.default_tolerance().unit == "px");
        assert!(SheetTier::T1.default_tolerance().value.is_none());
    }

    /// The markdown is the fill-in: an absent retail image is a slot and an unsigned verdict.
    #[test]
    fn the_markdown_carries_the_tier_tolerance_and_fill_in_slots() {
        let report = SheetReport {
            schema: REVIEW_SHEET_SCHEMA.to_string(),
            title: "probe".to_string(),
            tier: SheetTier::T2,
            tolerance: SheetTier::T2.default_tolerance(),
            entries: Vec::new(),
            signed: 0,
            unsigned: 0,
            effects_note: SheetReport::effects_note(),
        };
        let text = render_sheet_markdown(&report);
        assert!(text.contains("T2 — layout-equivalent"), "{text}");
        assert!(text.contains("element position ±2 px"), "{text}");
        assert!(text.contains("NEVER a failed sheet"), "{text}");
    }
}
