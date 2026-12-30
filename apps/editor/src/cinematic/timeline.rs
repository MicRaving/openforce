// SPDX-License-Identifier: GPL-3.0-or-later
//! Timeline editing: the narrow script patches behind a drag, a drop, a resize and a delete, and
//! the pure drag logic (snapping, drop targets) the panel calls.
//!
//! Every function takes the script's bytes and returns the patched bytes; a patch leaves every
//! byte outside it alone (comments, spacing, the other scenes) and is read back before it is
//! returned: [`sf_lua::check`] must accept it and it must still hold the same number of scenes.
//! The panel keeps the bytes before each edit, which is what undo restores.
//!
//! The vocabulary is the script's own: a *slot* is `(step, action)` - the step's index in
//! [`Cutscene::steps`] and the action's index in it. A step is keyed in GD steps (1/10 s)
//! (CUTSCENE-01-01), so a time here is always a whole number of tenths of a second.

use super::edit::{apply_patches, scene_of};
use super::parse::{cutscenes, Cutscene, Item, Span, Step, Value};
use super::writer::{number_text, ValueDoc};

/// An action's place in a scene: the step and the action inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slot {
    pub step: usize,
    pub item: usize,
}

/// GD steps per second.
pub const GD_PER_SECOND: u32 = 10;

// ------------------------------------------------------------------ patches

/// Add the action `text` (as the script spells it, e.g. `Goto {X = 1, Y = 2}`) at `time` GD
/// steps: into the step that has that key, or into a new step placed among the scene's keys.
pub fn add_action(src: &[u8], scene: usize, time: u32, text: &str) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let patch = insertion(src, scene_ref, time, text)?;
    finish(src, apply_patches(src, vec![patch])?, found.len())
}

/// Remove the actions in `slots`. A step left empty is removed with them unless it is the first
/// step (key 0) or the last (which sets the scene's length).
pub fn remove_actions(src: &[u8], scene: usize, slots: &[Slot]) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let last = scene_ref.last_step();
    let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
    let mut steps: Vec<usize> = slots.iter().map(|slot| slot.step).collect();
    steps.sort_unstable();
    steps.dedup();
    for step_index in steps {
        let step = scene_ref
            .steps
            .get(step_index)
            .ok_or_else(|| format!("the scene has no step {step_index}"))?;
        let chosen: Vec<usize> = slots
            .iter()
            .filter(|slot| slot.step == step_index)
            .map(|slot| slot.item)
            .collect();
        if chosen.iter().any(|item| *item >= step.items.len()) {
            return Err(format!("step {step_index} has fewer actions than selected"));
        }
        let emptied = (0..step.items.len()).all(|item| chosen.contains(&item));
        if emptied && step.key != 0 && step.key != last {
            patches.push((step_entry(src, step), Vec::new()));
            continue;
        }
        for item in chosen {
            if let Some(action) = step.items.get(item) {
                patches.push((removal(src, action.span), Vec::new()));
            }
        }
    }
    if patches.is_empty() {
        return Err("nothing is selected".to_string());
    }
    finish(src, apply_patches(src, patches)?, found.len())
}

/// Move the actions in `slots` by `delta` GD steps (negative: earlier; a result before 0 is 0).
///
/// Returns the patched bytes and the slots the moved actions now hold, in the order of `slots`.
pub fn move_actions(
    src: &[u8],
    scene: usize,
    slots: &[Slot],
    delta: i64,
) -> Result<(Vec<u8>, Vec<Slot>), String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let mut moving: Vec<(u32, Vec<u8>)> = Vec::new();
    for slot in slots {
        let step = scene_ref
            .steps
            .get(slot.step)
            .ok_or_else(|| format!("the scene has no step {}", slot.step))?;
        let item = step
            .items
            .get(slot.item)
            .ok_or_else(|| format!("step {} has no action {}", slot.step, slot.item))?;
        let to = i64::from(step.key).saturating_add(delta).max(0);
        let to = u32::try_from(to).unwrap_or(u32::MAX);
        let text = src
            .get(item.span.start..item.span.end)
            .ok_or("the action is outside the file")?
            .to_vec();
        moving.push((to, text));
    }
    if delta == 0 {
        return Ok((src.to_vec(), slots.to_vec()));
    }
    let mut bytes = remove_actions(src, scene, slots)?;
    for (time, text) in &moving {
        // The bytes go back as they were read: the scripts are CP1252, so a byte like 0xF6
        // ("ö") is not UTF-8 and a lossy round trip would turn it into U+FFFD.
        bytes = add_action_raw(&bytes, scene, *time, text)?;
    }
    let mut taken: Vec<Slot> = Vec::new();
    let mut result = Vec::new();
    let after = cutscenes(&bytes);
    let after_scene = scene_of(&after, scene)?;
    for (time, text) in &moving {
        let slot = locate(&bytes, after_scene, *time, text, &taken)
            .ok_or("a moved action could not be found again")?;
        taken.push(slot);
        result.push(slot);
    }
    Ok((bytes, result))
}

