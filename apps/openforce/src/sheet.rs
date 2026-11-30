// SPDX-License-Identifier: GPL-3.0-or-later
//! The CLI front for the P-axis review-sheet instrument (`sf_render::review`).
//!
//! `sheet template` writes a starter spec; `sheet render` renders each entry and writes the
//! sheet; `sheet assemble` builds the sheet from captures already on disk and **refuses an entry
//! whose metadata sidecar is missing**. The library lives in `sf-render`; this is one front, and
//! the integrator can reach the same functions from `sfkit` and the MCP surface.

use crate::args::Args;
use crate::rundir;
use sf_render::{
    assemble_sheet, err, parse_sheet_spec, render_sheet, ErrorKind, ReviewSheetSpec, SheetEntry,
    SheetTier, R,
};
use std::path::{Path, PathBuf};

/// Dispatch the sheet subcommand.
pub fn run(args: &Args) -> R<()> {
    let cwd = std::env::current_dir()
        .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
    let sub = args.positional.first().map(String::as_str).unwrap_or("");
    let dir = sheet_dir(args, &cwd)?;

    match sub {
        "template" => {
            rundir::ensure(&dir)?;
            let spec = starter_spec();
            let text = serde_json::to_string_pretty(&spec)
                .map_err(|e| err(ErrorKind::Internal, format!("serialise template: {e}")))?;
            let path = dir.join("sheet-spec.template.json");
            std::fs::write(&path, text)
                .map_err(|e| sf_render::path_err(ErrorKind::Io, &path, e))?;
            println!(
                "{}",
                serde_json::json!({
                    "status": "template",
                    "spec": path.to_string_lossy(),
                    "tier": spec.tier.label(),
                    "tolerance": spec.tolerance.describe(),
                })
            );
            Ok(())
        }
        "render" | "assemble" => {
            let spec_path = args
                .value("spec")
                .ok_or_else(|| err(ErrorKind::Schema, "sheet needs --spec <file>"))?;
            let text = std::fs::read_to_string(spec_path)
                .map_err(|e| sf_render::path_err(ErrorKind::Io, Path::new(spec_path), e))?;
            let spec = parse_sheet_spec(&text)?;
            let report = if sub == "render" {
                render_sheet(&spec, &dir)?
            } else {
                assemble_sheet(&spec, &dir)?
            };
            let sheet_json = dir.join("sheet.json");
            let sheet_md = dir.join("sheet.md");
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "status": sub,
                    "title": report.title,
                    "tier": report.tier.label(),
                    "tolerance": report.tolerance.describe(),
                    "entries": report.entries.len(),
                    "signed": report.signed,
                    "unsigned": report.unsigned,
                    "sheet_json": sheet_json.to_string_lossy(),
                    "sheet_md": sheet_md.to_string_lossy(),
                    "effects_note": report.effects_note,
                }))
                .map_err(|e| err(ErrorKind::Internal, format!("serialise sheet report: {e}")))?
            );
            eprintln!(
                "openforce: sheet {} — {} entries, {}/{} signed; {}",
                sub,
                report.entries.len(),
                report.signed,
                report.entries.len(),
                sheet_md.display()
            );
            Ok(())
        }
        other => Err(err(
            ErrorKind::Schema,
            format!("unknown sheet subcommand '{other}'; use render, assemble or template"),
        )),
    }
}

fn sheet_dir(args: &Args, cwd: &Path) -> R<PathBuf> {
    match args.value("dir") {
        Some(d) => rundir::resolve_in(cwd, d),
        None => rundir::run_root(cwd, args.value("run-dir"), "sheet"),
    }
}

/// A starter spec: the tier and tolerance are stated, the retail slot is empty (a fill-in), and
/// the entry names a mesh the owner points at.
pub fn starter_spec() -> ReviewSheetSpec {
    ReviewSheetSpec {
        schema: sf_render::REVIEW_SHEET_SCHEMA.to_string(),
        title: "P-axis review sheet".to_string(),
        tier: SheetTier::T2,
        tolerance: SheetTier::T2.default_tolerance(),
        entries: vec![SheetEntry {
            name: "example".to_string(),
            subject: "models".to_string(),
            width: 640,
            height: 480,
            object_mesh: Some(PathBuf::from("<path to a .msb>")),
            texture_root: Some(PathBuf::from("<path to texture/>")),
            retail: None,
            note: "the retail image is the owner's to supply".to_string(),
            ..SheetEntry::default()
        }],
    }
}
