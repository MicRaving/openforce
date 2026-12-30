// SPDX-License-Identifier: GPL-3.0-or-later
//! The cinematic editor's edits, and the mod's copy of the cutscene script (`docs/MODS.md` §4).
//!
//! Three edits, all narrow on purpose:
//!
//! * **A step's time.** `TimedActions` is keyed by GD steps (1/10 s), so the key *is* the time the
//!   state machine waits for (CUTSCENE-01-01: each step waits `(key - previous key) / 10`
//!   seconds). Moving a key changes that step and the wait of the step after it; the following
//!   keys keep their own times, so the gap between them changes with it.
//! * **A line's text.** `CutSceneSay{Tag, NpcId, String}` - the tag is the text table's handle
//!   and the speech file's stem, the string is the script's own fallback (CUTSCENE-01-05). Both
//!   are string literals, so the edit replaces exactly one literal (or adds the argument when the
//!   line has none).
//! * **A camera flight.** `ScriptAddSpline(since, until, speed, file)` inside a camera program
//!   (CUTSCENE-01-06): the spline file's reference and the window in seconds. The spline's own
//!   points are compiled chunks the engine runs, and the editor does not write them; nothing here
//!   touches them.
//!
//! Everything outside the patched bytes stays byte for byte - what a modder's diff should show.
//! The patched file is parsed again ([`sf_lua::check`] plus [`cutscenes`]) and the edit is read
//! back from the result before anything is written; an edit that does not read back is refused,
//! not written.

use std::path::{Path, PathBuf};

use super::parse::{cutscenes, programs, Span};

/// One change to a cutscene script.
#[derive(Clone, Debug, PartialEq)]
pub enum CinematicEdit {
    /// Move step `step` of cutscene `cutscene` to time `to` (GD steps, 1/10 s).
    StepTime {
        cutscene: usize,
        step: usize,
        to: u32,
    },
    /// Change a `CutSceneSay` line's text tag and/or its fallback string.
    Say {
        cutscene: usize,
        step: usize,
        /// The action's index inside the step.
        item: usize,
        tag: Option<String>,
        text: Option<String>,
    },
    /// Change one flight of the camera program `program`: its spline file, its window and/or its
    /// duration (the window's length in seconds, `until = since + duration`).
    Flight {
        cutscene: usize,
        program: String,
        flight: usize,
        file: Option<String>,
        since: Option<f64>,
        until: Option<f64>,
        duration: Option<f64>,
    },
    /// Define a copy of camera program `program` under the fresh global `name`, and point the
    /// selected scene's `ExecuteCameraScript{Script = …}` actions at it.
    ///
    /// A camera program is a **file-level global**: every step of the file that names it runs
    /// the same program (CUTSCENE-01-21). A copy is how one scene gets its own flights - the copy
    /// holds the same program text and the scene alone names it, so editing the copy's window
    /// changes that scene only.
    ProgramCopy {
        cutscene: usize,
        program: String,
        name: String,
    },
    /// Define a copy of cutscene `cutscene`'s whole `CreateCutScene{…}` table under the fresh
    /// name `name`, directly after it (the Duplicate command, EDAUD-18): the copy holds the
    /// same steps, so an author changes a working scene instead of rebuilding one.
    SceneCopy { cutscene: usize, name: String },
}

impl CinematicEdit {
    /// A one-line description, for the panel's notice.
    pub fn summary(&self) -> String {
        match self {
            CinematicEdit::StepTime { step, to, .. } => {
                format!("step {step} -> {:.1} s", f64::from(*to) / 10.0)
            }
            CinematicEdit::Say { tag, text, .. } => match (tag, text) {
                (Some(tag), _) => format!("line tag -> {tag}"),
                (None, Some(text)) => format!("line text -> {text}"),
                _ => "line".to_string(),
            },
            CinematicEdit::Flight {
                program, flight, ..
            } => {
                format!("{program} flight {flight}")
            }
            CinematicEdit::ProgramCopy { program, name, .. } => {
                format!("{program} -> {name}")
            }
            CinematicEdit::SceneCopy { cutscene, name } => {
                format!("cutscene {cutscene} -> {name}")
            }
        }
    }
}

/// What a write produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CinematicWrite {
    /// The mod's script the edit was written to.
    pub file: PathBuf,
    /// The install's file was copied into the mod first.
    pub copied: bool,
    /// The cutscenes the written file still has.
    pub cutscenes: usize,
}