/// [`add_action`] for bytes that are already in the file's encoding (a moved action's text).
fn add_action_raw(src: &[u8], scene: usize, time: u32, text: &[u8]) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let (span, bytes) = insertion_bytes(src, scene_ref, time, text)?;
    finish(src, apply_patches(src, vec![(span, bytes)])?, found.len())
}

/// The slot of the action at `time` whose bytes are `text`, not yet in `taken`.
fn locate(src: &[u8], scene: &Cutscene, time: u32, text: &[u8], taken: &[Slot]) -> Option<Slot> {
    scene
        .steps
        .iter()
        .enumerate()
        .find_map(|(step_index, step)| {
            if step.key != time {
                return None;
            }
            step.items
                .iter()
                .enumerate()
                .find_map(|(item_index, item)| {
                    let slot = Slot {
                        step: step_index,
                        item: item_index,
                    };
                    let same = src.get(item.span.start..item.span.end) == Some(text);
                    (same && !taken.contains(&slot)).then_some(slot)
                })
        })
}

/// The slot of the action at `time` whose name is `name`, the last such (what an add produced).
pub fn last_slot_at(src: &[u8], scene: usize, time: u32, name: &str) -> Option<Slot> {
    let found = cutscenes(src);
    let scene_ref = found.get(scene)?;
    let mut hit = None;
    for (step_index, step) in scene_ref.steps.iter().enumerate() {
        if step.key != time {
            continue;
        }
        for (item_index, item) in step.items.iter().enumerate() {
            if item.name.eq_ignore_ascii_case(name) {
                hit = Some(Slot {
                    step: step_index,
                    item: item_index,
                });
            }
        }
    }
    hit
}

/// Replace the interior of the scene's `BeginConditions = { ... }` table with `items` (the
/// conditions as the script spells them, one per line); no items leaves it empty, which starts
/// the scene when the machine does. Strings and comments are skipped while looking for the key
/// and the closing brace.
pub fn set_begin_conditions(src: &[u8], scene: usize, items: &[String]) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let (start, end) = (
        scene_ref.span.start.min(src.len()),
        scene_ref.span.end.min(src.len()),
    );
    let body = src.get(start..end).ok_or("the scene is outside the file")?;
    let key = b"BeginConditions";
    let mut i = 0usize;
    let mut at = None;
    while i < body.len() {
        let rest = body.get(i..).unwrap_or_default();
        if rest.starts_with(b"--") {
            // `--[[ ... ]]` or a line comment.
            if rest.starts_with(b"--[[") {
                i += rest
                    .windows(2)
                    .position(|w| w == b"]]")
                    .map_or(rest.len(), |p| p + 2);
            } else {
                i += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            }
        } else if matches!(rest.first(), Some(b'"' | b'\'')) {
            i = skip_string(body, i);
        } else if rest.starts_with(key) {
            at = Some(i + key.len());
            break;
        } else {
            i += 1;
        }
    }
    let mut j = at.ok_or("this scene has no BeginConditions table")?;
    while body.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        j += 1;
    }
    if body.get(j) != Some(&b'=') {
        return Err("BeginConditions is not followed by `=`".to_string());
    }
    j += 1;
    while body.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        j += 1;
    }
    if body.get(j) != Some(&b'{') {
        return Err("BeginConditions is not a table".to_string());
    }
    let open = j;
    let mut depth = 0usize;
    let mut k = open;
    let mut close = None;
    while k < body.len() {
        let rest = body.get(k..).unwrap_or_default();
        if rest.starts_with(b"--") {
            if rest.starts_with(b"--[[") {
                k += rest
                    .windows(2)
                    .position(|w| w == b"]]")
                    .map_or(rest.len(), |p| p + 2);
            } else {
                k += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            }
            continue;
        }
        match rest.first() {
            Some(b'"' | b'\'') => {
                k = skip_string(body, k);
                continue;
            }
            Some(b'{') => depth += 1,
            Some(b'}') => {
                depth -= 1;
                if depth == 0 {
                    close = Some(k);
                    break;
                }
            }
            _ => {}
        }
        k += 1;
    }
    let close = close.ok_or("BeginConditions has no closing brace")?;
    let mut interior = String::new();
    if !items.is_empty() {
        interior.push('\n');
        for item in items {
            interior.push_str(&format!("\t\t{item},\n"));
        }
        interior.push('\t');
    }
    let span = Span::new(start + open + 1, close - open - 1);
    finish(
        src,
        apply_patches(src, vec![(span, encode(&interior)?)])?,
        found.len(),
    )
}

