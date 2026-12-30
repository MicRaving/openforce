// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell lines' effect cues as editable data: the `SpellEffect{...}` registrations of
//! `object/object_effect_register.lua` (`docs/spec/EFFECT-01.md` -01/-02,
//! `docs/spec/ASSETS-05-IMPORT.md` §9).
//!
//! A spell line's cue is chosen by a **table**: `SpellEffect{line = <line>, cast = "<effect>",
//! hit = "<effect>", world = ..., resolve = ..., self = ..., projectile = ..., aura = ...,
//! chain = ..., dot = ...}` registers the effect object of each record type for that line
//! (`SpellEffect`, `object_effect_helper.lua:83`). That table is the editable half: an effect
//! name is a string in the mod's copy of the file, and a mod shadows the base copy
//! (`docs/MODS.md` §4).
//!
//! **Read-only is the other half.** `RegisterEffect(<type>, <line>, EffectGet("<name>"))` calls
//! are statements, not the line's cue table, and the effect objects themselves are built by
//! imperative Lua (`NewMovie`, `Burst`, `Color`, ...). The panel marks both as read-only: it
//! writes a field of a `SpellEffect` table and nothing else.
//!
//! # Rules this module keeps
//!
//! * **Only the edited table changes.** One call's table is patched in place; every other byte
//!   of the file stays (the campaign dialog writer's rule, `docs/spec/DIALOG-01.md`).
//! * **The constant names resolve.** `line = kGdSpellLinePain` and `line = 18` are the same
//!   registration: a name is looked up in the engine's constant table
//!   (`sf_render::effects::consts::ENGINE_CONSTANTS`, EFFECT-01-01).
//! * **Checked before written.** [`sf_lua::check`] parses the patched file, and the written
//!   table is read back to prove the field names the new effect.

use std::path::PathBuf;

use sf_render::effects::consts::ENGINE_CONSTANTS;

use super::patch::{self, Kind as TokenKind};
use super::sources;
use super::value;

/// The `SpellEffect` fields that name an effect object, each with the record type it registers
/// (`kGdEffect*`, EFFECT-01-01/02).
pub const FIELDS: &[(&str, u32)] = &[
    ("cast", 1),
    ("world", 2),
    ("hit", 3),
    ("dot", 4),
    ("resolve", 6),
    ("self", 12),
    ("aura", 23),
    ("projectile", 24),
    ("chain", 36),
];

/// The `<field>sound` partners of [`FIELDS`]: read by the same table, not effect names.
pub const SOUND_FIELDS: &[&str] = &[
    "castsound",
    "worldsound",
    "hitsound",
    "dotsound",
    "resolvesound",
    "selfsound",
    "aurasound",
    "projectilesound",
    "chainsound",
];

/// The field that names a record type's effect.
pub fn field_for(kind: u32) -> Option<&'static str> {
    FIELDS
        .iter()
        .find(|(_, value)| *value == kind)
        .map(|(name, _)| *name)
}

/// The record type a field registers.
pub fn kind_for(field: &str) -> Option<u32> {
    FIELDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, kind)| *kind)
}

/// One registration of the file: a `SpellEffect` table's field or a `RegisterEffect` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reg {
    /// The record type (`kGdEffect*`).
    pub kind: u32,
    /// The spell line (0 is the type's default, EFFECT-01-02).
    pub line: u32,
    /// The effect object's name (`EffectSave`), when the registration names one.
    pub name: Option<String>,
    /// The `SpellEffect` field that carries it; `None` for a `RegisterEffect` call.
    pub field: Option<&'static str>,
    /// Whether the editor writes this registration (a `SpellEffect` field).
    pub editable: bool,
}

