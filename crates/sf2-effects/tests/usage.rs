// SPDX-License-Identifier: GPL-3.0-or-later
//! Usage test: which effects the game itself names — the database's unit effect records and the
//! campaign scripts' `EffectStart`/`EffectStop` actions — and whether each of them exists.
//!
//! Needs `SPELLFORCE2_INSTALL`. What it proves (`docs/spec/SF2-EFFECTS.md`, SF2-FX-USES):
//!
//! * every unit record's effect entries (`gfx/effects` paths on the shared parts list, slots 5, 16,
//!   52 and 53) resolve to an effect the corpus test parses;
//! * every effect a campaign script starts or stops by name resolves to one;
//! * how many of the corpus' effect files nothing names (the rest are reached through other
//!   effects, the editor sample or not at all).
//!
//! Run with `cargo test -p sf2-effects --test usage -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{install, mount};
use sf2_data::{Database, Value};

/// The chunk a unit record lives in (`0x232E`).
const CHUNK_UNIT: u16 = 9006;
/// Index of the parts list inside a unit's shared head (SF2-DB-UNITLAYOUT).
const SHARE_PARTS: usize = 20;
/// The effect slots `[rtsmuseum]`: 5 permanent, 16 weapon/projectile, 52 hit, 53 death.
const EFFECT_SLOTS: [u16; 4] = [5, 16, 52, 53];

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Str(text)) => text.clone(),
        _ => String::new(),
    }
}

fn number(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::U32(v)) => *v,
        Some(Value::U16(v)) => u32::from(*v),
        Some(Value::U8(v)) => u32::from(*v),
        _ => 0,
    }
}

/// The `(slot, path)` pairs of a unit record.
fn parts_of(fields: &[Value]) -> Vec<(u16, String)> {
    let Some(Value::Group(inner)) = fields.first() else {
        return Vec::new();
    };
    let Some(Value::List(parts)) = inner.get(SHARE_PARTS) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in parts {
        let slot = number(part.get(1)) as u16;
        let path = text(part.get(3));
        if !path.is_empty() {
            out.push((slot, path));
        }
    }
    out
}

/// Every effect file of the mount: its key and its lower-case base name.
#[derive(Default)]
struct Effects {
    keys: BTreeSet<String>,
    by_name: BTreeMap<String, String>,
}

impl Effects {
    fn add(&mut self, key: &str) {
        let lower = key.to_ascii_lowercase().replace('/', "\\");
        if let Some(base) = lower.rsplit('\\').next() {
            self.by_name
                .entry(base.to_string())
                .or_insert_with(|| lower.clone());
        }
        self.keys.insert(lower);
    }

    /// Whether an effect a record or script names exists, by path then by base name.
    fn has(&self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase().replace('/', "\\");
        if self.keys.contains(&lower) {
            return true;
        }
        let with_extension = if lower.ends_with(".xml") {
            lower.clone()
        } else {
            format!("{lower}.xml")
        };
        let base = with_extension
            .rsplit('\\')
            .next()
            .unwrap_or(&with_extension);
        self.by_name.contains_key(base)
    }
}

#[test]
fn the_database_and_the_scripts_name_effects_that_exist() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: usage test skipped");
        return;
    };
    let mount = mount(&install);

    let mut effects = Effects::default();
    for key in mount.keys() {
        if key.to_ascii_lowercase().ends_with(".xml")
            && key.to_ascii_lowercase().contains("gfx\\effects")
        {
            effects.add(key);
        }
    }
    println!("effect files in the mount: {}", effects.keys.len());

    // ---- the database's unit effect records ------------------------------------------------
    let mut units = 0usize;
    let mut records = 0usize;
    let mut slots: BTreeMap<u16, usize> = BTreeMap::new();
    let mut named: BTreeSet<String> = BTreeSet::new();
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    let mut databases = 0usize;
    for name in [
        "base/data/gamedata.cff",
        "addon1/data/gamedata.cff",
        "addon2/data/gamedata.cff",
    ] {
        let Ok(bytes) = mount.read(name) else {
            continue;
        };
        let Ok(db) = Database::from_bytes(&bytes) else {
            println!("{name}: does not decode");
            continue;
        };
        databases += 1;
        let Some(unit_records) = db.records(CHUNK_UNIT) else {
            println!("{name}: chunk {CHUNK_UNIT} not decoded");
            continue;
        };
        for record in unit_records {
            units += 1;
            for (slot, path) in parts_of(&record.fields) {
                if !(path.contains("gfx/effects") || path.contains("gfx\\effects")) {
                    continue;
                }
                records += 1;
                *slots.entry(slot).or_default() += 1;
                if !EFFECT_SLOTS.contains(&slot) {
                    println!("unit effect on a slot [rtsmuseum] does not name: {slot} {path}");
                }
                named.insert(path.to_ascii_lowercase().replace('/', "\\"));
                if !effects.has(&path) {
                    *missing.entry(path).or_default() += 1;
                }
            }
        }
    }
    println!(
        "\ndatabase: {databases} databases, {units} unit records, {records} effect records, \
         {} distinct effect files",
        named.len()
    );
    println!("   slots:");
    for (slot, count) in &slots {
        println!("      {count:>6}  slot {slot}");
    }
    for (path, count) in &missing {
        println!("   missing {count:>4}  {path}");
    }

    // ---- the campaign scripts' effect actions ----------------------------------------------
    // `gdsactionsfx.lua` defines 43 actions; four of them start an effect, two stop one:
    //   EffectStart {Tag, File} / EffectStartAtEntityPosition / EffectStartAddon1 /
    //   EffectStartAtEntityPositionAddon1 / EffectStop {Tag}
    // The name is the `File` argument, which a map script usually passes as a variable bound a few
    // lines above.
    let mut scripts = 0usize;
    let mut calls = 0usize;
    let mut call_files: BTreeSet<String> = BTreeSet::new();
    let mut script_named: BTreeSet<String> = BTreeSet::new();
    let mut script_missing: BTreeSet<String> = BTreeSet::new();
    for key in mount.keys() {
        let lower = key.to_ascii_lowercase();
        if !lower.ends_with(".lua") {
            continue;
        }
        let Ok(bytes) = mount.read(key) else {
            continue;
        };
        scripts += 1;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for (file, name) in effect_calls(text) {
            calls += 1;
            call_files.insert(key.to_string());
            if effects.has(&name) {
                script_named.insert(name);
            } else {
                script_missing.insert(name);
            }
            let _ = file;
        }
    }
    println!(
        "\nscripts: {scripts} lua files, {calls} effect action call sites in {} files",
        call_files.len()
    );
    println!("   names that resolve: {}", script_named.len());
    for name in &script_named {
        println!("      {name}");
    }
    for name in &script_missing {
        println!("   name that does not resolve: {name}");
    }

    // ---- how much of the corpus nothing names ----------------------------------------------
    println!(
        "\neffects named by the database: {} of {} files",
        named.len(),
        effects.keys.len()
    );

    assert!(databases > 0, "no database decoded");
    assert!(units > 0, "no unit record");
    assert!(
        missing.is_empty(),
        "{} database effect records name a file that does not exist: {missing:?}",
        missing.values().sum::<usize>()
    );
    assert!(calls > 0, "no effect action call site found");
    assert!(
        script_missing.is_empty(),
        "script effects that do not resolve: {script_missing:?}"
    );
}