/// The index after the string literal that starts at `from`.
fn skip_string(body: &[u8], from: usize) -> usize {
    let quote = body.get(from).copied().unwrap_or(b'"');
    let mut i = from + 1;
    while let Some(byte) = body.get(i) {
        if *byte == b'\\' {
            i += 2;
            continue;
        }
        i += 1;
        if *byte == quote {
            break;
        }
    }
    i
}

/// Add an empty step at `time` (the scene's end marker when it is the last key). A step that
/// exists at that time is left alone.
pub fn add_empty_step(src: &[u8], scene: usize, time: u32) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    if scene_ref.steps.iter().any(|step| step.key == time) {
        return Ok(src.to_vec());
    }
    let entry = format!("[{time}] = {{}}").into_bytes();
    let next = scene_ref
        .steps
        .iter()
        .filter(|step| step.key > time)
        .min_by_key(|step| step.key);
    let patch = if let Some(next) = next {
        let indent = indent_of(src, next.key_span.start);
        let at = open_bracket(src, next.key_span.start);
        (Span::new(at, 0), [entry, b",\n".to_vec(), indent].concat())
    } else if let Some(last) = scene_ref.steps.iter().max_by_key(|step| step.body.end) {
        let indent = indent_of(src, last.key_span.start);
        (
            Span::new(last.body.end + 1, 0),
            [b",\n".to_vec(), indent, entry].concat(),
        )
    } else {
        let timed = scene_ref
            .timed
            .ok_or("this scene has no TimedActions table")?;
        (
            Span::new(timed.end, 0),
            [b"\n\t\t".to_vec(), entry, b",\n\t".to_vec()].concat(),
        )
    };
    finish(src, apply_patches(src, vec![patch])?, found.len())
}

/// Define the camera program `name` (a `[[...]]` literal holding `text`) in front of the scene,
/// so it exists when `CreateCutScene` reads the scene's `Script = name`.
pub fn add_program(src: &[u8], scene: usize, name: &str, text: &str) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let first = name.chars().next().unwrap_or('0');
    if first.is_ascii_digit()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(format!(
            "`{name}` is not a global name (letters, digits and `_`)"
        ));
    }
    if super::parse::programs(src).contains_key(name) {
        return Err(format!("the script already defines `{name}`"));
    }
    if text.contains("]]") {
        return Err("a camera program cannot hold `]]`".to_string());
    }
    let mut at = scene_ref.span.start.min(src.len());
    while at > 0 && src.get(at - 1).is_some_and(|byte| *byte != b'\n') {
        at -= 1;
    }
    let mut definition = format!("{name} =\n[[").into_bytes();
    definition.extend_from_slice(&encode(text)?);
    definition.extend_from_slice(b"]]\n\n");
    finish(
        src,
        apply_patches(src, vec![(Span::new(at, 0), definition)])?,
        found.len(),
    )
}

/// Set (`Some`) or remove (`None`) named arguments of one action.
///
/// A set replaces the argument's whole `Name = value`; an argument the action lacks is added
/// after its last one (an action with no argument table gets one).
pub fn set_arguments(
    src: &[u8],
    scene: usize,
    slot: Slot,
    changes: &[(String, Option<ValueDoc>)],
) -> Result<Vec<u8>, String> {
    let found = cutscenes(src);
    let scene_ref = scene_of(&found, scene)?;
    let step = scene_ref
        .steps
        .get(slot.step)
        .ok_or_else(|| format!("the scene has no step {}", slot.step))?;
    let item = step
        .items
        .get(slot.item)
        .ok_or_else(|| format!("step {} has no action {}", slot.step, slot.item))?;
    let patches = argument_patches(item, changes)?;
    if patches.is_empty() {
        return Ok(src.to_vec());
    }
    finish(src, apply_patches(src, patches)?, found.len())
}

