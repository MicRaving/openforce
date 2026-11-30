// SPDX-License-Identifier: GPL-3.0-or-later
//! The font-table census over a corpus root - the measurement behind
//! `evidence/wave-y-13-fonts.md`, runnable by anyone with an installation.
//!
//! Read-only: it decodes every `font_*.tga` under `<corpus>\texture`, reads each table with the
//! shipped reader, and prints value / denominator / population. It writes nothing.
//!
//! ```text
//! cargo run -p sf-render --example font_census -- <corpus_root>
//! # <corpus_root> defaults to %SPELLFORCE_CORPUS%, then game_data\unpacked.
//! ```

use std::path::{Path, PathBuf};

use sf_render::font::{BarRow, FontTable, GLYPHS};

fn corpus_root() -> Option<PathBuf> {
    let arg = std::env::args().nth(1).filter(|a| !a.is_empty());
    if let Some(a) = arg {
        let path = PathBuf::from(a);
        return path.is_dir().then_some(path);
    }
    let from_env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if from_env.is_some() {
        return from_env;
    }
    let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then_some(known)
}

/// Every `font_*.tga` directly under `texture`, in a deterministic order.
fn sheets(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root.join("texture"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("font_") && name.ends_with(".tga"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn main() {
    let Some(root) = corpus_root() else {
        println!("skip: no corpus root (pass one as argv[1] or set SPELLFORCE_CORPUS)");
        return;
    };
    println!("font table census over {}", root.display());
    let mut read = 0usize;
    let mut band_last = 0usize;
    let mut above_last = 0usize;
    let mut cells = 0usize;
    let mut bars = 0usize;
    let mut failures = 0usize;
    for path in sheets(&root) {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<unnamed>")
            .to_string();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(problem) => {
                println!("  {name}: unreadable ({problem})");
                failures += 1;
                continue;
            }
        };
        match FontTable::from_tga(&bytes) {
            Ok(table) => {
                read += 1;
                match table.bar_row() {
                    BarRow::BandLast => band_last += 1,
                    BarRow::AboveBandLast => above_last += 1,
                }
                cells += GLYPHS;
                bars += usize::from(table.present());
                let mut worst = 0u32;
                for glyph in table.glyphs().filter(|g| g.column < 2 && g.row < 2) {
                    worst = worst.max(u32::from(glyph.advance));
                }
                println!(
                    "  {name:46} {}x{} cell={:2} {:20} glyphs={:3}/{GLYPHS} line={:2} \
                     step={:2} pen={:2} width(SpellForce)={:3} fallback={:2}",
                    table.sheet(),
                    table.sheet(),
                    table.cell(),
                    table.bar_row().label(),
                    table.present(),
                    table.line_height(),
                    table.line_step(),
                    table.baseline_row(),
                    table.measure(b"SpellForce").width,
                    table.fallback(),
                );
                let _ = worst;
            }
            Err(problem) => {
                println!("  {name}: refused ({problem})");
                failures += 1;
            }
        }
    }
    println!(
        "\nsheets read {read} / {} files, {failures} refused; advance bars {bars} / {cells} cells; \
         bar row: {band_last} band-last, {above_last} above-band-last",
        read + failures
    );
    println!(
        "line step = the face's lowest painted row (the bar row on every shipped face); baseline \
         row = the bar's row inside the cell"
    );
}