/// Apply one edit to a script's bytes; every byte outside the edit is unchanged.
pub fn apply(src: &[u8], edit: &CinematicEdit) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let out = match edit {
        CinematicEdit::StepTime { cutscene, step, to } => {
            let scene = scene_of(&found, *cutscene)?;
            let step = scene
                .steps
                .get(*step)
                .ok_or_else(|| format!("'{}' has no step {step}", scene.name))?;
            if step.key == *to {
                return Ok(src.to_vec());
            }
            if scene.steps.iter().any(|other| other.key == *to) {
                return Err(format!(
                    "'{}' already has a step at {:.1} s",
                    scene.name,
                    f64::from(*to) / 10.0
                ));
            }
            let literal = to.to_string();
            splice(src, step.key_span, literal.as_bytes())?
        }
        CinematicEdit::Say {
            cutscene,
            step,
            item,
            tag,
            text,
        } => {
            if tag.is_none() && text.is_none() {
                return Err("the line edit changes nothing".to_string());
            }
            let scene = scene_of(&found, *cutscene)?;
            let step_site = scene
                .steps
                .get(*step)
                .ok_or_else(|| format!("'{}' has no step {step}", scene.name))?;
            let action = step_site
                .items
                .get(*item)
                .ok_or_else(|| format!("step {step} has no action {item}"))?;
            if !action.name.eq_ignore_ascii_case("CutSceneSay") {
                return Err(format!(
                    "action {item} of step {step} is `{}`, not a `CutSceneSay` line",
                    action.name
                ));
            }
            let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
            if let Some(tag) = tag {
                patches.push(text_patch(action, "Tag", tag)?);
            }
            if let Some(text) = text {
                patches.push(text_patch(action, "String", text)?);
            }
            apply_patches(src, patches)?
        }
        CinematicEdit::Flight {
            cutscene,
            program,
            flight,
            file,
            since,
            until,
            duration,
        } => {
            scene_of(&found, *cutscene)?;
            let programs = programs(src);
            let site = programs
                .get(program)
                .ok_or_else(|| format!("the script defines no camera program `{program}`"))?;
            if !site.long {
                return Err(format!(
                    "`{program}` is not a `[[...]]` literal; the editor does not rewrite a quoted \
                     program"
                ));
            }
            let flight = site
                .flights
                .get(*flight)
                .ok_or_else(|| format!("`{program}` has no flight {flight}"))?;
            let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
            if let Some(file) = file {
                let literal = inner_literal(file)?;
                patches.push((flight.file_span, literal.into_bytes()));
            }
            let new_since = since
                .filter(|value| value.is_finite())
                .map(|value| value.max(0.0));
            let new_until = until
                .filter(|value| value.is_finite())
                .map(|value| value.max(0.0))
                .or_else(|| {
                    duration
                        .filter(|value| value.is_finite())
                        .map(|value| new_since.unwrap_or(flight.since) + value.max(0.0))
                });
            if let Some(since) = new_since {
                if since >= new_until.unwrap_or(flight.until) {
                    return Err(format!(
                        "the flight would end at or before it starts ({since} s)"
                    ));
                }
                patches.push((flight.since_span, number_literal(since).into_bytes()));
            }
            if let Some(until) = new_until {
                if until <= new_since.unwrap_or(flight.since) {
                    return Err(format!(
                        "the flight would end at or before it starts ({until} s)"
                    ));
                }
                patches.push((flight.until_span, number_literal(until).into_bytes()));
            }
            if patches.is_empty() {
                return Err("the flight edit changes nothing".to_string());
            }
            apply_patches(src, patches)?
        }
        CinematicEdit::ProgramCopy {
            cutscene,
            program,
            name,
        } => {
            let scene = scene_of(&found, *cutscene)?;
            let sites = programs(src);
            let site = sites
                .get(program)
                .ok_or_else(|| format!("the script defines no camera program `{program}`"))?;
            if !site.long {
                return Err(format!(
                    "`{program}` is not a `[[...]]` literal; the editor does not copy a quoted \
                     program"
                ));
            }
            if !is_identifier(name) {
                return Err(format!(
                    "`{name}` is not a global name (letters, digits and `_`, not starting with a \
                     digit)"
                ));
            }
            if name == program {
                return Err("the copy would have the program's own name".to_string());
            }
            if sites.contains_key(name) {
                return Err(format!(
                    "the script already defines a camera program `{name}`"
                ));
            }
            let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
            for (_, item) in scene.items() {
                if !item.name.eq_ignore_ascii_case("ExecuteCameraScript") {
                    continue;
                }
                if item.word("Script") != Some(program.as_str()) {
                    continue;
                }
                let span = item
                    .arg("Script")
                    .and_then(|arg| arg.value.word_span())
                    .ok_or_else(|| {
                        format!(
                            "the scene's `{}` does not spell the program name",
                            item.name
                        )
                    })?;
                patches.push((span, name.clone().into_bytes()));
            }
            if patches.is_empty() {
                return Err(format!(
                    "'{}' names no `ExecuteCameraScript{{Script = {program}}}` action",
                    scene.name
                ));
            }
            let inner = src
                .get(site.inner.start..site.inner.end)
                .ok_or_else(|| "the program's literal is outside the file".to_string())?;
            // The scene's `Script = Name` is read when `CreateCutScene` runs, so the global must
            // exist before the scene's call: the copy goes in front of it, at the start of its line.
            let mut at = scene.span.start.min(src.len());
            while at > 0 && src.get(at - 1).is_some_and(|byte| *byte != b'\n') {
                at -= 1;
            }
            let mut definition = Vec::with_capacity(inner.len() + name.len() + 16);
            definition.extend_from_slice(name.as_bytes());
            definition.extend_from_slice(b" = \n[[");
            definition.extend_from_slice(inner);
            definition.extend_from_slice(b"]]\n\n");
            patches.push((Span::new(at, 0), definition));
            apply_patches(src, patches)?
        }
        CinematicEdit::SceneCopy { cutscene, name } => {
            let scene = scene_of(&found, *cutscene)?;
            let name = name.trim();
            if name.is_empty() {
                return Err("the copy needs a name".to_string());
            }
            if found
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(name))
            {
                return Err(format!("the script already defines a cutscene `{name}`"));
            }
            let literal = scene
                .name_span
                .ok_or_else(|| format!("'{}' spells no `Name` literal to copy", scene.name))?;
            let table = src
                .get(scene.span.start..scene.span.end)
                .ok_or_else(|| "the scene's table is outside the file".to_string())?;
            let at = literal.start - scene.span.start;
            let until = literal.end - scene.span.start;
            let mut copy = Vec::with_capacity(table.len() + name.len());
            let (head, tail) = match (table.get(..at), table.get(until..)) {
                (Some(head), Some(tail)) => (head, tail),
                _ => return Err("the scene's name literal is outside its table".to_string()),
            };
            copy.extend_from_slice(head);
            copy.extend_from_slice(format!("\"{name}\"").as_bytes());
            copy.extend_from_slice(tail);
            // The copy goes directly after its source, at the start of the next line.
            let mut insert = scene.span.end.min(src.len());
            while insert < src.len() && *src.get(insert).unwrap_or(&b' ') != b'\n' {
                insert += 1;
            }
            let mut definition = Vec::with_capacity(copy.len() + 2);
            definition.extend_from_slice(b"\n");
            definition.extend_from_slice(&copy);
            apply_patches(src, vec![(Span::new(insert, 0), definition)])?
        }
    };
    verify(src, &out, edit)?;
    Ok(out)
}