/// The patches that apply `changes` to `item`.
fn argument_patches(
    item: &Item,
    changes: &[(String, Option<ValueDoc>)],
) -> Result<Vec<(Span, Vec<u8>)>, String> {
    let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
    let mut appended: Vec<String> = Vec::new();
    for (name, value) in changes {
        let existing = item.arg(name);
        match (existing, value) {
            (Some(arg), Some(value)) => {
                let spelled = arg.name.as_deref().unwrap_or(name);
                let text = format!("{spelled} = {}", value.render());
                patches.push((arg.span, encode(&text)?));
            }
            (Some(arg), None) => {
                patches.push((arg_removal(item, arg.span), Vec::new()));
            }
            (None, Some(value)) => appended.push(format!("{name} = {}", value.render())),
            (None, None) => {}
        }
    }
    if !appended.is_empty() {
        let joined = appended.join(", ");
        if let (Some(_), Some(close)) = (item.args_span, item.close) {
            let at = item
                .args
                .iter()
                .map(|arg| arg.span.end)
                .max()
                .map(|end| end.min(close));
            match at {
                Some(at) => patches.push((Span::new(at, 0), encode(&format!(", {joined}"))?)),
                None => {
                    let start = item.args_span.map_or(close, |span| span.start);
                    patches.push((Span::new(start, 0), encode(&joined)?));
                }
            }
        } else {
            patches.push((
                Span::new(item.span.end, 0),
                encode(&format!(" {{{joined}}}"))?,
            ));
        }
    }
    Ok(patches)
}

/// Text as CP1252 bytes.
fn encode(text: &str) -> Result<Vec<u8>, String> {
    let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
    if unmappable {
        return Err("a character the scripts' CP1252 cannot hold".to_string());
    }
    Ok(bytes.into_owned())
}

/// The span to remove for argument `span` of `item`: the argument and the comma after it (or,
/// for the last one, the comma before it).
fn arg_removal(item: &Item, span: Span) -> Span {
    let after = item
        .args
        .iter()
        .map(|arg| arg.span)
        .filter(|other| other.start > span.start)
        .min_by_key(|other| other.start);
    match after {
        // Up to the next argument: this one and its comma.
        Some(next) => Span {
            start: span.start,
            end: next.start,
        },
        None => {
            let before = item
                .args
                .iter()
                .map(|arg| arg.span)
                .filter(|other| other.end <= span.start)
                .max_by_key(|other| other.end);
            match before {
                Some(previous) => Span {
                    start: previous.end,
                    end: span.end,
                },
                None => span,
            }
        }
    }
}

// ------------------------------------------------------------------ geometry of the text

/// The insertion that adds `text` at `time`.
fn insertion(
    src: &[u8],
    scene: &Cutscene,
    time: u32,
    text: &str,
) -> Result<(Span, Vec<u8>), String> {
    insertion_bytes(src, scene, time, &encode(text)?)
}

fn insertion_bytes(
    src: &[u8],
    scene: &Cutscene,
    time: u32,
    text: &[u8],
) -> Result<(Span, Vec<u8>), String> {
    let join = |parts: &[&[u8]]| parts.concat();
    if let Some(step) = scene.steps.iter().find(|step| step.key == time) {
        let key_indent = indent_of(src, step.key_span.start);
        if let Some(last) = step.items.last() {
            let item_indent = indent_of(src, last.span.start);
            let bytes = join(&[b",\n", &item_indent, text]);
            return Ok((Span::new(last.span.end, 0), bytes));
        }
        let mut inner = key_indent.clone();
        inner.push(b'\t');
        let bytes = join(&[b"\n", &inner, text, b",\n", &key_indent]);
        let interior = src.get(step.body.start..step.body.end).unwrap_or_default();
        // An empty body is replaced; one that holds a comment keeps it.
        let span = if interior.trim_ascii().is_empty() {
            Span::new(step.body.start, step.body.end - step.body.start)
        } else {
            Span::new(step.body.end, 0)
        };
        return Ok((span, bytes));
    }
    // A new step among the scene's keys.
    let next = scene
        .steps
        .iter()
        .filter(|step| step.key > time)
        .min_by_key(|step| step.key);
    if let Some(next) = next {
        let indent = indent_of(src, next.key_span.start);
        let entry = step_text(time, text, &indent);
        let at = open_bracket(src, next.key_span.start);
        let bytes = join(&[&entry, b",\n", &indent]);
        return Ok((Span::new(at, 0), bytes));
    }
    if let Some(last) = scene.steps.iter().max_by_key(|step| step.body.end) {
        let indent = indent_of(src, last.key_span.start);
        let entry = step_text(time, text, &indent);
        let bytes = join(&[b",\n", &indent, &entry]);
        return Ok((Span::new(last.body.end + 1, 0), bytes));
    }
    let timed = scene.timed.ok_or("this scene has no TimedActions table")?;
    let entry = step_text(time, text, b"\t\t");
    let bytes = join(&[b"\n\t\t", &entry, b",\n\t"]);
    Ok((Span::new(timed.end, 0), bytes))
}

