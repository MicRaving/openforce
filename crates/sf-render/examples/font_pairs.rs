// SPDX-License-Identifier: GPL-3.0-or-later
//! The plain/outline sheet pair census: for every `font_fonttable_<size>` sheet and its
//! `_outline` sibling, how far the two sheets' cell records agree, and what the two rules
//! (the plain sheet's advance, or the larger of the two) would make of a few labels. Read-only;
//! the numbers in `docs/spec/UI-01.md` UI-01-236 come from this run.
//!
//! ```text
//! cargo run -p sf-render --example font_pairs -- <corpus_root>
//! # <corpus_root> defaults to %SPELLFORCE_CORPUS%, then game_data\unpacked.
//! ```

use std::path::{Path, PathBuf};

use sf_render::font::FontTable;

/// Labels whose width the two rules disagree on, in texels.
const LABELS: [&str; 6] = [
    "SpellForce",
    "Screen resolution",
    "1024x768",
    "1366x768",
    "Welcome to Eo",
    "Experience",
];

fn corpus_root() -> Option<PathBuf> {
    let arg = std::env::args().nth(1).filter(|a| !a.is_empty());
    if let Some(path) = arg {
        return Path::new(&path).is_dir().then_some(PathBuf::from(path));
    }
    let from_env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    from_env.or_else(|| {
        let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
        known.is_dir().then_some(known)
    })
}

/// The plain sheets (no `_outline`, no `_neg`), in a deterministic order.
fn plain_sheets(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root.join("texture"))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
                .filter(|name| {
                    name.starts_with("font_fonttable_")
                        && name.ends_with(".tga")
                        && !name.contains("_outline")
                        && !name.contains("_neg")
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// `font_fonttable_0512_14px_l9` -> (`font_fonttable_0512_14px`, `l9`).
fn split_stem(stem: &str) -> (String, String) {
    match stem.rsplit_once('_') {
        Some((base, layer)) if layer.starts_with('l') => (base.to_string(), layer.to_string()),
        _ => (stem.to_string(), String::new()),
    }
}

fn width(table: &FontTable, text: &str) -> u32 {
    table.measure(text.as_bytes()).width
}

fn main() {
    let Some(root) = corpus_root() else {
        println!("skip: no corpus root (pass one as argv[1] or set SPELLFORCE_CORPUS)");
        return;
    };
    println!("font sheet pairs over {}", root.display());
    let texture = root.join("texture");
    for plain_name in plain_sheets(&root) {
        let stem = plain_name.trim_end_matches(".tga");
        let (base, layer) = split_stem(stem);
        let outline_name = format!("{base}_outline_{layer}.tga");
        let (Ok(plain_bytes), Ok(outline_bytes)) = (
            std::fs::read(texture.join(&plain_name)),
            std::fs::read(texture.join(&outline_name)),
        ) else {
            println!("  {base:38} no outline sibling");
            continue;
        };
        let (Ok(plain), Ok(outline)) = (
            FontTable::from_tga(&plain_bytes),
            FontTable::from_tga(&outline_bytes),
        ) else {
            println!("  {base:38} unreadable pair");
            continue;
        };
        let mut advance_differ = 0usize;
        let mut outline_wider = 0usize;
        let mut outline_narrower = 0usize;
        let mut box_differ = 0usize;
        let mut outline_only = Vec::new();
        for code in 0x20u8..=0xFF {
            match (plain.glyph(code), outline.glyph(code)) {
                (Some(a), Some(b)) => {
                    if a.advance != b.advance {
                        advance_differ += 1;
                        if b.advance > a.advance {
                            outline_wider += 1;
                        } else {
                            outline_narrower += 1;
                        }
                    }
                    if a.ink != b.ink {
                        box_differ += 1;
                    }
                }
                (None, Some(_)) => outline_only.push(format!("0x{code:02X}")),
                _ => {}
            }
        }
        print!(
            "  {base:38} cell={:2} cells={:3}/{:3} advance-differs={advance_differ:3} \
             (wider {outline_wider:3}, narrower {outline_narrower:3}) box-differs={box_differ:3}",
            plain.cell(),
            plain.present(),
            outline.present()
        );
        if !outline_only.is_empty() {
            print!(" outline-only cells {}", outline_only.join(","));
        }
        println!();
        for label in LABELS {
            let plain_width = width(&plain, label);
            let max_width: u32 = label
                .bytes()
                .map(|code| {
                    u32::from(
                        plain
                            .glyph(code)
                            .map_or(0, |g| g.advance)
                            .max(outline.glyph(code).map_or(0, |g| g.advance)),
                    )
                })
                .sum();
            if plain_width != max_width {
                println!("      {label:20} plain {plain_width:4}  larger-of-the-two {max_width:4}");
            }
        }
    }
}