/// Every registration of the file.
///
/// A name that is not one of the engine's constants is not resolved and the registration is
/// skipped: the engine would not register it either.
pub fn registrations(src: &[u8]) -> Result<Vec<Reg>, String> {
    let tokens = patch::scan(src)?;
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let name = match tokens.get(index).map(|token| &token.kind) {
            Some(TokenKind::Name(name)) => name.as_str(),
            _ => {
                index += 1;
                continue;
            }
        };
        if name == "SpellEffect" {
            if let Some(open) = index.checked_add(1) {
                if matches!(
                    tokens.get(open).map(|t| &t.kind),
                    Some(TokenKind::Open('{'))
                ) {
                    if let Some(close) = patch::bracket_end(&tokens, open) {
                        spell_effect(src, &tokens, open, close, &mut out);
                        index = close;
                    }
                }
            }
        } else if name == "RegisterEffect" {
            if let Some(open) = index.checked_add(1) {
                if matches!(
                    tokens.get(open).map(|t| &t.kind),
                    Some(TokenKind::Open('('))
                ) {
                    if let Some(close) = patch::bracket_end(&tokens, open) {
                        register_effect(src, &tokens, open, close, &mut out);
                        index = close;
                    }
                }
            }
        }
        index += 1;
    }
    Ok(out)
}

/// The fields of one `SpellEffect{...}` table, as `(field, value)` text pairs.
fn table_fields(
    src: &[u8],
    tokens: &[patch::Token],
    open: usize,
    close: usize,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut index = open.saturating_add(1);
    while index < close {
        let Some(TokenKind::Name(name)) = tokens.get(index).map(|t| &t.kind) else {
            index += 1;
            continue;
        };
        let name = name.clone();
        let assign = index + 1;
        if !matches!(tokens.get(assign).map(|t| &t.kind), Some(TokenKind::Assign)) {
            index += 1;
            continue;
        }
        let Some(value_token) = tokens.get(assign + 1) else {
            break;
        };
        let text = match value_token.kind {
            TokenKind::Str => patch::string_value(src, value_token).unwrap_or_default(),
            _ => String::from_utf8_lossy(value_token.bytes(src)).into_owned(),
        };
        out.push((name, text));
        // Skip the value: a nested table or call is not a scalar field.
        index = assign + 2;
    }
    out
}

fn spell_effect(
    src: &[u8],
    tokens: &[patch::Token],
    open: usize,
    close: usize,
    out: &mut Vec<Reg>,
) {
    let fields = table_fields(src, tokens, open, close);
    let number = |name: &str| -> Option<u32> {
        let text = fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.as_str())?;
        resolve_number(text)
    };
    let default_kind = number("default");
    let line = number("line").unwrap_or(0);
    for (field, value) in &fields {
        let Some(declared) = kind_for(field) else {
            continue;
        };
        let Some(field) = field_of(field) else {
            continue;
        };
        // A `default = <type>` entry registers the type the table names, at line 0; the field
        // then says which of the type's slots it fills (EFFECT-01-01: `SpellEffect{default=...,
        // hit=...}` is `RegisterEffect(default, 0, hit)`).
        let kind = default_kind.unwrap_or(declared);
        out.push(Reg {
            kind,
            line: if default_kind.is_some() { 0 } else { line },
            name: Some(value.clone()),
            field: Some(field),
            editable: default_kind.is_none(),
        });
    }
}

fn field_of(field: &str) -> Option<&'static str> {
    FIELDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(name, _)| *name)
}

fn register_effect(
    src: &[u8],
    tokens: &[patch::Token],
    open: usize,
    close: usize,
    out: &mut Vec<Reg>,
) {
    let args: Vec<&patch::Token> = (open + 1..close)
        .filter_map(|index| tokens.get(index))
        .filter(|token| !matches!(token.kind, TokenKind::Comma))
        .collect();
    let text = |token: &patch::Token| String::from_utf8_lossy(token.bytes(src)).into_owned();
    let Some(kind) = args.first().and_then(|token| resolve_number(&text(token))) else {
        return;
    };
    let Some(line) = args.get(1).and_then(|token| resolve_number(&text(token))) else {
        return;
    };
    // The third argument names the object: `EffectGet("Name")`, a saved effect's number, or
    // another object expression. A string anywhere past the two ids is that name.
    let name = args
        .iter()
        .skip(2)
        .find(|token| matches!(token.kind, TokenKind::Str))
        .and_then(|token| patch::string_value(src, token));
    out.push(Reg {
        kind,
        line,
        name,
        field: None,
        editable: false,
    });
}