/// `[time] = { text }` at `indent`, without a trailing comma.
fn step_text(time: u32, text: &[u8], indent: &[u8]) -> Vec<u8> {
    let mut out = format!("[{time}] =\n").into_bytes();
    out.extend_from_slice(indent);
    out.extend_from_slice(b"{\n");
    out.extend_from_slice(indent);
    out.extend_from_slice(b"\t");
    out.extend_from_slice(text);
    out.extend_from_slice(b",\n");
    out.extend_from_slice(indent);
    out.extend_from_slice(b"}");
    out
}

/// The whitespace at the start of the line holding `offset`.
fn indent_of(src: &[u8], offset: usize) -> Vec<u8> {
    let before = src.get(..offset.min(src.len())).unwrap_or_default();
    let line_start = before
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    src.get(line_start..offset.min(src.len()))
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte == b' ' || **byte == b'\t')
        .copied()
        .collect()
}

/// The offset of the `[` that opens the key whose number starts at `key_start`.
fn open_bracket(src: &[u8], key_start: usize) -> usize {
    src.get(..key_start)
        .unwrap_or_default()
        .iter()
        .rposition(|byte| *byte == b'[')
        .unwrap_or(key_start)
}

/// The span of a whole step entry `[key] = { … }` with its trailing comma and its line.
fn step_entry(src: &[u8], step: &Step) -> Span {
    let start = open_bracket(src, step.key_span.start);
    removal(
        src,
        Span {
            start,
            end: step.body.end + 1,
        },
    )
}

/// What to remove for an entry at `span`: the entry, the comma after it and, when the entry
/// stands alone on its line(s), the whole line.
fn removal(src: &[u8], span: Span) -> Span {
    let mut end = span.end;
    let mut probe = end;
    while src
        .get(probe)
        .is_some_and(|byte| *byte == b' ' || *byte == b'\t')
    {
        probe += 1;
    }
    if src.get(probe) == Some(&b',') {
        end = probe + 1;
        probe = end;
    }
    let mut tail = probe;
    while src
        .get(tail)
        .is_some_and(|byte| *byte == b' ' || *byte == b'\t' || *byte == b'\r')
    {
        tail += 1;
    }
    let ends_line = matches!(src.get(tail), Some(b'\n') | None);
    let before = src.get(..span.start).unwrap_or_default();
    let line_start = before
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let starts_line = src
        .get(line_start..span.start)
        .unwrap_or_default()
        .iter()
        .all(|byte| *byte == b' ' || *byte == b'\t');
    if ends_line && starts_line {
        let stop = if src.get(tail) == Some(&b'\n') {
            tail + 1
        } else {
            tail
        };
        return Span {
            start: line_start,
            end: stop,
        };
    }
    Span {
        start: span.start,
        end,
    }
}

/// Check a patched script: it must parse as Lua and hold as many scenes as before.
fn finish(before: &[u8], out: Vec<u8>, scenes: usize) -> Result<Vec<u8>, String> {
    let _ = before;
    sf_lua::check("cutscene.lua", &out)
        .map_err(|error| format!("the edited script does not parse: {error}"))?;
    let after = cutscenes(&out).len();
    if after != scenes {
        return Err(format!(
            "the edit changed the number of cutscenes ({scenes} -> {after}); it was not applied"
        ));
    }
    Ok(out)
}

// ------------------------------------------------------------------ drag logic