/// The effect names a lua file's `EffectStart`/`EffectStop` calls pass, resolving a `File = name`
/// variable to the literal the same file binds it to. Comments are blanked first: retail scripts
/// keep whole commented-out events around, and one of them names a developer's test effect that
/// was never shipped (`EffectMichaTest` in `p310_uram_gor/cutscenetor.lua`).
fn effect_calls(text: &str) -> Vec<(String, String)> {
    let text = without_comments(text);
    let mut out = Vec::new();
    for (at, action) in action_sites(&text) {
        let Some(file) = file_argument(&text, at) else {
            continue;
        };
        let name = if file.starts_with('"') {
            unquote(&file)
        } else {
            // `File = effectName` — the value is bound as `effectName = "..."` somewhere above.
            let mut found = None;
            for line in text.lines() {
                let line = line.trim();
                if let Some((lhs, rhs)) = line.split_once('=') {
                    if lhs.trim().trim_start_matches("local ").trim() == file.trim() {
                        found = actual_literal(rhs.trim());
                    }
                }
            }
            match found {
                Some(literal) => literal,
                None => continue,
            }
        };
        out.push((action, name));
    }
    out
}

/// The text with every `--` comment blanked out, byte offsets preserved.
fn without_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes.get(at) == Some(&b'-') && bytes.get(at + 1) == Some(&b'-') {
            // A block comment `--[[ … ]]` ends at `]]`, a line comment at the newline.
            let block = bytes.get(at + 2) == Some(&b'[') && bytes.get(at + 3) == Some(&b'[');
            let mut end = at;
            if block {
                while end < bytes.len() {
                    if bytes.get(end) == Some(&b']') && bytes.get(end + 1) == Some(&b']') {
                        end += 2;
                        break;
                    }
                    end += 1;
                }
            } else {
                while end < bytes.len() && bytes.get(end) != Some(&b'\n') {
                    end += 1;
                }
            }
            for byte in out.iter_mut().take(end.min(bytes.len())).skip(at) {
                *byte = b' ';
            }
            at = end;
            continue;
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Every `EffectStart…`/`EffectStop` action name in the text, with its byte offset.
fn action_sites(text: &str) -> Vec<(usize, String)> {
    let actions = [
        "EffectStartAtEntityPositionAddon1",
        "EffectStartAtEntityPosition",
        "EffectStartAddon1",
        "EffectStart",
        "EffectStop",
    ];
    let mut out = Vec::new();
    for action in actions {
        for (at, _) in text.match_indices(action) {
            // Only a call: the name is followed by space/tab and then `{`.
            if text[at + action.len()..].trim_start().starts_with('{') {
                out.push((at, action.to_string()));
            }
        }
    }
    out.sort();
    out
}

/// The text after `File =` inside the call's table, up to the first comma or closing brace.
fn file_argument(text: &str, at: usize) -> Option<String> {
    let window = &text[at..text.len().min(at + 2000)];
    let start = window.find("File")?;
    let after = &window[start + 4..];
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let mut value = String::new();
    let mut quoted = false;
    for ch in after.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                value.push(ch);
            }
            ',' | '}' | '\n' if !quoted => break,
            _ => value.push(ch),
        }
    }
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// `"a/b.xml"` → `a/b.xml`.
fn unquote(literal: &str) -> String {
    literal.trim().trim_matches('"').to_string()
}

/// The literal of an assignment's right-hand side: `"base/gfx/effects/x.xml"` →
/// `base/gfx/effects/x.xml`; a concatenation or a call is not a literal and gives `None`.
fn actual_literal(rhs: &str) -> Option<String> {
    let rhs = rhs.trim();
    let rhs = rhs.strip_suffix(';').unwrap_or(rhs).trim();
    if rhs.starts_with('"') && rhs.ends_with('"') && rhs.matches('"').count() == 2 {
        Some(unquote(rhs))
    } else {
        None
    }
}