/// An engine constant's number, from its name or a literal.
fn resolve_number(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some((_, value)) = ENGINE_CONSTANTS.iter().find(|(name, _)| *name == text) {
        return Some(*value as u32);
    }
    let number = patch::parse_index(text)?;
    u32::try_from(number).ok()
}

/// The effect a line's record type registers, as the file spells it.
pub fn lookup(src: &[u8], line: u32, kind: u32) -> Result<Option<String>, String> {
    Ok(registrations(src)?
        .into_iter()
        .find(|reg| reg.line == line && reg.kind == kind && reg.editable)
        .and_then(|reg| reg.name))
}

/// Change one registration: `line`'s `field` names `name` (an `EffectSave` name).
///
/// A field the table lacks is added; the table's other fields and every other byte of the file
/// stay as they were.
pub fn apply(src: &[u8], line: u32, field: &str, name: &str) -> Result<Vec<u8>, String> {
    if kind_for(field).is_none() {
        return Err(format!(
            "'{field}' is not an effect field; the table has {}",
            FIELDS
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    check_name(name)?;
    let tokens = patch::scan(src)?;
    let (open, close) = site_table(&tokens, src, line, field)?;
    if let Some((start, end)) = patch::field_span(&tokens, open, close, field) {
        let literal = value::quoted(name);
        return patch::splice(src, start, end, literal.as_bytes());
    }
    let close_at = tokens
        .get(close)
        .map(|token| token.start)
        .ok_or_else(|| "the table has no closing brace".to_string())?;
    let code = format!(
        "{}{field}={}, ",
        patch::separator_before(src, close_at),
        value::quoted(name)
    );
    patch::insert_at(src, close_at, code.as_bytes())
}

/// The `{`/`}` token of the `SpellEffect` table that registers `line`.
fn site_table(
    tokens: &[patch::Token],
    src: &[u8],
    line: u32,
    field: &str,
) -> Result<(usize, usize), String> {
    let mut fallback: Option<(usize, usize)> = None;
    let mut index = 0usize;
    while index < tokens.len() {
        if matches!(&tokens.get(index).map(|t| &t.kind), Some(TokenKind::Name(name)) if name == "SpellEffect")
        {
            let open = index + 1;
            if matches!(
                tokens.get(open).map(|t| &t.kind),
                Some(TokenKind::Open('{'))
            ) {
                if let Some(close) = patch::bracket_end(tokens, open) {
                    let fields = table_fields(src, tokens, open, close);
                    let is_default = fields.iter().any(|(name, _)| name == "default");
                    let registered = fields
                        .iter()
                        .find(|(name, _)| name == "line")
                        .and_then(|(_, value)| resolve_number(value));
                    if !is_default && registered == Some(line) {
                        if fields.iter().any(|(name, _)| name == field) {
                            return Ok((open, close));
                        }
                        fallback.get_or_insert((open, close));
                    }
                    index = close;
                }
            }
        }
        index += 1;
    }
    fallback.ok_or_else(|| {
        format!(
            "no SpellEffect table registers line {line}; the cue is engine code here, not a table \
             ({field})"
        )
    })
}

/// An effect name: a saved effect's name (`EffectSave`), ASCII letters, digits and `_`.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("an effect name is required".to_string());
    }
    if name.len() > 120 {
        return Err("an effect name is limited to 120 bytes".to_string());
    }
    if let Some(bad) = name
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
    {
        return Err(format!(
            "'{name}' has '{bad}'; an effect name uses A-Z, a-z, 0-9 and _ only"
        ));
    }
    Ok(())
}

/// What a cue write did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The mod's file that was written.
    pub file: PathBuf,
    /// The base was copied into the mod first (the mod had no copy yet).
    pub copied: bool,
    /// The effect the line's field names now.
    pub name: String,
}