/// The time (GD steps) a drag lands on: the nearest `candidate` within `threshold_px`, else the
/// nearest whole second within it, else the nearest step.
///
/// `raw` is the pointer's time in GD steps (fractional), `px_per_gd` the horizontal scale.
pub fn snap_time(raw: f64, candidates: &[u32], px_per_gd: f32, threshold_px: f32) -> u32 {
    let raw = raw.max(0.0);
    let reach = f64::from(threshold_px) / f64::from(px_per_gd.max(1e-3));
    let mut best: Option<(f64, u32)> = None;
    for candidate in candidates {
        let distance = (f64::from(*candidate) - raw).abs();
        if distance <= reach && best.is_none_or(|(held, _)| distance < held) {
            best = Some((distance, *candidate));
        }
    }
    if let Some((_, time)) = best {
        return time;
    }
    let second = f64::from(GD_PER_SECOND);
    let whole = (raw / second).round() * second;
    if (whole - raw).abs() <= reach {
        return whole as u32;
    }
    raw.round() as u32
}

/// What the timeline offers a drag: the times already used by other blocks.
pub fn snap_candidates(scene: &Cutscene, ignoring: &[Slot]) -> Vec<u32> {
    let mut out = Vec::new();
    for (step_index, step) in scene.steps.iter().enumerate() {
        let every_ignored = !step.items.is_empty()
            && (0..step.items.len()).all(|item| {
                ignoring.contains(&Slot {
                    step: step_index,
                    item,
                })
            });
        if !every_ignored {
            out.push(step.key);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// A time as seconds text for a drag's tooltip.
pub fn time_text(gd: u32) -> String {
    format!(
        "{} s",
        number_text(f64::from(gd) / f64::from(GD_PER_SECOND))
    )
}

/// Whether an argument value is a plain number or text the form can show as such.
pub fn plain(value: &Value) -> bool {
    matches!(
        value,
        Value::Number { .. } | Value::Text { .. } | Value::Word { .. } | Value::Bool(_)
    )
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

    const SCRIPT: &str = "CreateCutScene\n{\n\tName = \"T\", CameraScript = \"\", PlayOnlyOnce = TRUE,\n\tBeginConditions = {},\n\tBeginActions = {},\n\tTimedActions =\n\t{\n\t\t[0] = {},\n\t\t[20] =\n\t\t{\n\t\t\tGoto {X = 1, Y = 2, NpcId = 5},\n\t\t\tLookAtFigure {NpcId = 5, Target = 0},\n\t\t},\n\t\t[50] =\n\t\t{\n\t\t\tPlaySound {Sound = \"SoundX\"},\n\t\t},\n\t},\n}\n";

    fn names(src: &[u8]) -> Vec<(u32, Vec<String>)> {
        cutscenes(src)[0]
            .steps
            .iter()
            .map(|step| {
                (
                    step.key,
                    step.items.iter().map(|item| item.name.clone()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn an_action_joins_an_existing_step() {
        let out = add_action(SCRIPT.as_bytes(), 0, 20, "Vanish {NpcId = 5}").unwrap();
        assert_eq!(
            names(&out)[1],
            (
                20,
                vec!["Goto".into(), "LookAtFigure".into(), "Vanish".into()]
            )
        );
        // An empty step takes it too.
        let out = add_action(SCRIPT.as_bytes(), 0, 0, "Vanish {NpcId = 5}").unwrap();
        assert_eq!(names(&out)[0], (0, vec!["Vanish".to_string()]));
    }

    #[test]
    fn an_action_at_a_new_time_makes_a_step_in_key_order() {
        let out = add_action(SCRIPT.as_bytes(), 0, 35, "Vanish {NpcId = 5}").unwrap();
        let keys: Vec<u32> = names(&out).iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, vec![0, 20, 35, 50]);
        // After the last step.
        let out = add_action(SCRIPT.as_bytes(), 0, 90, "Vanish {NpcId = 5}").unwrap();
        let keys: Vec<u32> = names(&out).iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, vec![0, 20, 50, 90]);
        // Everything else stays byte for byte.
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Goto {X = 1, Y = 2, NpcId = 5},\n\t\t\tLookAtFigure"));
        // No steps at all.
        let bare = "CreateCutScene{Name = \"A\", TimedActions = {}}";
        let out = add_action(bare.as_bytes(), 0, 10, "Vanish {NpcId = 5}").unwrap();
        assert_eq!(names(&out), vec![(10, vec!["Vanish".to_string()])]);
    }

    #[test]
    fn removing_keeps_the_rest_and_drops_an_emptied_middle_step() {
        let out = remove_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 1, item: 0 }]).unwrap();
        assert_eq!(names(&out)[1], (20, vec!["LookAtFigure".to_string()]));
        // Both actions of step 20: the step goes (it is neither first nor last).
        let out = remove_actions(
            SCRIPT.as_bytes(),
            0,
            &[Slot { step: 1, item: 0 }, Slot { step: 1, item: 1 }],
        )
        .unwrap();
        let keys: Vec<u32> = names(&out).iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, vec![0, 50]);
        // The last step keeps its key: it is the scene's end.
        let out = remove_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 2, item: 0 }]).unwrap();
        assert_eq!(names(&out)[2], (50, Vec::<String>::new()));
        assert!(remove_actions(SCRIPT.as_bytes(), 0, &[]).is_err());
        assert!(remove_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 9, item: 0 }]).is_err());
    }

    #[test]
    fn moving_in_time_lands_in_the_step_of_the_new_time() {
        let (out, slots) =
            move_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 1, item: 0 }], 30).unwrap();
        // Goto moved from 20 to 50.
        let table = names(&out);
        assert_eq!(table[1], (20, vec!["LookAtFigure".to_string()]));
        assert_eq!(table[2], (50, vec!["PlaySound".into(), "Goto".into()]));
        let found = cutscenes(&out);
        let moved = &found[0].steps[slots[0].step].items[slots[0].item];
        assert_eq!(moved.name, "Goto");
        assert_eq!(moved.number("X"), Some(1.0));
        // Both actions of a step, to a time that has no step yet.
        let (out, slots) = move_actions(
            SCRIPT.as_bytes(),
            0,
            &[Slot { step: 1, item: 0 }, Slot { step: 1, item: 1 }],
            -5,
        )
        .unwrap();
        let keys: Vec<u32> = names(&out).iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, vec![0, 15, 50]);
        assert_eq!(slots.len(), 2);
        // Before zero clamps to zero.
        let (out, _) =
            move_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 2, item: 0 }], -500).unwrap();
        assert_eq!(names(&out)[0], (0, vec!["PlaySound".to_string()]));
        // No movement is a no-op.
        let (same, _) =
            move_actions(SCRIPT.as_bytes(), 0, &[Slot { step: 2, item: 0 }], 0).unwrap();
        assert_eq!(same, SCRIPT.as_bytes());
    }

    #[test]
    fn moving_an_action_keeps_its_cp1252_bytes() {
        // The scripts are CP1252: "Töne" holds 0xF6, which is not a UTF-8 byte. A drag used to
        // round the action through `String::from_utf8_lossy` and write back U+FFFD.
        let mut script = SCRIPT.as_bytes().to_vec();
        let at = script
            .windows(6)
            .position(|w| w == b"SoundX")
            .expect("the sound name");
        script.splice(at..at + 6, [b'T', 0xF6, b'n', b'e']);
        let (out, slots) =
            move_actions(&script, 0, &[Slot { step: 2, item: 0 }], 10).expect("moved");
        assert!(
            !out.windows(3).any(|w| w == [0xEF, 0xBF, 0xBD]),
            "the byte was replaced (U+FFFD)"
        );
        assert!(
            out.windows(4).any(|w| w == [b'T', 0xF6, b'n', b'e']),
            "the CP1252 text survives"
        );
        let found = cutscenes(&out);
        let moved = &found[0].steps[slots[0].step].items[slots[0].item];
        assert_eq!(moved.name, "PlaySound");
    }

    #[test]
    fn arguments_are_set_added_and_removed() {
        let slot = Slot { step: 1, item: 0 };
        let out = set_arguments(
            SCRIPT.as_bytes(),
            0,
            slot,
            &[
                ("X".to_string(), Some(ValueDoc::Number(69.0))),
                ("WalkMode".to_string(), Some(ValueDoc::Word("Run".into()))),
                ("NpcId".to_string(), None),
            ],
        )
        .unwrap();
        let found = cutscenes(&out);
        let goto = &found[0].steps[1].items[0];
        assert_eq!(goto.number("X"), Some(69.0));
        assert_eq!(goto.word("WalkMode"), Some("Run"));
        assert!(goto.arg("NpcId").is_none());
        assert_eq!(goto.number("Y"), Some(2.0));
        // The neighbour is untouched.
        assert_eq!(found[0].steps[1].items[1].number("NpcId"), Some(5.0));
        // An action without a table gets one.
        let bare = "CreateCutScene{Name = \"A\", TimedActions = { [0] = { WaitForEndOfSpeech } }}";
        let out = set_arguments(
            bare.as_bytes(),
            0,
            Slot { step: 0, item: 0 },
            &[("Seconds".to_string(), Some(ValueDoc::Number(2.0)))],
        )
        .unwrap();
        assert_eq!(
            cutscenes(&out)[0].steps[0].items[0].number("Seconds"),
            Some(2.0)
        );
    }

    #[test]
    fn a_patch_that_breaks_the_script_is_refused() {
        // An unmappable character.
        let slot = Slot { step: 1, item: 0 };
        let result = set_arguments(
            SCRIPT.as_bytes(),
            0,
            slot,
            &[("Name".to_string(), Some(ValueDoc::Raw("\u{4e2d}".into())))],
        );
        assert!(result.is_err());
        assert!(add_action(SCRIPT.as_bytes(), 3, 10, "X {}").is_err());
    }

    #[test]
    fn the_start_trigger_is_replaced_and_cleared() {
        let one =
            vec!["PlayerUnitInRange {X = 171, Y = 214, Range = 8, UpdateInterval = 5}".to_string()];
        let out = set_begin_conditions(SCRIPT.as_bytes(), 0, &one).expect("written");
        let scene = &cutscenes(&out)[0];
        assert_eq!(scene.begin_conditions.len(), 1);
        assert_eq!(scene.begin_conditions[0].name, "PlayerUnitInRange");
        assert_eq!(scene.begin_conditions[0].number("X"), Some(171.0));
        assert_eq!(scene.steps.len(), 3, "the steps are untouched");
        // A string with a brace and a comment with one do not end the table early.
        let tricky = SCRIPT.replace(
            "BeginConditions = {}",
            "BeginConditions = { -- a } comment\n\t\tIsGlobalFlagTrue {Name = \"a}b\"},\n\t}",
        );
        let out = set_begin_conditions(tricky.as_bytes(), 0, &one).expect("replaced");
        assert_eq!(cutscenes(&out)[0].begin_conditions.len(), 1);
        let cleared = set_begin_conditions(&out, 0, &[]).expect("cleared");
        assert!(cutscenes(&cleared)[0].begin_conditions.is_empty());
        assert_eq!(cutscenes(&cleared)[0].steps.len(), 3);
    }

    #[test]
    fn a_camera_program_is_defined_before_the_scene_that_names_it() {
        let text = "\n  Camera:ScriptReset()\n  Camera:ScriptAddSpline(0,5,1,\"script\\\\p1\\\\n0_CamX.lua\")\n  Camera:ScriptStart()\n";
        let out = add_program(SCRIPT.as_bytes(), 0, "CamX", text).expect("defined");
        let sites = super::super::parse::programs(&out);
        let program = sites.get("CamX").expect("read back");
        assert_eq!(program.flights.len(), 1);
        let at = String::from_utf8_lossy(&out)
            .find("CamX =")
            .expect("the definition");
        assert!(at < cutscenes(&out)[0].span.start);
        assert!(add_program(&out, 0, "CamX", text).is_err(), "twice");
        assert!(add_program(SCRIPT.as_bytes(), 0, "2Bad", text).is_err());
    }

    #[test]
    fn snapping_prefers_blocks_then_whole_seconds_then_steps() {
        // 4 px per GD step, 6 px reach = 1.5 steps.
        assert_eq!(snap_time(19.0, &[20, 50], 4.0, 6.0), 20);
        assert_eq!(snap_time(48.9, &[20, 50], 4.0, 6.0), 50);
        // Near a whole second but no block.
        assert_eq!(snap_time(31.2, &[20, 50], 4.0, 6.0), 30);
        // Between: the plain step.
        assert_eq!(snap_time(35.4, &[20, 50], 4.0, 6.0), 35);
        // Negative clamps.
        assert_eq!(snap_time(-7.0, &[], 4.0, 6.0), 0);
        // Zoomed far out the reach is wide: a block wins from afar.
        assert_eq!(snap_time(40.0, &[50], 0.5, 6.0), 50);
    }

    #[test]
    fn candidates_leave_out_the_steps_a_drag_is_moving() {
        let found = cutscenes(SCRIPT.as_bytes());
        let all = snap_candidates(&found[0], &[]);
        assert_eq!(all, vec![0, 20, 50]);
        let lone = snap_candidates(&found[0], &[Slot { step: 2, item: 0 }]);
        assert_eq!(lone, vec![0, 20]);
        let part = snap_candidates(&found[0], &[Slot { step: 1, item: 0 }]);
        assert_eq!(part, vec![0, 20, 50]);
        assert_eq!(time_text(25), "2.5 s");
    }
}
