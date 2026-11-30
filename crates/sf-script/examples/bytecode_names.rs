// SPDX-License-Identifier: GPL-3.0-or-later
//! Secondary cross-check (WP-07): do the **shipped compiled chunks** call the same register
//! names as the loose sources the primary census reads?
//!
//! The primary census ([`observe_arity`]) parses the 10,523 loose `.lua` sources. Retail does
//! not run those: it runs the compiled Lua 4.0 chunks inside the install's PAK archives
//! (WP-06 T6.6). This example reads those chunks with `sf-io`, undumps them with `sf-lua`,
//! and collects which register names their global/method/dotted accesses reference. It then
//! compares that **name** population with the loose census.
//!
//! It compares **names only**, not argument counts: recovering an argument count from
//! bytecode needs the stack depth at each `OP_CALL`, which means reconstructing the compiler's
//! stack through control flow - not cheap, and deferred. A name that the loose sources call
//! and the shipped chunks never reference (or vice versa) is the signal this run can give.
//!
//! Run it from the repository root `Rust/`:
//!
//! ```text
//!     cargo run -p sf-script --example bytecode_names --release
//! ```
//!
//! It reads the installation named by `%SPELLFORCE_INSTALL%` (default:
//! `..\game_data\gamefiles_shard`). Population and read semantics are printed with the numbers.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use sf_lua::bcexec::{OP_GETDOTTED, OP_GETGLOBAL, OP_PUSHSELF, OP_SETGLOBAL};
use sf_lua::bytecode::BcProto;
use sf_script::observed_table::OBSERVED_ARITY;
use sf_script::surface::SURFACE;
use sf_script::NameIndex;

fn main() {
    let install = install_root();
    if !install.is_dir() {
        eprintln!(
            "install not found: {}\n  set SPELLFORCE_INSTALL",
            install.display()
        );
        std::process::exit(2);
    }

    let index = NameIndex::register();
    let mut paks: Vec<PathBuf> = Vec::new();
    collect_ext(&install, "pak", &mut paks, 0);
    paks.sort();

    // One census per distinct stored path, as `sfkit verify luac` does: duplicates across the
    // shard's copies would otherwise double every number.
    let mut seen: HashSet<String> = HashSet::new();
    let mut chunks = 0usize;
    let mut referenced: BTreeSet<&'static str> = BTreeSet::new();
    let mut undump_failures = 0usize;
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            let lower = stored.to_ascii_lowercase();
            if !lower.ends_with(".lua") && !lower.ends_with(".luac") {
                continue;
            }
            if !seen.insert(lower) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                continue;
            };
            let compiled = data
                .get(..5)
                .map(|head| head == [0x1b, 0x4c, 0x75, 0x61, 0x40])
                .unwrap_or(false);
            if !compiled {
                continue;
            }
            match sf_lua::undump(&format!("pak `{stored}'"), data) {
                Ok(proto) => {
                    chunks += 1;
                    collect_names(&proto, &index, &mut referenced);
                }
                Err(_) => undump_failures += 1,
            }
        }
    }

    let loose: BTreeSet<&'static str> = SURFACE
        .iter()
        .zip(OBSERVED_ARITY.iter())
        .filter(|(_, arity)| arity.is_observed())
        .map(|(entry, _)| entry.name)
        .collect();

    let only_loose: Vec<&&str> = loose.difference(&referenced).collect();
    let only_bytecode: Vec<&&str> = referenced.difference(&loose).collect();
    let both = loose.intersection(&referenced).count();

    println!("install:              {}", install.display());
    println!("distinct compiled chunks: {chunks} (undump failures {undump_failures})");
    println!(
        "register names with a call site in the loose sources: {}",
        loose.len()
    );
    println!(
        "register names referenced by the shipped chunks:      {}",
        referenced.len()
    );
    println!("  in both: {both}");
    println!("  loose only ({}): {:?}", only_loose.len(), only_loose);
    println!(
        "  shipped only ({}): {:?}",
        only_bytecode.len(),
        only_bytecode
    );
    println!(
        "read semantics: names only (global reads/writes, dotted reads, method calls), one per distinct stored path; argument counts are NOT compared (needs stack reconstruction)"
    );
}

/// Resolve the installation: `%SPELLFORCE_INSTALL%`, else `..\game_data\gamefiles_shard`.
fn install_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..\\..\\..\\game_data\\gamefiles_shard")
}

fn collect_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_ext(&path, ext, out, depth.saturating_add(1));
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// Collect the register names a proto (and its nested protos) reference through a global read
/// or write, a dotted read, or a method call.
fn collect_names(proto: &BcProto, index: &NameIndex, out: &mut BTreeSet<&'static str>) {
    for word in proto.code.iter() {
        let opcode = word & 0x3f;
        if !matches!(
            opcode,
            OP_GETGLOBAL | OP_SETGLOBAL | OP_GETDOTTED | OP_PUSHSELF
        ) {
            continue;
        }
        let k = (word >> 6) as usize;
        if let Some(Some(bytes)) = proto.kstr.get(k) {
            if let Some(entry) = index.get(bytes) {
                out.insert(entry.name);
            }
        }
    }
    for sub in proto.kproto.iter() {
        collect_names(sub, index, out);
    }
}