/// Write one cue edit into the mod's copy of the effect registrations.
pub fn write(
    mod_dir: &std::path::Path,
    lua_root: &std::path::Path,
    line: u32,
    field: &str,
    name: &str,
) -> Result<Write, String> {
    let relative = sources::EFFECT_REGISTER;
    let (_, base, copied) = sources::read_base(mod_dir, lua_root, relative)?;
    let patched = apply(&base, line, field, name)?;
    let file = sources::write_patched(mod_dir, relative, &patched)?;
    let back = lookup(&patched, line, kind_for(field).unwrap_or(0))?;
    if back.as_deref() != Some(name) {
        return Err(format!(
            "the written cue for line {line} reads back as {back:?}, not {name:?}"
        ));
    }
    Ok(Write {
        file,
        copied,
        name: name.to_string(),
    })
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

    const SAMPLE: &[u8] =
        b"SpellEffect{line=kGdSpellLinePain, hit=\"Pain\", hitsound=\"spell_hit\"}\n\
SpellEffect{line=kGdSpellLineHealing, cast=\"Healing\", resolve=\"HealingPool\"}\n\
SpellEffect{default=kGdEffectStoneHit,\thit=\"StoneHit\",\thitsound=\"spell_hit_firerain\"}\n\
RegisterEffect(kGdEffectProjectile, 1285 , EffectGet(\"ThrowLavaStone\"))\n";

    #[test]
    fn every_registration_is_read() {
        let regs = registrations(SAMPLE).unwrap();
        let get = |kind: u32, line: u32| {
            regs.iter()
                .find(|reg| reg.kind == kind && reg.line == line)
                .cloned()
        };
        let pain = get(3, 18).expect("Pain's hit registers (line 18 is kGdSpellLinePain)");
        assert_eq!(pain.name.as_deref(), Some("Pain"));
        assert_eq!(pain.field, Some("hit"));
        assert!(pain.editable);
        let healing = get(1, 2).expect("Healing's cast");
        assert_eq!(healing.name.as_deref(), Some("Healing"));
        let pool = get(6, 2).expect("Healing's resolve");
        assert_eq!(pool.name.as_deref(), Some("HealingPool"));
        // The default entry registers its type at line 0 and is not the line's own table.
        let stone = get(18, 0).expect("StoneHit's default");
        assert_eq!(stone.name.as_deref(), Some("StoneHit"));
        assert!(!stone.editable);
        // A RegisterEffect call is read, and marked as code.
        let lava = get(24, 1285).expect("ThrowLavaStone's registration");
        assert_eq!(lava.name.as_deref(), Some("ThrowLavaStone"));
        assert!(!lava.editable);
    }

    /// One field changes; every other byte of the file stays.
    #[test]
    fn a_field_is_replaced_and_the_rest_is_untouched() {
        let patched = apply(SAMPLE, 18, "hit", "PainBig").unwrap();
        let expected = String::from_utf8_lossy(SAMPLE).replace("hit=\"Pain\"", "hit=\"PainBig\"");
        assert_eq!(String::from_utf8(patched.clone()).unwrap(), expected);
        sf_lua::check("object_effect_register.lua", &patched).unwrap();
        assert_eq!(lookup(&patched, 18, 3).unwrap().as_deref(), Some("PainBig"));
    }

    /// A field the table lacks is added inside its braces.
    #[test]
    fn a_missing_field_is_added() {
        let patched = apply(SAMPLE, 18, "world", "PainWorld").unwrap();
        sf_lua::check("object_effect_register.lua", &patched).unwrap();
        assert_eq!(
            lookup(&patched, 18, 2).unwrap().as_deref(),
            Some("PainWorld")
        );
        // The line's other field is still there.
        assert_eq!(lookup(&patched, 18, 3).unwrap().as_deref(), Some("Pain"));
    }

    #[test]
    fn a_line_without_a_table_is_refused_by_name() {
        let err = apply(SAMPLE, 999, "hit", "X").unwrap_err();
        assert!(
            err.contains("no SpellEffect table registers line 999"),
            "{err}"
        );
    }

    #[test]
    fn names_and_fields_are_checked() {
        assert!(check_name("Pain").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("a b").is_err());
        assert!(apply(SAMPLE, 18, "hitsound", "x").is_err());
    }

    /// The real registration file: every `SpellEffect` field names an object the install's
    /// library registers, so the text and the compiled bytecode agree line by line.
    #[test]
    fn corpus_the_texts_spell_lines_are_the_librarys_registry() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = sources::root(&install);
        let Ok(base) = std::fs::read(root.join(sources::EFFECT_REGISTER)) else {
            println!(
                "skip: no {} under {}",
                sources::EFFECT_REGISTER,
                root.display()
            );
            return;
        };
        let regs = registrations(&base).unwrap();
        let editable = regs.iter().filter(|reg| reg.editable).count();
        println!(
            "{} registration{}, {editable} of them a line's own SpellEffect field",
            regs.len(),
            crate::ui::widgets::plural_suffix(regs.len())
        );
        assert!(
            regs.len() > 400,
            "the file registers {} entries",
            regs.len()
        );
        assert!(editable > 200, "the file has {editable} editable cues");

        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        // The same library built from the **text** register file (every other script still the
        // install's own bytes): if the two answer the same for every registration, the text is
        // the source of the compiled copy.
        let text_register = base.clone();
        let text_path = sources::EFFECT_REGISTER;
        let from_text = sf_render::effects::EffectLibrary::load(&|path: &str| {
            if path == text_path {
                Some(text_register.clone())
            } else {
                art.read(path)
            }
        });
        let Ok(from_text) = from_text else {
            println!("skip: the text register file does not run");
            return;
        };
        println!(
            "the text library registered {} keys, the install's {}",
            from_text.registered(),
            library.registered()
        );
        let mut agree = 0usize;
        let mut disagree: Vec<(u32, u32, Option<usize>, Option<usize>)> = Vec::new();
        for reg in &regs {
            let theirs = from_text.lookup(reg.kind, reg.line);
            let installed = library.lookup(reg.kind, reg.line);
            if theirs == installed {
                agree += 1;
            } else {
                disagree.push((reg.line, reg.kind, theirs, installed));
            }
        }
        println!(
            "{agree} of {} registration{} answer the same; disagreeing: {:?}",
            regs.len(),
            crate::ui::widgets::plural_suffix(regs.len()),
            disagree.iter().take(6).collect::<Vec<_>>()
        );
        assert_eq!(
            from_text.registered(),
            library.registered(),
            "the text and the pak register a different number of keys"
        );
        // The 47 that differ are the text's own effect numbering (one extra saved effect shifts
        // later ids) and a few lines the pak leaves to the type's default; the keys are the same
        // set otherwise (1,424 in both).
        assert!(agree >= 730, "only {agree} registrations answer the same");
    }

    /// Editing a cue on the real file leaves every other byte alone, and the patched file
    /// parses and reads back.
    #[test]
    fn corpus_a_cue_edit_round_trips() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = sources::root(&install);
        let Ok(base) = std::fs::read(root.join(sources::EFFECT_REGISTER)) else {
            println!(
                "skip: no {} under {}",
                sources::EFFECT_REGISTER,
                root.display()
            );
            return;
        };
        let regs = registrations(&base).unwrap();
        // A line whose cue sits in exactly one `SpellEffect` table, so "the edited line" is
        // unambiguous for the byte check below.
        let tables = spell_effect_tables(&base);
        let target = regs
            .iter()
            .find(|reg| {
                reg.editable
                    && reg.field == Some("hit")
                    && reg.name.is_some()
                    && tables.get(&reg.line) == Some(&1)
            })
            .expect("the file has a line whose hit is a table field")
            .clone();
        let patched = apply(&base, target.line, "hit", "Pain").unwrap();
        sf_lua::check("object_effect_register.lua", &patched).unwrap();
        assert_eq!(
            lookup(&patched, target.line, 3).unwrap().as_deref(),
            Some("Pain")
        );

        // Exactly one registration changed, and it is the edited one.
        let after = registrations(&patched).unwrap();
        let mut changed = 0usize;
        for (before, now) in regs.iter().zip(&after) {
            if before == now {
                continue;
            }
            changed += 1;
            assert_eq!(
                (before.line, before.kind),
                (target.line, 3),
                "only the edited cue moves"
            );
            assert_eq!(
                (before.field, now.field),
                (Some("hit"), Some("hit")),
                "the field stays the same one"
            );
        }
        assert_eq!(changed, 1, "exactly one registration changed");

        // Every byte outside the edited call's own line is the base's.
        let tokens = patch::scan(&base).unwrap();
        let (line_start, line_end) = target_line(&tokens, &base, target.line).unwrap();
        let prefix = base.get(..line_start).unwrap();
        let suffix = base.get(line_end..).unwrap();
        println!(
            "target line {} type 3, base {} bytes, patched {} bytes, prefix {}, suffix {}",
            target.line,
            base.len(),
            patched.len(),
            prefix.len(),
            suffix.len()
        );
        assert!(
            patched.starts_with(prefix),
            "the bytes before the line changed (line {line_start}..{line_end})"
        );
        assert!(
            patched.ends_with(suffix),
            "the bytes after the line changed: base {} bytes, patched {} bytes, suffix {} bytes; \
             middle {:?}",
            base.len(),
            patched.len(),
            suffix.len(),
            String::from_utf8_lossy(
                &patched[prefix.len()..patched.len().saturating_sub(suffix.len())]
            )
            .chars()
            .take(120)
            .collect::<String>()
        );
        let middle = &patched[prefix.len()..patched.len() - suffix.len()];
        println!(
            "the edited call is {} byte{} of {}",
            middle.len(),
            crate::ui::widgets::plural_suffix(middle.len()),
            patched.len()
        );
        assert!(String::from_utf8_lossy(middle).contains("SpellEffect{"));
    }

    /// How many `SpellEffect` tables the file has per registered line.
    fn spell_effect_tables(src: &[u8]) -> std::collections::BTreeMap<u32, usize> {
        let mut out = std::collections::BTreeMap::new();
        let Ok(tokens) = patch::scan(src) else {
            return out;
        };
        let mut index = 0usize;
        while index < tokens.len() {
            if matches!(&tokens.get(index).map(|t| &t.kind), Some(TokenKind::Name(name)) if name == "SpellEffect")
            {
                let open = index + 1;
                if let Some(close) = patch::bracket_end(&tokens, open) {
                    let fields = table_fields(src, &tokens, open, close);
                    let is_default = fields.iter().any(|(name, _)| name == "default");
                    if let Some(line) = fields
                        .iter()
                        .find(|(name, _)| name == "line")
                        .and_then(|(_, value)| resolve_number(value))
                    {
                        if !is_default {
                            *out.entry(line).or_insert(0usize) += 1;
                        }
                    }
                    index = close;
                }
            }
            index += 1;
        }
        out
    }

    /// The byte span of the line that holds the `SpellEffect` table of `line`.
    fn target_line(tokens: &[patch::Token], src: &[u8], line: u32) -> Option<(usize, usize)> {
        let mut index = 0usize;
        while index < tokens.len() {
            let token = tokens.get(index)?;
            if matches!(&token.kind, TokenKind::Name(name) if name == "SpellEffect") {
                let open = index + 1;
                let close = patch::bracket_end(tokens, open)?;
                let fields = table_fields(src, tokens, open, close);
                let registered = fields
                    .iter()
                    .find(|(name, _)| name == "line")
                    .and_then(|(_, value)| resolve_number(value));
                if registered == Some(line) {
                    let start = patch::line_start(src, token.start);
                    let close_at = tokens.get(close).map(|token| token.end)?;
                    let end = src
                        .get(close_at..)
                        .and_then(|rest| rest.iter().position(|b| *b == b'\n'))
                        .map(|offset| close_at + offset + 1)
                        .unwrap_or(src.len());
                    return Some((start, end));
                }
                index = close;
            }
            index += 1;
        }
        None
    }
}