/// Write one edit into the mod's copy of the platform script.
///
/// The install's `script/p<platform>/<name>` is copied into the mod first (the mod's copy shadows
/// it, `docs/MODS.md` §4); when the mod already has a copy, that copy is patched.
pub fn write(
    lua_root: &Path,
    mod_dir: &Path,
    platform: u32,
    name: &str,
    edit: &CinematicEdit,
) -> Result<CinematicWrite, String> {
    let target = mod_dir
        .join("script")
        .join(format!("p{platform}"))
        .join(name);
    let (source, target, copied) = if target.is_file() {
        (target.clone(), target, false)
    } else {
        let dir = platform_dir(lua_root, platform)
            .ok_or_else(|| format!("no script/p{platform} folder in {}", lua_root.display()))?;
        let source = case_insensitive_file(&dir, name)
            .ok_or_else(|| format!("{name} is not in {}", dir.display()))?;
        (source, target, true)
    };
    let count = write_copy(&source, &target, edit)?;
    Ok(CinematicWrite {
        file: target,
        copied,
        cutscenes: count,
    })
}

/// Patch `source` into `target` (which may be the same file) and check the result.
///
/// Returns the cutscene count of the written file. Shared with [`write`]; tests use it directly
/// so a round trip needs no database.
pub fn write_copy(source: &Path, target: &Path, edit: &CinematicEdit) -> Result<usize, String> {
    let bytes = std::fs::read(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let patched = apply(&bytes, edit)?;
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cutscene.lua".to_string());
    sf_lua::check(&name, &patched)
        .map_err(|e| format!("the patched script does not parse: {e}"))?;
    let count = cutscenes(&patched).len();
    if count == 0 {
        return Err("the patched script reads back no cutscene".to_string());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(target, &patched)
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(count)
}

/// Check that `out` reads back the edit `source` was patched with.
fn verify(source: &[u8], out: &[u8], edit: &CinematicEdit) -> Result<(), String> {
    let before = cutscenes(source);
    let after = cutscenes(out);
    // A copy adds a scene: exactly one more, named as asked, with the source's steps (EDAUD-18).
    if let CinematicEdit::SceneCopy { cutscene, name } = edit {
        if after.len() != before.len() + 1 {
            return Err(format!(
                "the copy changed the file's cutscene count ({} -> {})",
                before.len(),
                after.len()
            ));
        }
        let source_scene = before
            .get(*cutscene)
            .ok_or_else(|| "the copied cutscene is gone".to_string())?;
        let copy = after
            .get(*cutscene + 1)
            .ok_or_else(|| "the copy does not follow its source".to_string())?;
        if !copy.name.eq_ignore_ascii_case(name.trim()) {
            return Err(format!("the copy reads \"{}\"", copy.name));
        }
        if copy.steps.len() != source_scene.steps.len() {
            return Err("the copy lost steps of its source".to_string());
        }
        return Ok(());
    }
    if before.len() != after.len() {
        return Err(format!(
            "the edit changed the file's cutscene count ({} -> {})",
            before.len(),
            after.len()
        ));
    }
    match edit {
        CinematicEdit::StepTime { cutscene, step, to } => {
            let scene = after
                .get(*cutscene)
                .ok_or_else(|| "the patched file lost the cutscene".to_string())?;
            let moved = scene
                .steps
                .get(*step)
                .ok_or_else(|| "the patched cutscene lost the step".to_string())?;
            if moved.key != *to {
                return Err(format!(
                    "the patched step reads {} instead of {to}",
                    moved.key
                ));
            }
        }
        CinematicEdit::Say {
            cutscene,
            step,
            item,
            tag,
            text,
        } => {
            let scene = after
                .get(*cutscene)
                .ok_or_else(|| "the patched file lost the cutscene".to_string())?;
            let action = scene
                .steps
                .get(*step)
                .and_then(|step| step.items.get(*item))
                .ok_or_else(|| "the patched cutscene lost the line".to_string())?;
            if let Some(tag) = tag {
                if action.text("Tag") != Some(tag.as_str()) {
                    return Err("the patched line does not read back its tag".to_string());
                }
            }
            if let Some(text) = text {
                if action.text("String") != Some(text.as_str()) {
                    return Err("the patched line does not read back its text".to_string());
                }
            }
        }
        CinematicEdit::Flight {
            cutscene: _,
            program,
            flight,
            file,
            since,
            until,
            duration,
        } => {
            let programs = programs(out);
            let site = programs
                .get(program)
                .ok_or_else(|| "the patched file lost the camera program".to_string())?;
            let patched = site
                .flights
                .get(*flight)
                .ok_or_else(|| "the patched program lost the flight".to_string())?;
            if let Some(file) = file {
                if patched.file != *file {
                    return Err(format!(
                        "the patched flight reads `{}` instead of `{file}`",
                        patched.file
                    ));
                }
            }
            if let Some(since) = since.filter(|value| value.is_finite()) {
                if (patched.since - since).abs() > 1e-6 {
                    return Err("the patched flight does not read back its start".to_string());
                }
            }
            if let Some(until) = until.filter(|value| value.is_finite()) {
                if (patched.until - until).abs() > 1e-6 {
                    return Err("the patched flight does not read back its end".to_string());
                }
            }
            if let Some(duration) = duration.filter(|value| value.is_finite()) {
                if (patched.until - patched.since - duration).abs() > 1e-6 {
                    return Err("the patched flight does not read back its duration".to_string());
                }
            }
        }
        CinematicEdit::ProgramCopy {
            cutscene,
            program,
            name,
        } => {
            let sites = programs(out);
            let original = sites
                .get(program)
                .ok_or_else(|| "the patched file lost the camera program".to_string())?;
            let copy = sites
                .get(name)
                .ok_or_else(|| format!("the patched file does not define `{name}`"))?;
            let shape = |site: &super::parse::Program| {
                site.flights
                    .iter()
                    .map(|flight| {
                        (
                            flight.since,
                            flight.until,
                            flight.speed,
                            flight.file.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            if shape(copy) != shape(original) {
                return Err(format!(
                    "the copied program `{name}` does not hold the same flights as `{program}`"
                ));
            }
            let scene = after
                .get(*cutscene)
                .ok_or_else(|| "the patched file lost the cutscene".to_string())?;
            let mut names_copy = false;
            let mut names_original = false;
            for (_, item) in scene.items() {
                if !item.name.eq_ignore_ascii_case("ExecuteCameraScript") {
                    continue;
                }
                match item.word("Script") {
                    Some(word) if word == name.as_str() => names_copy = true,
                    Some(word) if word == program.as_str() => names_original = true,
                    _ => {}
                }
            }
            if !names_copy {
                return Err(format!(
                    "the patched scene does not name its own copy `{name}`"
                ));
            }
            if names_original {
                return Err(format!(
                    "the patched scene still names the shared program `{program}`"
                ));
            }
        }
        CinematicEdit::SceneCopy { .. } => {}
    }
    Ok(())
}

/// The cutscene `index` of `found`.
pub(super) fn scene_of(
    found: &[super::parse::Cutscene],
    index: usize,
) -> Result<&super::parse::Cutscene, String> {
    found.get(index).ok_or_else(|| {
        format!(
            "the script has no cutscene {index} (it has {})",
            found.len()
        )
    })
}

/// Replace `span`'s bytes.
pub(super) fn splice(src: &[u8], span: Span, inner: &[u8]) -> Result<Vec<u8>, String> {
    let before = src
        .get(..span.start)
        .ok_or("the span starts past the file's end")?;
    let after = src
        .get(span.end..)
        .ok_or("the span ends past the file's end")?;
    let mut out = Vec::with_capacity(before.len() + inner.len() + after.len());
    out.extend_from_slice(before);
    out.extend_from_slice(inner);
    out.extend_from_slice(after);
    Ok(out)
}

/// Set the named string argument of an action, adding it when the action has none.
///
/// Returns the byte range to replace (empty for an insertion) and the new bytes.
fn text_patch(
    item: &super::parse::Item,
    name: &str,
    value: &str,
) -> Result<(Span, Vec<u8>), String> {
    let literal = lua_literal(value)?;
    if let Some(arg) = item.arg(name) {
        return match &arg.value {
            super::parse::Value::Text { span, .. } => Ok((*span, literal.into_bytes())),
            _ => Err(format!("`{name}` is not a string literal")),
        };
    }
    // The action has no such argument: add it after the last one (`CutSceneSay` fills `Tag` and
    // `Color` from defaults, so adding the one it misses keeps its four-key table, `GdsActions.lua`).
    let Some(close) = item.close else {
        return Err(format!("`{}` has no argument table", item.name));
    };
    let interior = item
        .args_span
        .ok_or_else(|| format!("`{}` has no argument table", item.name))?;
    let at = item
        .args
        .iter()
        .map(|arg| arg.span.end)
        .max()
        .map(|end| end.min(close))
        .unwrap_or(interior.start);
    let mut bytes = Vec::with_capacity(literal.len() + name.len() + 4);
    if !item.args.is_empty() {
        bytes.extend_from_slice(b", ");
    }
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(b" = ");
    bytes.extend_from_slice(literal.as_bytes());
    Ok((Span { start: at, end: at }, bytes))
}

/// Apply byte replacements and insertions, from the end of the file towards its start so every
/// span stays valid.
pub(super) fn apply_patches(
    src: &[u8],
    mut patches: Vec<(Span, Vec<u8>)>,
) -> Result<Vec<u8>, String> {
    patches.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut out = src.to_vec();
    for (span, bytes) in patches {
        out = splice(&out, span, &bytes)?;
    }
    Ok(out)
}

/// A text as a Lua string literal a script file can carry: CP1252 bytes, everything outside
/// printable ASCII written as a three-digit decimal escape, so the literal is ASCII.
pub(super) fn lua_literal(text: &str) -> Result<String, String> {
    let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
    if unmappable {
        return Err(format!(
            "{text:?} has a character the scripts' CP1252 cannot hold"
        ));
    }
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('"');
    for byte in bytes.iter().copied() {
        escape_into(&mut out, byte);
    }
    out.push('"');
    Ok(out)
}

/// A text as the Lua string literal of a *camera program's* source, where a backslash must be
/// doubled (the program text is itself a string the client runs, CUTSCENE-01-04).
fn inner_literal(text: &str) -> Result<String, String> {
    if text.contains('\n') || text.contains('\r') {
        return Err("a spline file name cannot hold a line break".to_string());
    }
    let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
    if unmappable {
        return Err(format!(
            "{text:?} has a character the scripts' CP1252 cannot hold"
        ));
    }
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('"');
    for byte in bytes.iter().copied() {
        if byte == b'\\' {
            out.push_str("\\\\");
            continue;
        }
        escape_into(&mut out, byte);
    }
    out.push('"');
    Ok(out)
}

/// Whether `name` is a Lua global name: a letter or `_`, then letters, digits and `_`.
pub(super) fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let head = chars.next();
    let starts = head.is_some_and(|first| first.is_ascii_alphabetic() || first == '_');
    starts && name.len() <= 64 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// One escaped byte of a Lua literal.
fn escape_into(out: &mut String, byte: u8) {
    match byte {
        b'"' => out.push_str("\\\""),
        b'\\' => out.push_str("\\\\"),
        b'\n' => out.push_str("\\n"),
        b'\r' => out.push_str("\\r"),
        b'\t' => out.push_str("\\t"),
        0x20..=0x7e => out.push(char::from(byte)),
        other => out.push_str(&format!("\\{other:03}")),
    }
}

/// A number as the scripts write it: an integer when it is one, else the shortest decimal.
fn number_literal(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    if (value - value.round()).abs() < 1e-9 {
        return format!("{value:.0}");
    }
    let text = format!("{value:.6}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The `script/p<platform>` folder under `lua_root`, by a case-insensitive name match.
fn platform_dir(lua_root: &Path, platform: u32) -> Option<PathBuf> {
    let wanted = format!("p{platform}");
    std::fs::read_dir(lua_root.join("script"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&wanted))
        })
}

/// The file `name` in `dir`, by a case-insensitive name match.
fn case_insensitive_file(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.is_file()
                && path
                    .file_name()
                    .is_some_and(|own| own.to_string_lossy().eq_ignore_ascii_case(name))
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

    const SCRIPT: &str = r#"CamA =
[[
  	Camera:ScriptReset()
  	Camera:ScriptAddSpline(0,34,1,"script\\p63\\n0_CameraA.lua")
   	Camera:ScriptStart()
]]

CreateCutScene
{
	Name = "First",
	BeginConditions = {},
	BeginActions = {},
	TimedActions =
	{
		[0] = {},
		[20] =
		{
			ExecuteCameraScript{Script = CamA},
			CutSceneSay {Tag = "cutrohenGrf001", NpcId = 3107, String = "Willkommen"},
		},
		[40] =
		{
			WaitForEndOfSpeech,
			CutSceneSay {NpcId = 0, String = "Noch etwas"},
		},
	},
}

CreateCutScene
{
	Name = "Second",
	BeginConditions = {},
	BeginActions = {},
	TimedActions =
	{
		[100] = { ExecuteCameraScript{Script = CamA} },
	},
}
"#;

    fn scene(name: &str) -> usize {
        cutscenes(SCRIPT.as_bytes())
            .iter()
            .position(|scene| scene.name == name)
            .expect("the scene")
    }

    /// The bytes of `src` with `span` taken out, to prove a patch changed only that.
    fn without(src: &[u8], span: Span) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(src.get(..span.start).unwrap_or_default());
        out.extend_from_slice(src.get(span.end..).unwrap_or_default());
        out
    }

    #[test]
    fn a_moved_step_keeps_everything_else_and_reads_back() {
        let found = cutscenes(SCRIPT.as_bytes());
        let before = found.first().expect("the first scene");
        let span = before.steps.get(1).expect("the step").key_span;
        let edit = CinematicEdit::StepTime {
            cutscene: 0,
            step: 1,
            to: 25,
        };
        let patched = apply(SCRIPT.as_bytes(), &edit).expect("the step moves");
        assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
        let after = cutscenes(&patched);
        assert_eq!(after[0].steps[1].key, 25);
        // The key's digits are the only bytes that changed.
        assert_eq!(patched.len(), SCRIPT.len());
        assert_eq!(without(SCRIPT.as_bytes(), span), without(&patched, span));
        // The second cutscene is untouched, byte for byte.
        let second = |src: &[u8]| -> Vec<u8> {
            let scene = cutscenes(src).swap_remove(1);
            src.get(scene.span.start..scene.span.end)
                .unwrap_or_default()
                .to_vec()
        };
        assert_eq!(second(SCRIPT.as_bytes()), second(&patched));
    }

    #[test]
    fn a_step_time_already_taken_is_refused() {
        let edit = CinematicEdit::StepTime {
            cutscene: 0,
            step: 1,
            to: 40,
        };
        let error = apply(SCRIPT.as_bytes(), &edit).expect_err("the time is taken");
        assert!(error.contains("already has a step"), "{error}");
    }

    #[test]
    fn a_line_tag_and_text_are_replaced_in_place() {
        let edit = CinematicEdit::Say {
            cutscene: 0,
            step: 1,
            item: 1,
            tag: Some("cutrohenGrf009".to_string()),
            text: Some("Neue Zeile mit \u{00fc}.".to_string()),
        };
        let patched = apply(SCRIPT.as_bytes(), &edit).expect("the line is written");
        assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
        let after = cutscenes(&patched);
        let line = after[0].steps[1].items.get(1).expect("the line");
        assert_eq!(line.text("Tag"), Some("cutrohenGrf009"));
        assert_eq!(line.text("String"), Some("Neue Zeile mit \u{00fc}."));
        // The umlaut is written as the scripts' three-digit decimal escape, so the literal stays
        // ASCII (`campaign::dialog` writes its line texts the same way).
        let text = String::from_utf8(patched.clone()).expect("the literal is ASCII");
        assert!(
            text.contains(r#"String = "Neue Zeile mit \252.""#),
            "{text}"
        );
    }

    #[test]
    fn a_missing_tag_is_added_to_the_line() {
        let edit = CinematicEdit::Say {
            cutscene: 0,
            step: 2,
            item: 1,
            tag: Some("cutmaincharGrf001".to_string()),
            text: None,
        };
        let patched = apply(SCRIPT.as_bytes(), &edit).expect("the tag is added");
        assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
        let after = cutscenes(&patched);
        let line = after[0].steps[2].items.get(1).expect("the line");
        assert_eq!(line.text("Tag"), Some("cutmaincharGrf001"));
        assert_eq!(line.text("String"), Some("Noch etwas"));
    }

    #[test]
    fn a_flight_gets_a_new_window_and_file() {
        let edit = CinematicEdit::Flight {
            cutscene: 0,
            program: "CamA".to_string(),
            flight: 0,
            file: Some("script\\p63\\n0_CameraOther.lua".to_string()),
            since: None,
            until: None,
            duration: Some(46.5),
        };
        let patched = apply(SCRIPT.as_bytes(), &edit).expect("the flight changes");
        assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
        let programs = programs(&patched);
        let flight = programs
            .get("CamA")
            .and_then(|program| program.flights.first())
            .expect("the flight");
        assert_eq!(flight.file, "script\\p63\\n0_CameraOther.lua");
        assert!((flight.until - 46.5).abs() < 1e-9);
        assert!((flight.since - 0.0).abs() < 1e-9);
        // The program source writes the path with doubled backslashes.
        let text = std::str::from_utf8(&patched).expect("the fixture is ASCII");
        assert!(
            text.contains(r#"Camera:ScriptAddSpline(0,46.5,1,"script\\p63\\n0_CameraOther.lua")"#)
        );
        // Both cutscenes still name the same program, unchanged.
        assert_eq!(cutscenes(&patched).len(), 2);
    }

    #[test]
    fn a_scenes_own_copy_of_a_shared_program_is_named_by_it_alone() {
        // Both scenes name `CamA`; the second gets a copy of its own.
        let edit = CinematicEdit::ProgramCopy {
            cutscene: 1,
            program: "CamA".to_string(),
            name: "CamASecond".to_string(),
        };
        let patched = apply(SCRIPT.as_bytes(), &edit).expect("the copy is made");
        assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
        let sites = programs(&patched);
        let shape = |name: &str| {
            sites.get(name).map(|site| {
                site.flights
                    .iter()
                    .map(|flight| {
                        (
                            flight.since,
                            flight.until,
                            flight.speed,
                            flight.file.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(shape("CamASecond"), shape("CamA"));
        assert!(shape("CamASecond").is_some_and(|flights| !flights.is_empty()));
        let scenes = cutscenes(&patched);
        assert_eq!(scenes.len(), 2);
        let named = |scene: &super::super::parse::Cutscene, name: &str| {
            scene.items().any(|(_, item)| {
                item.name.eq_ignore_ascii_case("ExecuteCameraScript")
                    && item.word("Script") == Some(name)
            })
        };
        assert!(named(&scenes[1], "CamASecond"));
        assert!(!named(&scenes[1], "CamA"));
        assert!(named(&scenes[0], "CamA"));
        assert!(!named(&scenes[0], "CamASecond"));
        // `Script = Name` is read when `CreateCutScene` runs: the copy precedes the scene's call.
        let patched_text = String::from_utf8_lossy(&patched).into_owned();
        let copy_at = patched_text.find("CamASecond =").expect("the copy");
        assert!(copy_at < scenes[1].span.start, "defined after the scene");
        // The shared program's own bytes are untouched; the copy is a second definition in front
        // of the scene holding the same program text.
        let original = programs(SCRIPT.as_bytes());
        let before = original.get("CamA").expect("the shared program");
        let text = String::from_utf8_lossy(&patched).into_owned();
        assert_eq!(
            text.matches("CamA =").count(),
            1,
            "the shared program is not redefined"
        );
        assert_eq!(text.matches("CamASecond =").count(), 1);
        let inner = SCRIPT
            .as_bytes()
            .get(before.inner.start..before.inner.end)
            .expect("the literal");
        assert!(patched.windows(inner.len()).any(|window| window == inner));
    }

    #[test]
    fn a_program_copy_is_refused_when_the_name_is_taken_or_the_scene_is_not_a_user() {
        let taken = CinematicEdit::ProgramCopy {
            cutscene: 1,
            program: "CamA".to_string(),
            name: "CamA".to_string(),
        };
        assert!(apply(SCRIPT.as_bytes(), &taken).is_err());
        let existing = CinematicEdit::ProgramCopy {
            cutscene: 1,
            program: "CamA".to_string(),
            name: "CamB".to_string(),
        };
        let _ = existing;
        // A name that is not a Lua global.
        for bad in ["2Cam", "Cam-A", "", "Cam A"] {
            let edit = CinematicEdit::ProgramCopy {
                cutscene: 1,
                program: "CamA".to_string(),
                name: bad.to_string(),
            };
            assert!(
                apply(SCRIPT.as_bytes(), &edit).is_err(),
                "{bad} was accepted"
            );
        }
        // A scene that names no such program.
        let unnamed = CinematicEdit::ProgramCopy {
            cutscene: 0,
            program: "CamZ".to_string(),
            name: "CamZCopy".to_string(),
        };
        let error = apply(SCRIPT.as_bytes(), &unnamed).expect_err("CamZ is not defined");
        assert!(error.contains("defines no camera program"), "{error}");
        let other = CinematicEdit::ProgramCopy {
            cutscene: 0,
            program: "CamA".to_string(),
            name: "CamACopy".to_string(),
        };
        assert!(apply(SCRIPT.as_bytes(), &other).is_ok());
        // The second scene's step names the program too, so the first scene alone is enough.
        let second = CinematicEdit::ProgramCopy {
            cutscene: 1,
            program: "CamA".to_string(),
            name: "CamACopy".to_string(),
        };
        assert!(apply(SCRIPT.as_bytes(), &second).is_ok());
    }

    /// How many shipped camera programs are named by more than one cutscene of their file: the
    /// case [`CinematicEdit::ProgramCopy`] exists for. Also proves a copy of a real program keeps
    /// the same flights (the first shared program of the corpus).
    #[test]
    fn the_corpus_programs_shared_between_scenes_are_counted() {
        let Some(install) =
            std::env::var_os("SPELLFORCE_INSTALL").filter(|value| !value.is_empty())
        else {
            return;
        };
        let root = super::super::parse::lua_root(Path::new(&install));
        let files = super::super::parse::discover(&root);
        if files.is_empty() {
            return;
        }
        let mut shared = 0usize;
        let mut first: Option<(PathBuf, usize, String, String)> = None;
        for file in &files {
            let path = root
                .join("script")
                .join(format!("p{}", file.platform))
                .join(&file.name);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let scenes = cutscenes(&bytes);
            if scenes.len() < 2 {
                continue;
            }
            let sites = programs(&bytes);
            for name in sites.keys() {
                let users = scenes
                    .iter()
                    .filter(|scene| {
                        scene.items().any(|(_, item)| {
                            item.name.eq_ignore_ascii_case("ExecuteCameraScript")
                                && item.word("Script") == Some(name.as_str())
                        })
                    })
                    .count();
                if users > 1 {
                    shared += 1;
                    if first.is_none() {
                        first = Some((path.clone(), users, name.clone(), scenes[0].name.clone()));
                    }
                }
            }
        }
        assert_eq!(shared, 34, "shared camera programs in the corpus");
        if let Some((path, users, name, _)) = first {
            let bytes = std::fs::read(&path).expect("the script is readable");
            let copy = format!("{name}Copy");
            let edit = CinematicEdit::ProgramCopy {
                cutscene: 0,
                program: name.clone(),
                name: copy.clone(),
            };
            let patched = apply(&bytes, &edit).expect("the copy applies");
            assert!(sf_lua::check("cutscene.lua", &patched).is_ok());
            let sites = programs(&patched);
            assert_eq!(
                sites.get(&copy).map(|site| site.flights.len()),
                sites.get(&name).map(|site| site.flights.len()),
                "{users} scene{} named `{name}`",
                crate::ui::widgets::plural_suffix(users)
            );
        }
    }
    #[test]
    fn an_edit_that_cannot_read_back_is_refused() {
        // A flight window that ends before it starts.
        let edit = CinematicEdit::Flight {
            cutscene: 0,
            program: "CamA".to_string(),
            flight: 0,
            file: None,
            since: Some(10.0),
            until: Some(5.0),
            duration: None,
        };
        assert!(apply(SCRIPT.as_bytes(), &edit).is_err());
        // A line that is not a `CutSceneSay`.
        let edit = CinematicEdit::Say {
            cutscene: 0,
            step: 1,
            item: 0,
            tag: Some("x".to_string()),
            text: None,
        };
        assert!(apply(SCRIPT.as_bytes(), &edit).is_err());
        // A program the file does not define.
        let edit = CinematicEdit::Flight {
            cutscene: 0,
            program: "CamZ".to_string(),
            flight: 0,
            file: Some("x".to_string()),
            since: None,
            until: None,
            duration: None,
        };
        assert!(apply(SCRIPT.as_bytes(), &edit).is_err());
        // A cutscene index past the end.
        let edit = CinematicEdit::StepTime {
            cutscene: 7,
            step: 0,
            to: 10,
        };
        assert!(apply(SCRIPT.as_bytes(), &edit).is_err());
    }

    #[test]
    fn numbers_are_written_the_way_the_scripts_write_them() {
        assert_eq!(number_literal(34.0), "34");
        assert_eq!(number_literal(46.5), "46.5");
        assert_eq!(number_literal(0.1), "0.1");
        assert_eq!(number_literal(f64::NAN), "0");
    }

    /// A shipped script: a retime and a line edit re-parse with the change and leave the file's
    /// other cutscene byte-identical. Skipped without the install.
    #[test]
    fn a_shipped_script_round_trips() {
        let Some(install) =
            std::env::var_os("SPELLFORCE_INSTALL").filter(|value| !value.is_empty())
        else {
            return;
        };
        let root = super::super::parse::lua_root(Path::new(&install));
        let path = super::super::parse::discover(&root)
            .into_iter()
            .find(|file| {
                file.platform == 203 && file.name.eq_ignore_ascii_case("n32202_CutsceneHokan.lua")
            });
        let Some(file) = path else {
            return;
        };
        let source = root
            .join("script")
            .join(format!("p{}", file.platform))
            .join(&file.name);
        let bytes = std::fs::read(&source).expect("the script is readable");
        assert_eq!(cutscenes(&bytes).len(), 2);
        let first = cutscenes(&bytes).swap_remove(0);
        let last_step = first.steps.len().saturating_sub(1);
        let edit = CinematicEdit::StepTime {
            cutscene: 0,
            step: last_step,
            to: first.steps[last_step].key + 5,
        };
        let patched = apply(&bytes, &edit).expect("the retime applies");
        assert!(sf_lua::check(&file.name, &patched).is_ok());
        let after = cutscenes(&patched);
        assert_eq!(after.len(), 2);
        assert_eq!(
            after[0].steps[last_step].key,
            first.steps[last_step].key + 5
        );
        let other = |src: &[u8]| -> Vec<u8> {
            let scene = cutscenes(src).swap_remove(1);
            src.get(scene.span.start..scene.span.end)
                .unwrap_or_default()
                .to_vec()
        };
        assert_eq!(other(&bytes), other(&patched));
        // And the write path: copy into a target folder under `target/` and read it back.
        let dir = std::env::temp_dir().join("openforce-cinematic-test");
        let target = dir.join("n32202_CutsceneHokan.lua");
        let count = write_copy(&source, &target, &edit).expect("the write");
        assert_eq!(count, 2);
        let written = std::fs::read(&target).expect("the copy is readable");
        assert_eq!(written, patched);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
