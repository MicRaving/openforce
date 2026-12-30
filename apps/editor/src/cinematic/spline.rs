// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera spline file: the third program a flight names, decoded and edited (M-E6).
//!
//! A `ScriptAddSpline(since, until, speed, file)` call inside a camera program
//! (CUTSCENE-01-06) names a **file**, and that file is a second program the engine reads: the
//! `.lua` text under the install's `script/` tree (`script\p63\n0_CameraTheBeginningI.lua`).
//! The engine loads the text through its Lua VM (`0x007E76C0`, `DrwCamera.cpp` line `0x8e6`:
//! *"Error loading spline definition. Error is safe to ignore! Camera file is %s"*), and the
//! chunk adds its points by calling `Camera:MotionSpline_*`; the spline files ship as **source
//! text**, not as bytecode. The shape every shipped file has:
//!
//! ```text
//! --<Preparing>---   Camera:MotionSpline_Reset()
//!                   Camera:MotionSpline_SetBehaviour( 0 )
//! --<Setup Spline>-- Camera:MotionSpline_AddSplinePoint( x , y , z , t , [[script]] )
//! --<Setup Cursor>-- Camera:MotionSpline_SetMovementLength( v )
//!                   Camera:MotionSpline_SetCorrection( v )
//!                   Camera:MotionSpline_SetSlowDown( v )
//! ```
//!
//! What a point carries is established in `sf_script::motion_spline` and this module follows it:
//!
//! * **`x, y, z`** — the camera's position in the map's world frame (the frame the camera's eye
//!   is led in, `sf_render::motion_spline`), in map units.
//! * **the fourth number** — a **time in seconds**, written by the engine at `CDrwSplinePoint
//!   +0x24` and never read by an evaluator (`WAH-11-R1`); it is dead data that the file format
//!   carries, so this module preserves it and lets a modder change it, and the path view does not
//!   use it (the flight's clock is its `since`/`until` window).
//! * **the fifth argument** — the point's mini-program of `Camera:ScriptSpline*` calls, of which
//!   the look-at is the one this editor edits: `ScriptSplineLookAtPosition(x, y, z)` (the
//!   camera's aim point), `ScriptSplineLookAtNpc(id)` (a figure) or `ScriptSplineLookAtSpline()`
//!   (the camera's own path, `LOOK_AHEAD_SECONDS` = 0.1 s ahead). The engine runs the text when
//!   the camera crosses the point (`0x007E9DCD`), and a text its Lua cannot compile runs nothing
//!   (`0x007E9DE0`) — four shipped flights are in that state; this module keeps such a text
//!   verbatim and reports it as a note.
//!
//! Bounds and units are the engine's: a point is `0x28` bytes and `CDrwSpline::IsValid`
//! (`0x8B98C0`) requires `end - begin >= 0xA0`, i.e. at least [`MIN_POINTS`] points; a flight's
//! clock is its window, not the file's `SetMovementLength` (`0x7E4083` overwrites that field).
//!
//! # Why spans
//!
//! The editor writes into a **mod's copy** of the file (`docs/MODS.md` §4) and a modder's diff
//! should show only what was edited. So the reader keeps the byte range of every number, string
//! and call it read, and an edit splices exactly those bytes ([`apply`]); the rest of the file
//! stays byte for byte, including its comments and formatting. [`render`] is the canonical
//! writer, used only for a file this editor creates (a scene's own copy of a spline).

use std::path::{Path, PathBuf};

use super::parse::Span;

/// The largest spline file this editor reads or writes.
///
/// A stated bound, not a measurement (the largest shipped file is a few kilobytes): it keeps a
/// corrupt or hostile file from making the editor allocate without limit.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// The largest number of points one file may hold.
pub const MAX_POINTS: usize = 4096;

/// The fewest points a spline may have and still be valid for the engine.
///
/// `CDrwSpline::IsValid` (`0x8B98C0`) tests `(end - begin) > 0x9F`, and a point is `0x28` bytes,
/// so four points is the engine's minimum.
pub const MIN_POINTS: usize = 4;

/// The receiver every spline call names.
pub const RECEIVER: &str = "Camera";

/// The look-at the engine resolves from a point's mini-program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// `ScriptSplineLookAtPosition(x, y, z)`: an aim point in the map's world frame.
    Position([f64; 3]),
    /// `ScriptSplineLookAtNpc(npc)`: the figure the camera keeps in view.
    Figure(u32),
    /// `ScriptSplineLookAtSpline()`: the camera's own path, 0.1 s ahead.
    OwnPath,
}

impl Look {
    /// A word for the panel: "point (1.0, 2.0, 3.0)", "figure 3107", "the path ahead".
    pub fn label(&self) -> String {
        match self {
            Look::Position(point) => {
                format!("point ({:.1}, {:.1}, {:.1})", point[0], point[1], point[2])
            }
            Look::Figure(npc) => format!("figure {npc}"),
            Look::OwnPath => "the path ahead".to_string(),
        }
    }
}

/// A syntax failure: where, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplineError {
    /// Byte offset in the file.
    pub offset: usize,
    /// What was expected or exceeded.
    pub reason: String,
}

impl std::fmt::Display for SplineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "spline at byte {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for SplineError {}

/// Where a point's editable parts sit in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointSpans {
    /// The whole `Camera:MotionSpline_AddSplinePoint(…)` call.
    pub call: Span,
    /// The three position numbers, when the call states them.
    pub position: [Option<Span>; 3],
    /// The fourth number (the point's time), when the call states it.
    pub time: Option<Span>,
    /// The content of the `[[…]]` mini-program, when the call has one.
    pub script: Option<Span>,
    /// The look-at call inside the mini-program, when it has one.
    pub look_call: Option<Span>,
    /// The three numbers of `ScriptSplineLookAtPosition`, when the look is a position.
    pub look_args: [Option<Span>; 3],
}

impl Default for PointSpans {
    fn default() -> Self {
        PointSpans {
            call: Span::new(0, 0),
            position: [None; 3],
            time: None,
            script: None,
            look_call: None,
            look_args: [None; 3],
        }
    }
}

/// One waypoint of the spline.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    /// The camera's position, or `None` for `AddSplinePointAtCamera()`.
    pub position: Option<[f64; 3]>,
    /// The fourth number: seconds, and dead data for evaluation (`WAH-11-R1`).
    pub time: Option<f64>,
    /// The point's look-at, when its mini-program states one.
    pub look: Option<Look>,
    /// The point's mini-program, verbatim (empty when the block is empty or absent).
    pub script: String,
    /// Whether the mini-program is text the engine's Lua cannot compile (it then runs nothing
    /// for the point and the flight carries on).
    pub broken: bool,
    /// Where the pieces above sit in the file.
    pub spans: PointSpans,
    /// A note about this point that the panel shows (a text the engine cannot compile).
    pub note: Option<String>,
}

impl Point {
    /// A one-line description for the list: position, time and look.
    pub fn describe(&self) -> String {
        let place = match self.position {
            Some(point) => format!("({:.1}, {:.1}, {:.1})", point[0], point[1], point[2]),
            None => "at the camera".to_string(),
        };
        let time = match self.time {
            Some(time) => format!(", {time:.1} s"),
            None => String::new(),
        };
        let look = match &self.look {
            Some(look) => format!(", looks at {}", look.label()),
            None => String::new(),
        };
        format!("{place}{time}{look}")
    }
}

/// A parsed spline file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spline {
    /// The points, in the order the file adds them: the curve's control points.
    pub points: Vec<Point>,
    /// `SetMovementLength`: seconds, the movement's own length (a flight's clock is its window).
    pub movement_length: Option<f64>,
    /// `SetBehaviour`: 0 in 791 shipped files, 1 in 8; carried, not interpreted.
    pub behaviour: Option<f64>,
    /// `SetCorrection`: carried, not interpreted.
    pub correction: Option<f64>,
    /// `SetSlowDown`: the end-of-flight ease in seconds (`cursor+0x44`); carried.
    pub slowdown: Option<f64>,
    /// What the file says that the editor does not read.
    pub notes: Vec<String>,
    /// The file's size in bytes.
    pub bytes: usize,
}

/// The values of a spline without their byte spans: what an edit is checked against.
#[derive(Clone, Debug, PartialEq)]
struct Essence {
    points: Vec<PointShape>,
    movement_length: Option<f64>,
    behaviour: Option<f64>,
    correction: Option<f64>,
    slowdown: Option<f64>,
}

/// One point's values, without the bytes they came from.
#[derive(Clone, Debug, PartialEq)]
struct PointShape {
    position: Option<[f64; 3]>,
    time: Option<f64>,
    look: Option<Look>,
    script: String,
}

impl Spline {
    /// The values, ignoring where they sit in the file.
    fn essence(&self) -> Essence {
        Essence {
            points: self
                .points
                .iter()
                .map(|point| PointShape {
                    position: point.position,
                    time: point.time,
                    look: point.look,
                    script: point.script.clone(),
                })
                .collect(),
            movement_length: self.movement_length,
            behaviour: self.behaviour,
            correction: self.correction,
            slowdown: self.slowdown,
        }
    }

    /// The points that state a position: what the path view draws.
    pub fn placed(&self) -> Vec<(usize, [f64; 3])> {
        self.points
            .iter()
            .enumerate()
            .filter_map(|(index, point)| point.position.map(|point| (index, point)))
            .collect()
    }

    /// Whether the engine would accept the spline (`CDrwSpline::IsValid`, `0x8B98C0`).
    pub fn valid(&self) -> bool {
        self.points.len() >= MIN_POINTS
    }

    /// Whether any point's mini-program is text the engine's Lua cannot compile.
    pub fn unreadable_scripts(&self) -> usize {
        self.points.iter().filter(|point| point.broken).count()
    }
}

// ---------------------------------------------------------------- scanning

/// A byte cursor over a slice; every step is bounds-checked (`AGENTS.md`, rule "No panics on input").
struct Scan<'a> {
    src: &'a [u8],
    /// The end of the region this cursor reads (the file, or a point's script block).
    end: usize,
}

impl<'a> Scan<'a> {
    fn new(src: &'a [u8], end: usize) -> Self {
        Scan {
            src,
            end: end.min(src.len()),
        }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        if at < self.end {
            self.src.get(at).copied()
        } else {
            None
        }
    }

    fn text(&self, span: Span) -> &'a str {
        let end = span.end.min(self.end).min(self.src.len());
        if span.start > end {
            return "";
        }
        std::str::from_utf8(self.src.get(span.start..end).unwrap_or_default()).unwrap_or_default()
    }

    fn starts_with(&self, at: usize, needle: &[u8]) -> bool {
        at.saturating_add(needle.len()) <= self.end
            && self.src.get(at..at.saturating_add(needle.len())) == Some(needle)
    }

    /// Skip whitespace and comments (`--` to the line's end, `--[[ … ]]`).
    fn skip_trivia(&self, from: usize) -> usize {
        let mut at = from;
        loop {
            while self.byte(at).is_some_and(|byte| byte.is_ascii_whitespace()) {
                at += 1;
            }
            if self.byte(at) == Some(b'-') && self.byte(at + 1) == Some(b'-') {
                let mut i = at + 2;
                if self.byte(i) == Some(b'[') {
                    if let Some((content, level)) = long_open(self.src, i, self.end) {
                        i = long_close(self.src, content, level, self.end)
                            .map(|close| close + 2 + level)
                            .unwrap_or(self.end);
                        at = i;
                        continue;
                    }
                }
                while self.byte(i).is_some_and(|byte| byte != b'\n') {
                    i += 1;
                }
                at = i;
                continue;
            }
            return at;
        }
    }

    /// The name starting at `at` (`[A-Za-z0-9_.]`), and the offset after it.
    fn name(&self, at: usize) -> Option<(Span, usize)> {
        let mut i = at;
        while self
            .byte(i)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
        {
            i += 1;
        }
        if i == at {
            None
        } else {
            Some((Span::new(at, i - at), i))
        }
    }

    /// The offset of the `)` matching the `(` at `open`, skipping long brackets and strings.
    fn close_paren(&self, open: usize) -> Option<usize> {
        if self.byte(open) != Some(b'(') {
            return None;
        }
        let mut depth = 0usize;
        let mut at = open;
        while at < self.end {
            let byte = self.src.get(at).copied()?;
            if byte == b'[' {
                if let Some((content, level)) = long_open(self.src, at, self.end) {
                    at = long_close(self.src, content, level, self.end)? + 2 + level;
                    continue;
                }
            }
            if byte == b'"' || byte == b'\'' {
                at = quoted_close(self.src, at, self.end)? + 1;
                continue;
            }
            if byte == b'-' && self.byte(at + 1) == Some(b'-') {
                at = self.skip_trivia(at);
                continue;
            }
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(at);
                    }
                }
                _ => {}
            }
            at += 1;
        }
        None
    }

    /// The arguments of a call: each trimmed span between the parentheses, split at the commas
    /// that are outside strings, long brackets and nested parentheses.
    fn args(&self, open: usize, close: usize) -> Vec<Span> {
        let mut out = Vec::new();
        let from = open.saturating_add(1);
        if from >= close {
            return out;
        }
        let mut start = from;
        let mut at = from;
        let mut depth = 0usize;
        while at < close {
            let Some(byte) = self.src.get(at).copied() else {
                break;
            };
            if byte == b'[' {
                if let Some((content, level)) = long_open(self.src, at, close) {
                    at = long_close(self.src, content, level, close)
                        .map_or(close, |c| c + 2 + level);
                    continue;
                }
            }
            if byte == b'"' || byte == b'\'' {
                at = quoted_close(self.src, at, close).map_or(close, |c| c + 1);
                continue;
            }
            match byte {
                b'(' | b'{' => depth += 1,
                b')' | b'}' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    push_trimmed(&mut out, self.src, start, at);
                    start = at + 1;
                }
                _ => {}
            }
            at += 1;
        }
        push_trimmed(&mut out, self.src, start, close);
        out
    }
}

/// One `Receiver:Verb(…)` call, as the file writes it.
struct RawCall {
    verb: String,
    offset: usize,
    span: Span,
    args: Vec<Span>,
}

/// Push `[from, to)` with its surrounding whitespace trimmed, when it is not empty.
fn push_trimmed(out: &mut Vec<Span>, src: &[u8], from: usize, to: usize) {
    let mut start = from;
    let mut end = to.min(src.len());
    while start < end
        && src
            .get(start)
            .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        start += 1;
    }
    while end > start
        && src
            .get(end - 1)
            .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        end -= 1;
    }
    if start < end {
        out.push(Span { start, end });
    }
}

/// The content start and the `=` count of a long bracket opening at `at` (`[[`, `[==[`).
fn long_open(src: &[u8], at: usize, end: usize) -> Option<(usize, usize)> {
    if src.get(at) != Some(&b'[') {
        return None;
    }
    let mut level = 0usize;
    let mut i = at + 1;
    while i < end && src.get(i) == Some(&b'=') {
        level += 1;
        i += 1;
    }
    (i < end && src.get(i) == Some(&b'[')).then_some((i + 1, level))
}

/// The offset of the closing delimiter of a long bracket at `level`, from `from`.
fn long_close(src: &[u8], from: usize, level: usize, end: usize) -> Option<usize> {
    let mut at = from;
    while at < end {
        if src.get(at) == Some(&b']') {
            let mut i = at + 1;
            let mut equals = 0usize;
            while i < end && src.get(i) == Some(&b'=') {
                equals += 1;
                i += 1;
            }
            if equals == level && src.get(i) == Some(&b']') {
                return Some(at);
            }
        }
        at += 1;
    }
    None
}

/// The offset of the quote closing the string that starts at `at`.
fn quoted_close(src: &[u8], at: usize, end: usize) -> Option<usize> {
    let quote = *src.get(at)?;
    let mut i = at + 1;
    while i < end {
        match src.get(i)? {
            b'\\' => i += 2,
            byte if *byte == quote => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// Every `Receiver:Verb(…)` call of the region, in file order; garbage between calls is skipped.
///
/// This is the lenient reader for a point's mini-program: the engine stores that text and runs
/// it as a chunk when the camera crosses the point, so what it holds is the engine's business.
fn calls(scan: &Scan<'_>, from: usize) -> Vec<RawCall> {
    let mut out = Vec::new();
    let mut at = from;
    loop {
        at = scan.skip_trivia(at);
        if at >= scan.end {
            break;
        }
        let Some(call) = call_at(scan, at) else {
            at += 1;
            continue;
        };
        at = call.span.end;
        out.push(call);
    }
    out
}

/// Every call of the **file itself**, strictly: text that is not a call is a failure.
///
/// A spline file is a Lua chunk (`0x007E76C0`): the engine compiles the whole text before it runs
/// a single call, so a stray token anywhere in the file loses **every** point (it logs *"Error
/// loading spline definition. Error is safe to ignore! Camera file is %s"* and flies nothing). The
/// reader says so instead of reading past it; one shipped file is in that state.
fn calls_strict(scan: &Scan<'_>) -> Result<Vec<RawCall>, SplineError> {
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        at = scan.skip_trivia(at);
        if at >= scan.end {
            break;
        }
        let Some(call) = call_at(scan, at) else {
            let found = scan
                .src
                .get(at..(at + 24).min(scan.end))
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_default();
            return Err(SplineError {
                offset: at,
                reason: format!(
                    "the file has text that is not a `Camera:MotionSpline_*` call (`{}…`); a \
                     chunk the engine's Lua cannot compile adds no point at all",
                    found.trim_end()
                ),
            });
        };
        at = call.span.end;
        out.push(call);
    }
    Ok(out)
}

/// The call starting at `at`, when one does.
fn call_at(scan: &Scan<'_>, at: usize) -> Option<RawCall> {
    let (receiver, next) = scan.name(at)?;
    if scan.text(receiver) != RECEIVER {
        return None;
    }
    let mut i = scan.skip_trivia(next);
    if scan.byte(i) != Some(b':') {
        return None;
    }
    i = scan.skip_trivia(i + 1);
    let (verb, next) = scan.name(i)?;
    i = scan.skip_trivia(next);
    if scan.byte(i) != Some(b'(') {
        return None;
    }
    let close = scan.close_paren(i)?;
    let args = scan.args(i, close);
    Some(RawCall {
        verb: scan.text(verb).to_string(),
        offset: at,
        span: Span {
            start: at,
            end: close + 1,
        },
        args,
    })
}

/// A number an argument states, when it is one.
fn number_of(scan: &Scan<'_>, span: Span) -> Option<f64> {
    scan.text(span)
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// The content of a `[[…]]` argument, when it is one.
fn block_of(scan: &Scan<'_>, span: Span) -> Option<Span> {
    if scan.byte(span.start) != Some(b'[') {
        return None;
    }
    let (content, level) = long_open(scan.src, span.start, scan.end)?;
    let close = long_close(scan.src, content, level, scan.end)?;
    Some(Span {
        start: content,
        end: close,
    })
}

// ---------------------------------------------------------------- parsing

/// Read a spline file.
///
/// Refuses what it cannot represent: a file over [`MAX_FILE_BYTES`], more than [`MAX_POINTS`]
/// points, a call that is not one of the spline's seven verbs, and an argument that is not the
/// number or the `[[…]]` block that verb takes. A point's mini-program is **not** parsed for
/// meaning: its text is kept verbatim (the engine's Lua decides what runs), and the look-at call
/// inside it is found for the panel.
pub fn parse(src: &[u8]) -> Result<Spline, SplineError> {
    if src.len() > MAX_FILE_BYTES {
        return Err(SplineError {
            offset: 0,
            reason: format!("the file is longer than {MAX_FILE_BYTES} bytes"),
        });
    }
    let scan = Scan::new(src, src.len());
    let mut spline = Spline {
        bytes: src.len(),
        ..Spline::default()
    };
    for call in calls_strict(&scan)? {
        match call.verb.as_str() {
            "MotionSpline_Reset" => {
                reject_args(&scan, &call, 0)?;
                spline.points.clear();
                spline.movement_length = None;
                spline.behaviour = None;
                spline.correction = None;
                spline.slowdown = None;
            }
            "MotionSpline_SetBehaviour"
            | "MotionSpline_SetMovementLength"
            | "MotionSpline_SetCorrection"
            | "MotionSpline_SetSlowDown" => {
                reject_args(&scan, &call, 1)?;
                let value = call
                    .args
                    .first()
                    .and_then(|span| number_of(&scan, *span))
                    .ok_or_else(|| SplineError {
                        offset: call.offset,
                        reason: format!("`{}` takes one number", call.verb),
                    })?;
                match call.verb.as_str() {
                    "MotionSpline_SetBehaviour" => spline.behaviour = Some(value),
                    "MotionSpline_SetMovementLength" => spline.movement_length = Some(value),
                    "MotionSpline_SetCorrection" => spline.correction = Some(value),
                    _ => spline.slowdown = Some(value),
                }
            }
            "MotionSpline_AddSplinePoint" => {
                if spline.points.len() >= MAX_POINTS {
                    return Err(SplineError {
                        offset: call.offset,
                        reason: format!("the file adds more than {MAX_POINTS} points"),
                    });
                }
                let point = point_of(&scan, &call)?;
                spline.points.push(point);
            }
            "MotionSpline_AddSplinePointAtCamera" => {
                reject_args(&scan, &call, 0)?;
                if spline.points.len() >= MAX_POINTS {
                    return Err(SplineError {
                        offset: call.offset,
                        reason: format!("the file adds more than {MAX_POINTS} points"),
                    });
                }
                spline.points.push(Point {
                    position: None,
                    time: None,
                    look: None,
                    script: String::new(),
                    broken: false,
                    spans: PointSpans {
                        call: call.span,
                        ..PointSpans::default()
                    },
                    note: Some(
                        "this point is the camera's own position when the flight reaches it; the \
                         file stores no number for it"
                            .to_string(),
                    ),
                });
            }
            other => {
                return Err(SplineError {
                    offset: call.offset,
                    reason: format!(
                        "`{other}` is not a motion-spline call (the file's verbs are \
                         AddSplinePoint, AddSplinePointAtCamera, Reset, SetBehaviour, \
                         SetMovementLength, SetCorrection and SetSlowDown)"
                    ),
                })
            }
        }
    }
    if !spline.notes.is_empty() {
        spline.notes.dedup();
    }
    if spline.points.len() < MIN_POINTS {
        spline.notes.push(format!(
            "the file has {} point{}; a flight needs at least {MIN_POINTS}",
            spline.points.len(),
            crate::ui::widgets::plural_suffix(spline.points.len())
        ));
    }
    Ok(spline)
}

/// Refuse a call whose argument count is not `want`.
fn reject_args(_scan: &Scan<'_>, call: &RawCall, want: usize) -> Result<(), SplineError> {
    if call.args.len() == want {
        return Ok(());
    }
    Err(SplineError {
        offset: call.offset,
        reason: format!(
            "`{}` takes {want} argument{}, the call states {}",
            call.verb,
            crate::ui::widgets::plural_suffix(want),
            call.args.len()
        ),
    })
}

/// One `AddSplinePoint` call: three or four numbers and an optional `[[…]]` block.
fn point_of(scan: &Scan<'_>, call: &RawCall) -> Result<Point, SplineError> {
    let mut numbers: Vec<(f64, Span)> = Vec::new();
    let mut block: Option<Span> = None;
    let mut other: Vec<Span> = Vec::new();
    for span in &call.args {
        if let Some(value) = number_of(scan, *span) {
            numbers.push((value, *span));
        } else if block_of(scan, *span).is_some() {
            if block.is_some() {
                other.push(*span);
            } else {
                block = Some(*span);
            }
        } else {
            other.push(*span);
        }
    }
    let bad = |reason: String| SplineError {
        offset: call.offset,
        reason,
    };
    if !other.is_empty() {
        return Err(bad(format!(
            "`{}` has an argument that is neither a number nor a `[[…]]` block",
            call.verb
        )));
    }
    if numbers.len() < 3 || numbers.len() > 4 {
        return Err(bad(format!(
            "`{}` takes three or four numbers, the call states {}",
            call.verb,
            numbers.len()
        )));
    }
    let at = |index: usize| numbers.get(index).map(|(_, span)| *span);
    let position = [at(0), at(1), at(2)];
    let mut spans = PointSpans {
        call: call.span,
        position,
        time: at(3),
        ..PointSpans::default()
    };
    let script = match block.and_then(|span| block_of(scan, span)) {
        Some(content) => {
            spans.script = Some(content);
            scan.src
                .get(content.start..content.end.min(scan.end))
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_default()
        }
        None => String::new(),
    };
    let site = look_in(scan, spans.script);
    spans.look_call = site.call;
    spans.look_args = site.args;
    let broken = looks_broken(&script);
    let note = if broken {
        Some(
            "this point's mini-program is not text the engine's Lua can compile, so the \
             engine runs nothing for the point and the flight carries on"
                .to_string(),
        )
    } else {
        None
    };
    let [first, second, third] = [numbers.first(), numbers.get(1), numbers.get(2)];
    let (Some(first), Some(second), Some(third)) = (first, second, third) else {
        return Err(bad("the point states fewer than three numbers".to_string()));
    };
    Ok(Point {
        position: Some([first.0, second.0, third.0]),
        time: numbers.get(3).map(|(value, _)| *value),
        look: site.look,
        script,
        broken,
        spans,
        note,
    })
}

/// The look-at a point's mini-program states.
#[derive(Clone, Copy, Debug, Default)]
struct LookSite {
    look: Option<Look>,
    call: Option<Span>,
    args: [Option<Span>; 3],
}

/// The look-at of a point's script block (`content`, a span in `src`).
fn look_in(scan: &Scan<'_>, content: Option<Span>) -> LookSite {
    let Some(content) = content else {
        return LookSite::default();
    };
    let inside = Scan::new(scan.src, content.end);
    let mut found = LookSite::default();
    for call in calls(&inside, content.start) {
        match call.verb.as_str() {
            "ScriptSplineLookAtPosition" if found.look.is_none() => {
                let mut args = [None; 3];
                let mut values: Vec<f64> = Vec::with_capacity(3);
                for (index, span) in call.args.iter().take(3).enumerate() {
                    match number_of(&inside, *span) {
                        Some(value) => {
                            values.push(value);
                            if let Some(slot) = args.get_mut(index) {
                                *slot = Some(*span);
                            }
                        }
                        None => {
                            values.clear();
                            break;
                        }
                    }
                }
                if let [x, y, z] = values.as_slice() {
                    found.look = Some(Look::Position([*x, *y, *z]));
                    found.call = Some(call.span);
                    found.args = args;
                }
            }
            "ScriptSplineLookAtNpc" if found.look.is_none() => {
                let npc = call
                    .args
                    .first()
                    .and_then(|span| number_of(&inside, *span))
                    .filter(|npc| *npc >= 0.0 && *npc <= f64::from(u32::MAX));
                if let Some(npc) = npc {
                    found.look = Some(Look::Figure(npc as u32));
                    found.call = Some(call.span);
                }
            }
            "ScriptSplineLookAtSpline" if found.look.is_none() => {
                found.look = Some(Look::OwnPath);
                found.call = Some(call.span);
            }
            _ => {}
        }
    }
    found
}

/// Whether a mini-program's text is one the engine's Lua cannot compile.
///
/// The two shipped shapes are a stray `)` (the parentheses do not balance) and the template
/// placeholder `<MODIFIER[0..1]>` (a bare `<`), and both are caught here without a Lua parser:
/// balanced parentheses, no unmatched quote, and no angle-bracket placeholder.
fn looks_broken(script: &str) -> bool {
    if script.trim().is_empty() {
        return false;
    }
    if script.contains('<') {
        return true;
    }
    let mut depth = 0i64;
    let mut quote: Option<char> = None;
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(open) => {
                if c == '\\' {
                    let _ = chars.next();
                } else if c == open {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth < 0 {
                        return true;
                    }
                }
                _ => {}
            },
        }
    }
    depth != 0 || quote.is_some()
}

/// One look-at call as the file writes it, for a point that gains one.
fn look_call(value: [f64; 3]) -> String {
    format!(
        "Camera:ScriptSplineLookAtPosition({},{},{})",
        number_text(value[0]),
        number_text(value[1]),
        number_text(value[2])
    )
}

/// A number as the spline files write it: six decimals (`80.429344`), never an exponent.
fn number_text(value: f64) -> String {
    format!("{value:.6}")
}

/// The value the writer stores for `value`: six decimals, so a read-back compares equal to the
/// edit the author made (`number_text`'s own precision).
fn written_value(value: f64) -> f64 {
    let rounded = (value * 1e6).round() / 1e6;
    if rounded.is_finite() {
        rounded
    } else {
        value
    }
}

/// [`written_value`] for a position.
fn written_point(value: [f64; 3]) -> [f64; 3] {
    [
        written_value(value[0]),
        written_value(value[1]),
        written_value(value[2]),
    ]
}

// ---------------------------------------------------------------- writing

/// The canonical text of one point's call.
///
/// A point taken at the camera keeps its zero-argument call; a point with a position writes its
/// three numbers, its time when it has one, and its mini-program (empty as `[[]]`, the shape
/// 2,048 shipped points have).
fn point_text(point: &Point) -> String {
    let Some(position) = point.position else {
        return "   Camera:MotionSpline_AddSplinePointAtCamera()\n".to_string();
    };
    let mut text = format!(
        "   Camera:MotionSpline_AddSplinePoint( {} , {} , {}",
        number_text(position[0]),
        number_text(position[1]),
        number_text(position[2])
    );
    if let Some(time) = point.time {
        text.push_str(&format!(" , {}", number_text(time)));
    }
    text.push_str(&format!(" , [[{}]] )\n", point.script));
    text
}

/// The canonical text of a whole spline file: the writer for a file this editor creates.
///
/// The sections are the shipped files' own (`--<Preparing>`, `--<Setup Spline>` and
/// `--<Setup Cursor>`); a mini-program that contains `]]` cannot be written, because that is the
/// block's closing delimiter (no shipped one does).
pub fn render(spline: &Spline) -> Vec<u8> {
    let rule = "-".repeat(118);
    let mut text = String::new();
    text.push_str("-- Motion Spline Script:\n\n");
    text.push_str(&format!("--<Preparing>{rule}\n"));
    text.push_str("   Camera:MotionSpline_Reset()\n");
    text.push_str(&format!(
        "   Camera:MotionSpline_SetBehaviour( {} )\n",
        number_text(spline.behaviour.unwrap_or(0.0))
    ));
    text.push_str(&format!("--<Setup Spline>{rule}\n"));
    for point in &spline.points {
        text.push_str(&point_text(point));
    }
    text.push_str(&format!("--<Setup Cursor>{rule}\n"));
    if let Some(length) = spline.movement_length {
        text.push_str(&format!(
            "   Camera:MotionSpline_SetMovementLength( {} )\n",
            number_text(length)
        ));
    }
    if let Some(correction) = spline.correction {
        text.push_str(&format!(
            "   Camera:MotionSpline_SetCorrection( {} )\n",
            number_text(correction)
        ));
    }
    if let Some(slowdown) = spline.slowdown {
        text.push_str(&format!(
            "   Camera:MotionSpline_SetSlowDown( {} )\n",
            number_text(slowdown)
        ));
    }
    text.into_bytes()
}

// ---------------------------------------------------------------- edits

/// One change to a spline file.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Move point `index` to `position` (the three numbers of its call).
    MovePoint { index: usize, position: [f64; 3] },
    /// Set point `index`'s time (the fourth number, in seconds; dead data for the camera).
    RetimePoint { index: usize, time: f64 },
    /// Set (or clear) point `index`'s look-at. `Some` writes
    /// `ScriptSplineLookAtPosition(x, y, z)`; `None` removes the look-at call.
    LookAt {
        index: usize,
        look: Option<[f64; 3]>,
    },
    /// Insert a point after `index` (position, time and optional look-at).
    AddPoint {
        after: usize,
        position: [f64; 3],
        time: f64,
        look: Option<[f64; 3]>,
    },
    /// Remove point `index` and the line it sits on.
    RemovePoint { index: usize },
    /// The cursor section: the movement's own length, the correction and the end-of-flight ease.
    Cursor {
        length: Option<f64>,
        correction: Option<f64>,
        slowdown: Option<f64>,
    },
}

impl Edit {
    /// A one-line description, for the panel's notice.
    pub fn summary(&self) -> String {
        match self {
            Edit::MovePoint { index, position } => format!(
                "point {index} -> ({:.1}, {:.1}, {:.1})",
                position[0], position[1], position[2]
            ),
            Edit::RetimePoint { index, time } => format!("point {index} time -> {time:.1} s"),
            Edit::LookAt { index, look } => match look {
                Some(point) => format!(
                    "point {index} looks at ({:.1}, {:.1}, {:.1})",
                    point[0], point[1], point[2]
                ),
                None => format!("point {index} looks at nothing"),
            },
            Edit::AddPoint { after, .. } => format!("a point after {after}"),
            Edit::RemovePoint { index } => format!("point {index} removed"),
            Edit::Cursor { .. } => "the cursor section".to_string(),
        }
    }
}

/// Apply one edit to a spline file; every byte outside the edit is unchanged.
pub fn apply(src: &[u8], edit: &Edit) -> Result<Vec<u8>, String> {
    let before = parse(src).map_err(|error| error.to_string())?;
    let patches: Vec<(Span, Vec<u8>)> = match edit {
        Edit::MovePoint { index, position } => {
            let point = point_of_index(&before, *index)?;
            let mut patches = Vec::with_capacity(3);
            for (axis, value) in position.iter().enumerate() {
                let span = point
                    .spans
                    .position
                    .get(axis)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        format!(
                        "point {index} is the camera's own position; the file stores no number \
                         to move"
                    )
                    })?;
                patches.push((span, number_text(*value).into_bytes()));
            }
            patches
        }
        Edit::RetimePoint { index, time } => {
            let point = point_of_index(&before, *index)?;
            if !time.is_finite() || *time < 0.0 {
                return Err("the point's time is a number of seconds (not negative)".to_string());
            }
            match point.spans.time {
                Some(span) => vec![(span, number_text(*time).into_bytes())],
                None => {
                    if point.position.is_none() {
                        return Err(format!(
                            "point {index} is the camera's own position; it has no time field"
                        ));
                    }
                    let mut rewritten = point.clone();
                    rewritten.time = Some(*time);
                    vec![(point.spans.call, call_text(&rewritten).into_bytes())]
                }
            }
        }
        Edit::LookAt { index, look } => {
            let point = point_of_index(&before, *index)?;
            match look {
                Some(value) => {
                    if !value.iter().all(|axis| axis.is_finite()) {
                        return Err("the look-at point is not a finite position".to_string());
                    }
                    look_change(src, point, *value).0
                }
                None => {
                    let (removed, _) = cleared_script(src, point)
                        .ok_or_else(|| format!("point {index} has no look-at call to clear"))?;
                    vec![(removed, Vec::new())]
                }
            }
        }
        Edit::AddPoint {
            after,
            position,
            time,
            look,
        } => {
            let point = point_of_index(&before, *after)?;
            if !position.iter().all(|axis| axis.is_finite()) {
                return Err("the new point is not a finite position".to_string());
            }
            if !time.is_finite() || *time < 0.0 {
                return Err(
                    "the new point's time is a number of seconds (not negative)".to_string()
                );
            }
            let script = match look {
                Some(value) => {
                    if !value.iter().all(|axis| axis.is_finite()) {
                        return Err("the look-at point is not a finite position".to_string());
                    }
                    format!("{};\n", look_call(*value))
                }
                None => String::new(),
            };
            let added = Point {
                position: Some(*position),
                time: Some(*time),
                look: look.map(Look::Position),
                script,
                broken: false,
                spans: PointSpans::default(),
                note: None,
            };
            let at = line_end_after(src, point.spans.call.end);
            vec![(Span::new(at, 0), point_text(&added).into_bytes())]
        }
        Edit::RemovePoint { index } => {
            if before.points.len() <= 1 {
                return Err("a spline needs at least one point".to_string());
            }
            let point = point_of_index(&before, *index)?;
            vec![(line_removal(src, point.spans.call), Vec::new())]
        }
        Edit::Cursor {
            length,
            correction,
            slowdown,
        } => {
            let mut patches: Vec<(Span, Vec<u8>)> = Vec::new();
            let mut appended = String::new();
            for (name, value, existing) in [
                (
                    "MotionSpline_SetMovementLength",
                    length,
                    before.movement_length.map(|_| ()),
                ),
                (
                    "MotionSpline_SetCorrection",
                    correction,
                    before.correction.map(|_| ()),
                ),
                (
                    "MotionSpline_SetSlowDown",
                    slowdown,
                    before.slowdown.map(|_| ()),
                ),
            ] {
                let Some(value) = value else { continue };
                if !value.is_finite() || (name == "MotionSpline_SetMovementLength" && *value <= 0.0)
                {
                    return Err(format!("{name} is not a usable number ({value})"));
                }
                match existing {
                    Some(()) => {
                        let span = cursor_span(src, name).ok_or_else(|| {
                            format!("the file's `{name}` call could not be found to patch")
                        })?;
                        patches.push((span, number_text(*value).into_bytes()));
                    }
                    None => {
                        appended.push_str(&format!("   Camera:{name}( {} )\n", number_text(*value)))
                    }
                }
            }
            if !appended.is_empty() {
                let at = src.len();
                patches.push((Span::new(at, 0), format!("\n{appended}").into_bytes()));
            }
            if patches.is_empty() {
                return Err("the cursor edit changes nothing".to_string());
            }
            patches
        }
    };
    let out = splice(src, &patches)?;
    verify(src, &out, edit)?;
    Ok(out)
}

/// The point at `index`, or a message naming the file's point count.
fn point_of_index(spline: &Spline, index: usize) -> Result<&Point, String> {
    spline.points.get(index).ok_or_else(|| {
        format!(
            "the spline has {} point{}, not {index}",
            spline.points.len(),
            crate::ui::widgets::plural_suffix(spline.points.len())
        )
    })
}

/// The call text of a point, without the indentation and the newline of [`point_text`].
fn call_text(point: &Point) -> String {
    point_text(point).trim().to_string()
}

/// The patches that set a point's look-at, and the mini-program the point has after them.
fn look_change(src: &[u8], point: &Point, value: [f64; 3]) -> (Vec<(Span, Vec<u8>)>, String) {
    let in_script = |patches: &[(Span, Vec<u8>)]| {
        point.spans.script.map_or_else(
            || point.script.clone(),
            |content| script_after(src, content, patches),
        )
    };
    if point.spans.look_args.iter().all(Option::is_some) {
        let mut patches = Vec::with_capacity(3);
        for (axis, axis_value) in value.iter().enumerate() {
            if let Some(span) = point.spans.look_args.get(axis).copied().flatten() {
                patches.push((span, number_text(*axis_value).into_bytes()));
            }
        }
        let script = in_script(&patches);
        return (patches, script);
    }
    if let Some(call) = point.spans.look_call {
        let patches = vec![(call, look_call(value).into_bytes())];
        let script = in_script(&patches);
        return (patches, script);
    }
    if let Some(content) = point.spans.script {
        let patches = vec![(
            Span::new(content.start, 0),
            format!("{};\n", look_call(value)).into_bytes(),
        )];
        let script = in_script(&patches);
        return (patches, script);
    }
    // The point has no mini-program at all: its whole call is rewritten with one.
    let mut rewritten = point.clone();
    rewritten.script = format!("{};\n", look_call(value));
    rewritten.look = Some(Look::Position(value));
    (
        vec![(point.spans.call, call_text(&rewritten).into_bytes())],
        rewritten.script,
    )
}

/// The span a point's look-at call is deleted over, and the mini-program after the deletion.
fn cleared_script(src: &[u8], point: &Point) -> Option<(Span, String)> {
    let call = point.spans.look_call?;
    let removed = line_removal(src, call);
    let script = point.spans.script.map_or_else(String::new, |content| {
        script_after(src, content, &[(removed, Vec::new())])
    });
    Some((removed, script))
}

/// A point's mini-program after the patches inside it (spans are absolute file offsets).
fn script_after(src: &[u8], content: Span, patches: &[(Span, Vec<u8>)]) -> String {
    let mut out = src
        .get(content.start..content.end)
        .unwrap_or_default()
        .to_vec();
    let mut ordered: Vec<(Span, Vec<u8>)> = patches
        .iter()
        .filter(|(span, _)| span.start <= content.end && span.end >= content.start)
        .cloned()
        .collect();
    ordered.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    for (span, replacement) in ordered {
        let start = span.start.saturating_sub(content.start).min(out.len());
        let end = span.end.saturating_sub(content.start).min(out.len());
        if start <= end {
            out.splice(start..end, replacement);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Practice the edit on the parsed model, so the written file can be checked against it.
fn expected(src: &[u8], before: &Spline, edit: &Edit) -> Result<Essence, String> {
    let mut essence = before.essence();
    match edit {
        Edit::MovePoint { index, position } => {
            let point = essence
                .points
                .get_mut(*index)
                .ok_or_else(|| format!("the spline has no point {index}"))?;
            point.position = Some(written_point(*position));
        }
        Edit::RetimePoint { index, time } => {
            let point = essence
                .points
                .get_mut(*index)
                .ok_or_else(|| format!("the spline has no point {index}"))?;
            point.time = Some(written_value(*time));
        }
        Edit::LookAt { index, look } => {
            let point = point_of_index(before, *index)?;
            let (model, script) = match look {
                Some(value) => (
                    Some(Look::Position(written_point(*value))),
                    look_change(src, point, *value).1,
                ),
                None => (
                    None,
                    cleared_script(src, point)
                        .map(|(_, script)| script)
                        .ok_or_else(|| format!("point {index} has no look-at call to clear"))?,
                ),
            };
            let row = essence
                .points
                .get_mut(*index)
                .ok_or_else(|| format!("the spline has no point {index}"))?;
            row.look = model;
            row.script = script;
        }
        Edit::AddPoint {
            after,
            position,
            time,
            look,
        } => {
            let at = after.saturating_add(1).min(essence.points.len());
            let script = match look {
                Some(value) => format!("{};\n", look_call(*value)),
                None => String::new(),
            };
            essence.points.insert(
                at,
                PointShape {
                    position: Some(written_point(*position)),
                    time: Some(written_value(*time)),
                    look: look.map(|value| Look::Position(written_point(value))),
                    script,
                },
            );
        }
        Edit::RemovePoint { index } => {
            if *index >= essence.points.len() {
                return Err(format!("the spline has no point {index}"));
            }
            essence.points.remove(*index);
        }
        Edit::Cursor {
            length,
            correction,
            slowdown,
        } => {
            if let Some(value) = length {
                essence.movement_length = Some(*value);
            }
            if let Some(value) = correction {
                essence.correction = Some(*value);
            }
            if let Some(value) = slowdown {
                essence.slowdown = Some(*value);
            }
        }
    }
    Ok(essence)
}

/// Check that `out` reads back the edit `source` was patched with.
fn verify(source: &[u8], out: &[u8], edit: &Edit) -> Result<(), String> {
    let before = parse(source).map_err(|error| error.to_string())?;
    let want = expected(source, &before, edit)?;
    let after = parse(out).map_err(|error| format!("the patched spline does not read: {error}"))?;
    if after.essence() != want {
        return Err(format!(
            "the patched spline does not read back the edit ({})",
            edit.summary()
        ));
    }
    Ok(())
}

/// Apply replacements, from the end of the file towards its start so every span stays valid.
fn splice(src: &[u8], patches: &[(Span, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut ordered: Vec<(Span, Vec<u8>)> = patches.to_vec();
    ordered.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut out = src.to_vec();
    let mut limit = src.len();
    for (span, bytes) in ordered {
        if span.end > limit || span.start > span.end || span.end > src.len() {
            return Err("an edit's span is outside the file or overlaps another".to_string());
        }
        out.splice(span.start..span.end, bytes);
        limit = span.start;
    }
    Ok(out)
}

/// The span of the first `Camera:<name>( … )` call's single argument, for the cursor section.
fn cursor_span(src: &[u8], name: &str) -> Option<Span> {
    let scan = Scan::new(src, src.len());
    calls(&scan, 0)
        .into_iter()
        .find(|call| call.verb == name)
        .and_then(|call| call.args.first().copied())
}

/// The line the span sits on, and its trailing newline: what removing a call deletes.
///
/// The call's own terminator (`;`) and the spaces after it go with it; the whole line goes when
/// nothing else is on it.
fn line_removal(src: &[u8], span: Span) -> Span {
    let line_start = src
        .get(..span.start)
        .and_then(|before| before.iter().rposition(|byte| *byte == b'\n'))
        .map_or(0, |at| at + 1);
    let line_end = src
        .get(span.end..)
        .and_then(|after| after.iter().position(|byte| *byte == b'\n'))
        .map_or(src.len(), |at| span.end + at);
    let mut end = span.end;
    while src
        .get(end)
        .is_some_and(|byte| matches!(byte, b';' | b' ' | b'\t'))
    {
        end += 1;
    }
    let only_whitespace = |from: usize, to: usize| {
        src.get(from..to)
            .is_some_and(|bytes| bytes.iter().all(|byte| byte.is_ascii_whitespace()))
    };
    if only_whitespace(line_start, span.start) && only_whitespace(end, line_end) {
        Span {
            start: line_start,
            end: (line_end + 1).min(src.len()),
        }
    } else {
        Span {
            start: span.start,
            end: end.min(line_end),
        }
    }
}

/// The end of the line that holds `at` (the offset a new call is inserted at).
fn line_end_after(src: &[u8], at: usize) -> usize {
    src.get(at..)
        .and_then(|after| after.iter().position(|byte| *byte == b'\n'))
        .map_or(src.len(), |offset| at + offset + 1)
}

// ---------------------------------------------------------------- files

/// What a write produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// The file in the mod the edit was written to.
    pub file: PathBuf,
    /// The install's (or the corpus's) file was copied into the mod first.
    pub copied: bool,
    /// The points the written file reads back.
    pub points: usize,
}

/// The path components of a flight's file reference (`script\p63\n0_CameraTheBeginningI.lua`).
///
/// The reference is relative to the install's root and is refused when it is absolute, climbs out
/// of it (`..`) or names a drive: a write may only ever land under the mod folder.
pub fn relative_parts(reference: &str) -> Result<Vec<String>, String> {
    let text = reference.trim().replace('\\', "/");
    if text.is_empty() {
        return Err("the spline reference is empty".to_string());
    }
    if text.starts_with('/') || text.contains(':') {
        return Err(format!("`{reference}` is not a relative path"));
    }
    let mut parts = Vec::new();
    for part in text.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." {
            return Err(format!("`{reference}` leaves its folder"));
        }
        if part.len() > 120 {
            return Err(format!(
                "`{reference}` has a folder or file name over 120 bytes"
            ));
        }
        parts.push(part.to_string());
    }
    if parts.is_empty() {
        return Err("the spline reference names no file".to_string());
    }
    Ok(parts)
}

/// The file a reference names under `root`, matching each component's case.
///
/// The scripts are shipped from a Windows install and the cutscene scripts spell their paths in
/// any case (`script\p63\…` against `script/P63/…`), so every component is looked up
/// case-insensitively.
pub fn resolve(root: &Path, reference: &str) -> Option<PathBuf> {
    let parts = relative_parts(reference).ok()?;
    let mut path = root.to_path_buf();
    for part in &parts {
        let direct = path.join(part);
        if crate::staged::is_file(&direct) || crate::staged::is_dir(&direct) {
            path = direct;
            continue;
        }
        let mut found: Option<PathBuf> = None;
        if !crate::staged::is_dir(&path) {
            return None;
        }
        for entry in crate::staged::read_dir(&path) {
            let name = entry
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())?;
            if name.eq_ignore_ascii_case(part) {
                found = Some(entry);
                break;
            }
        }
        path = found?;
    }
    crate::staged::is_file(&path).then_some(path)
}

/// Read a spline from `root` (an install, the unpacked corpus, or a mod folder).
pub fn read(root: &Path, reference: &str) -> Result<(PathBuf, Spline), String> {
    let path = resolve(root, reference)
        .ok_or_else(|| format!("`{reference}` is not under {}", root.display()))?;
    let bytes =
        crate::staged::read(&path).ok_or_else(|| format!("{}: cannot be read", path.display()))?;
    let spline = parse(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((path, spline))
}

/// Patch a spline into the mod's copy of the file, reading the install's when the mod has none.
///
/// The flight's own reference is the target's path under the mod (`script/p63/<name>.lua`), so
/// the mod's copy shadows the install's on the next load (`docs/MODS.md` §4). The patched file is
/// read back through [`parse`] and checked with `sf_lua::check` before anything is written.
pub fn write(
    lua_root: &Path,
    mod_dir: &Path,
    reference: &str,
    edit: &Edit,
) -> Result<Written, String> {
    let parts = relative_parts(reference)?;
    let mut target = mod_dir.to_path_buf();
    for part in &parts {
        target.push(part);
    }
    let (source, copied) = if crate::staged::is_file(&target) {
        (target.clone(), false)
    } else {
        (
            resolve(lua_root, reference).ok_or_else(|| {
                format!(
                    "`{reference}` is neither in the mod nor under {}",
                    lua_root.display()
                )
            })?,
            true,
        )
    };
    let bytes = crate::staged::read(&source)
        .ok_or_else(|| format!("{}: cannot be read", source.display()))?;
    let patched = apply(&bytes, edit)?;
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "spline.lua".to_string());
    sf_lua::check(&name, &patched)
        .map_err(|error| format!("the patched spline is not a Lua chunk: {error}"))?;
    let points = parse(&patched)
        .map_err(|error| format!("the patched spline does not read: {error}"))?
        .points
        .len();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&target, &patched)
        .map_err(|error| format!("{}: {error}", target.display()))?;
    Ok(Written {
        file: target,
        copied,
        points,
    })
}

/// Write a whole spline under a new name in the mod (a scene's own copy).
///
/// Refuses a name that already exists in either tree: a copy never overwrites an authored file.
pub fn write_new(
    lua_root: &Path,
    mod_dir: &Path,
    reference: &str,
    spline: &Spline,
) -> Result<PathBuf, String> {
    let parts = relative_parts(reference)?;
    let mut target = mod_dir.to_path_buf();
    for part in &parts {
        target.push(part);
    }
    if crate::staged::exists(&target) || resolve(lua_root, reference).is_some() {
        return Err(format!("`{reference}` already exists"));
    }
    let bytes = render(spline);
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "spline.lua".to_string());
    sf_lua::check(&name, &bytes)
        .map_err(|error| format!("the written spline is not a Lua chunk: {error}"))?;
    let written =
        parse(&bytes).map_err(|error| format!("the written spline does not read: {error}"))?;
    if written.essence() != spline.essence() {
        return Err("the written spline does not read back what it was written from".to_string());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&target, &bytes)
        .map_err(|error| format!("{}: {error}", target.display()))?;
    Ok(target)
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

    /// The folder the platform scripts are read from (`script/` inside it).
    fn corpus_root() -> Option<PathBuf> {
        if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) {
            let root = PathBuf::from(corpus);
            if root.join("script").is_dir() {
                return Some(root);
            }
        }
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
        let root = super::super::parse::lua_root(&PathBuf::from(install));
        root.join("script").is_dir().then_some(root)
    }

    /// Every `.lua` under `script/` that adds motion-spline points.
    fn shipped(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(&root.join("script"), &mut files);
        files.sort();
        files
            .into_iter()
            .filter_map(|path| {
                let bytes = std::fs::read(&path).ok()?;
                let is_spline = bytes
                    .windows(b"MotionSpline_Reset".len())
                    .any(|window| window == b"MotionSpline_Reset");
                is_spline.then_some((path, bytes))
            })
            .collect()
    }

    const FIXTURE: &str = "-- Motion Spline Script:\n\n\
--<Preparing>----------------------------------------------------------\n\
   Camera:MotionSpline_Reset()\n\
   Camera:MotionSpline_SetBehaviour( 0 )\n\
--<Setup Spline>-------------------------------------------------------\n\
   Camera:MotionSpline_AddSplinePoint( 10.000000 , 20.000000 , 30.000000 , 1.500000 , [[Camera:ScriptSplineLookAtPosition(100.000,200.000,15.000);\n]] )\n\
   Camera:MotionSpline_AddSplinePoint( 11.000000 , 21.000000 , 31.000000 , 2.500000 , [[]] )\n\
   Camera:MotionSpline_AddSplinePoint( 12.000000 , 22.000000 , 32.000000 , 3.500000 , [[Camera:ScriptSplineLookAtNpc(7011);\n]] )\n\
   Camera:MotionSpline_AddSplinePoint( 13.000000 , 23.000000 , 33.000000 )\n\
--<Setup Cursor>-------------------------------------------------------\n\
   Camera:MotionSpline_SetMovementLength( 34.000000 )\n\
   Camera:MotionSpline_SetCorrection( 0.117188 )\n\
   Camera:MotionSpline_SetSlowDown( 0.000000 )\n";

    #[test]
    fn the_fixture_reads_its_points_and_looks() {
        let spline = parse(FIXTURE.as_bytes()).expect("the fixture reads");
        assert_eq!(spline.points.len(), 4);
        assert_eq!(spline.points[0].position, Some([10.0, 20.0, 30.0]));
        assert_eq!(spline.points[0].time, Some(1.5));
        assert_eq!(
            spline.points[0].look,
            Some(Look::Position([100.0, 200.0, 15.0]))
        );
        assert_eq!(spline.points[2].look, Some(Look::Figure(7011)));
        assert_eq!(spline.points[3].time, None);
        assert_eq!(spline.movement_length, Some(34.0));
        assert_eq!(spline.slowdown, Some(0.0));
        assert!(spline.valid());
        assert_eq!(spline.unreadable_scripts(), 0);
    }

    #[test]
    fn the_reader_and_writer_round_trip_the_fixture() {
        let spline = parse(FIXTURE.as_bytes()).expect("the fixture reads");
        let written = render(&spline);
        let again = parse(&written).expect("the written text reads");
        assert_eq!(again.essence(), spline.essence());
        let text = String::from_utf8(written).expect("the writer writes ASCII");
        assert!(text.contains("Camera:MotionSpline_AddSplinePoint( 10.000000 , 20.000000"));
        assert!(text.contains("ScriptSplineLookAtPosition(100.000,200.000,15.000)"));
    }

    #[test]
    fn a_point_taken_at_the_camera_is_kept_as_such() {
        let text =
            "-- x\n Camera:MotionSpline_Reset()\n Camera:MotionSpline_AddSplinePointAtCamera()\n";
        let spline = parse(text.as_bytes()).expect("the file reads");
        assert_eq!(spline.points.len(), 1);
        assert_eq!(spline.points[0].position, None);
        assert!(!spline.valid());
        // Moving it is refused by name, not guessed at.
        let error = apply(
            text.as_bytes(),
            &Edit::MovePoint {
                index: 0,
                position: [1.0, 2.0, 3.0],
            },
        )
        .expect_err("a point with no numbers cannot be moved");
        assert!(error.contains("camera's own position"), "{error}");
    }

    #[test]
    fn an_unknown_call_is_refused_by_name() {
        let text = "-- x\n Camera:MotionSpline_Reset()\n Camera:MotionSpline_Teleport( 1 )\n";
        let error = parse(text.as_bytes()).expect_err("an unknown verb is refused");
        assert!(error.reason.contains("MotionSpline_Teleport"), "{error}");
    }

    #[test]
    fn a_bad_point_argument_is_refused() {
        let text = " Camera:MotionSpline_Reset()\n Camera:MotionSpline_AddSplinePoint( 1 , 2 )\n";
        let error = parse(text.as_bytes()).expect_err("two numbers are not a point");
        assert!(error.reason.contains("three or four numbers"), "{error}");
        let text =
            " Camera:MotionSpline_Reset()\n Camera:MotionSpline_AddSplinePoint( 1 , 2 , 3 , x )\n";
        assert!(parse(text.as_bytes()).is_err());
        let huge = vec![b' '; MAX_FILE_BYTES + 1];
        assert!(parse(&huge).is_err());
    }

    #[test]
    fn moving_a_point_changes_only_its_three_numbers() {
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::MovePoint {
                index: 1,
                position: [11.5, 21.5, 31.5],
            },
        )
        .expect("the move writes");
        let text = String::from_utf8(out).expect("ASCII");
        assert!(text.contains(
            "Camera:MotionSpline_AddSplinePoint( 11.500000 , 21.500000 , 31.500000 , 2.500000"
        ));
        let spline = parse(text.as_bytes()).expect("the moved file reads");
        assert_eq!(spline.points[1].position, Some([11.5, 21.5, 31.5]));
        assert_eq!(spline.points[1].time, Some(2.5));
        assert_eq!(
            spline.points[0],
            parse(FIXTURE.as_bytes()).expect("before").points[0]
        );
    }

    #[test]
    fn retiming_a_point_writes_its_fourth_number_or_adds_one() {
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::RetimePoint {
                index: 1,
                time: 9.25,
            },
        )
        .expect("the retime writes");
        let spline = parse(&out).expect("the retimed file reads");
        assert_eq!(spline.points[1].time, Some(9.25));
        // The three-number point gains a time (and an empty block, the canonical shape).
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::RetimePoint {
                index: 3,
                time: 4.0,
            },
        )
        .expect("the retime writes");
        let spline = parse(&out).expect("the retimed file reads");
        assert_eq!(spline.points[3].time, Some(4.0));
        assert_eq!(spline.points[3].position, Some([13.0, 23.0, 33.0]));
    }

    #[test]
    fn a_look_at_is_replaced_added_and_cleared() {
        // Replaced: the three numbers of the existing position look change, nothing else.
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::LookAt {
                index: 0,
                look: Some([101.0, 201.0, 16.0]),
            },
        )
        .expect("the look writes");
        let text = String::from_utf8(out.clone()).expect("ASCII");
        assert!(text.contains("ScriptSplineLookAtPosition(101.000000,201.000000,16.000000)"));
        let spline = parse(&out).expect("reads");
        assert_eq!(
            spline.points[0].look,
            Some(Look::Position([101.0, 201.0, 16.0]))
        );
        // A figure look is replaced by a position look, the rest of the block kept.
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::LookAt {
                index: 2,
                look: Some([1.0, 2.0, 3.0]),
            },
        )
        .expect("the look writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(spline.points[2].look, Some(Look::Position([1.0, 2.0, 3.0])));
        // Added to an empty block.
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::LookAt {
                index: 1,
                look: Some([5.0, 6.0, 7.0]),
            },
        )
        .expect("the look writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(spline.points[1].look, Some(Look::Position([5.0, 6.0, 7.0])));
        // Added to a point with no block at all: the call gains one.
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::LookAt {
                index: 3,
                look: Some([8.0, 9.0, 10.0]),
            },
        )
        .expect("the look writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(
            spline.points[3].look,
            Some(Look::Position([8.0, 9.0, 10.0]))
        );
        // Cleared: the call goes and the block is empty again.
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::LookAt {
                index: 0,
                look: None,
            },
        )
        .expect("the clear writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(spline.points[0].look, None);
        assert!(spline.points[0].script.trim().is_empty());
    }

    #[test]
    fn a_point_is_added_after_another_and_removed_with_its_line() {
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::AddPoint {
                after: 1,
                position: [50.0, 60.0, 70.0],
                time: 5.0,
                look: Some([1.0, 2.0, 3.0]),
            },
        )
        .expect("the add writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(spline.points.len(), 5);
        assert_eq!(spline.points[2].position, Some([50.0, 60.0, 70.0]));
        assert_eq!(spline.points[2].time, Some(5.0));
        assert_eq!(spline.points[2].look, Some(Look::Position([1.0, 2.0, 3.0])));
        assert_eq!(spline.points[3].position, Some([12.0, 22.0, 32.0]));
        let out = apply(&out, &Edit::RemovePoint { index: 2 }).expect("the remove writes");
        let spline = parse(&out).expect("reads");
        assert_eq!(spline.points.len(), 4);
        assert_eq!(
            spline.essence(),
            parse(FIXTURE.as_bytes()).expect("before").essence()
        );
        // The file's line count is back to what it was: the newline went with the call.
        assert_eq!(
            out.iter().filter(|byte| **byte == b'\n').count(),
            FIXTURE
                .as_bytes()
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
        );
    }

    /// The writer stores six decimals, so an edit whose number is finer still applies and reads
    /// back as the number the file holds (the check may not refuse a view-derived value).
    #[test]
    fn an_edit_finer_than_the_file_s_precision_reads_back_rounded() {
        let out = apply(
            FIXTURE.as_bytes(),
            &Edit::AddPoint {
                after: 0,
                position: [12.345678901234, 2.0000004, 3.9999996],
                time: 1.2345678,
                look: Some([12.345678901234, 20.0000009, 30.0000001]),
            },
        )
        .expect("the add writes");
        let spline = parse(&out).expect("reads");
        let point = spline.points.get(1).expect("the inserted point");
        assert_eq!(point.position, Some([12.345679, 2.0, 4.0]));
        assert_eq!(point.time, Some(1.234568));
        assert_eq!(
            point.look,
            Some(Look::Position([12.345679, 20.000001, 30.0]))
        );
    }

    #[test]
    fn an_edit_that_cannot_read_back_is_refused() {
        let error = apply(
            FIXTURE.as_bytes(),
            &Edit::MovePoint {
                index: 9,
                position: [0.0; 3],
            },
        )
        .expect_err("there is no point 9");
        assert!(error.contains("4 points"), "{error}");
        // The cursor is clamped: a length of zero is refused.
        assert!(apply(
            FIXTURE.as_bytes(),
            &Edit::Cursor {
                length: Some(0.0),
                correction: None,
                slowdown: None
            }
        )
        .is_err());
    }

    #[test]
    fn a_reference_may_not_leave_the_mod_folder() {
        assert!(relative_parts(r"script\p63\a.lua").is_ok());
        assert_eq!(
            relative_parts(r"script\p63\a.lua").expect("relative"),
            ["script", "p63", "a.lua"]
        );
        for bad in [
            r"C:\install\script\a.lua",
            "/script/a.lua",
            r"script\..\..\a.lua",
            "",
        ] {
            assert!(relative_parts(bad).is_err(), "{bad} was accepted");
        }
    }

    /// The corpus round trip: every shipped spline reads, writes and reads back the same model,
    /// and the established reader (`sf_script::motion_spline`) agrees point for point.
    ///
    /// One shipped file is **not** a piece the engine's Lua can compile (a stray `)` after a
    /// long comment), so it adds no point at all in the engine; both readers refuse it, and the
    /// test pins that file by name.
    #[test]
    fn every_shipped_spline_round_trips() {
        let Some(root) = corpus_root() else {
            return;
        };
        let files = shipped(&root);
        assert_eq!(files.len(), 799, "the shipped spline files");
        let mut points = 0usize;
        let mut at_camera = 0usize;
        let mut with_block = 0usize;
        let mut unreadable = 0usize;
        let mut refused: Vec<PathBuf> = Vec::new();
        let mut accepted = 0usize;
        for (path, bytes) in &files {
            let text = String::from_utf8_lossy(bytes);
            let theirs = sf_script::motion_spline::parse(&text);
            let spline = match parse(bytes) {
                Ok(spline) => {
                    assert!(
                        theirs.is_ok(),
                        "{}: this reader accepts a file sf-script refuses: {}",
                        path.display(),
                        theirs.expect_err("refused")
                    );
                    spline
                }
                Err(error) => {
                    assert!(
                        theirs.is_err(),
                        "{}: sf-script reads a file this reader refuses: {error}",
                        path.display()
                    );
                    refused.push(path.clone());
                    continue;
                }
            };
            accepted += 1;
            points += spline.points.len();
            for point in &spline.points {
                if point.position.is_none() {
                    at_camera += 1;
                }
                if !point.script.is_empty() {
                    with_block += 1;
                }
                if point.broken {
                    unreadable += 1;
                }
            }
            let written = render(&spline);
            let again = parse(&written)
                .unwrap_or_else(|error| panic!("{} (written): {error}", path.display()));
            assert_eq!(
                again.essence(),
                spline.essence(),
                "{} did not round-trip",
                path.display()
            );
            let theirs = theirs.expect("already checked");
            assert_eq!(
                theirs.points().len(),
                spline.points.len(),
                "{} point count",
                path.display()
            );
            for (own, mine) in theirs.points().iter().zip(spline.points.iter()) {
                assert_eq!(own.position(), mine.position, "{}", path.display());
                assert_eq!(own.time(), mine.time, "{}", path.display());
            }
        }
        assert_eq!(
            refused.len(),
            2,
            "shipped splines that could not be read: {refused:?}"
        );
        assert!(refused
            .first()
            .is_some_and(|path| path.ends_with("P63/n3112_CameraRandolfI.lua")));
        assert!(refused
            .get(1)
            .is_some_and(|path| path.ends_with("P63/n3112_CameraRandolfIII.lua")));
        assert_eq!(accepted, 797);
        assert_eq!(points, 3533, "the shipped points");
        assert_eq!(at_camera, 1, "the camera-anchored points");
        assert_eq!(with_block, 1397, "the points with a mini-program");
        assert_eq!(
            unreadable, 5,
            "the points whose mini-program cannot compile"
        );
    }

    #[test]
    fn the_shipped_look_at_kinds_are_counted() {
        let Some(root) = corpus_root() else {
            return;
        };
        let files = shipped(&root);
        let mut position = 0usize;
        let mut figure = 0usize;
        let mut own_path = 0usize;
        let mut none = 0usize;
        let mut points = 0usize;
        for (_, bytes) in &files {
            let Ok(spline) = parse(bytes) else {
                continue;
            };
            for point in &spline.points {
                points += 1;
                match point.look {
                    Some(Look::Position(_)) => position += 1,
                    Some(Look::Figure(_)) => figure += 1,
                    Some(Look::OwnPath) => own_path += 1,
                    None => none += 1,
                }
            }
        }
        assert_eq!(position, 772, "position looks");
        assert_eq!(figure, 547, "figure looks");
        assert_eq!(own_path, 36, "own-path looks");
        assert_eq!(none, 2178, "points with no look-at");
        assert_eq!(position + figure + own_path + none, points);
        assert_eq!(points, 3533);
    }

    #[test]
    fn an_edit_of_a_shipped_spline_reads_back() {
        let Some(root) = corpus_root() else {
            return;
        };
        let path = root
            .join("script")
            .join("P63")
            .join("n0_CameraTheBeginningI.lua");
        let bytes = std::fs::read(&path).expect("the Greyfell opening's first flight is shipped");
        let before = parse(&bytes).expect("it reads");
        assert_eq!(before.points.len(), 4);
        assert_eq!(
            before.points[0].position,
            Some([80.429344, 323.095734, 39.053543])
        );
        let out = apply(
            &bytes,
            &Edit::MovePoint {
                index: 0,
                position: [80.0, 323.0, 39.5],
            },
        )
        .expect("the move writes");
        let after = parse(&out).expect("the moved file reads");
        assert_eq!(after.points[0].position, Some([80.0, 323.0, 39.5]));
        // The rest of the file is byte for byte what it was, outside the three numbers.
        let changed = bytes
            .iter()
            .zip(out.iter())
            .filter(|(left, right)| left != right)
            .count();
        assert!(changed <= 18, "{changed} bytes changed");
        let out = apply(
            &bytes,
            &Edit::LookAt {
                index: 0,
                look: Some([97.0, 370.0, 35.0]),
            },
        )
        .expect("the look writes");
        let after = parse(&out).expect("the edited file reads");
        assert_eq!(
            after.points[0].look,
            Some(Look::Position([97.0, 370.0, 35.0]))
        );
    }

    #[test]
    fn a_spline_is_written_into_the_mod_and_read_back() {
        let Some(root) = corpus_root() else {
            return;
        };
        let reference = r"script\p63\n0_CameraTheBeginningI.lua";
        let dir = std::env::temp_dir().join(format!("openforce-spline-{}", std::process::id()));
        let mod_dir = dir.join("mod");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&mod_dir).expect("the temp mod folder");
        let written = write(
            &root,
            &mod_dir,
            reference,
            &Edit::MovePoint {
                index: 2,
                position: [94.0, 336.0, 31.5],
            },
        )
        .expect("the edit writes into the mod");
        assert!(written.copied);
        assert_eq!(written.points, 4);
        assert!(written.file.is_file());
        assert!(written
            .file
            .ends_with("script/p63/n0_CameraTheBeginningI.lua"));
        // The mod now shadows the install: a second write patches the mod's copy.
        let again = write(
            &root,
            &mod_dir,
            reference,
            &Edit::RetimePoint {
                index: 2,
                time: 12.0,
            },
        )
        .expect("the second edit writes");
        assert!(!again.copied);
        let (_, spline) = read(&mod_dir, reference).expect("the mod's copy reads");
        assert_eq!(spline.points[2].position, Some([94.0, 336.0, 31.5]));
        assert_eq!(spline.points[2].time, Some(12.0));
        // A copy under a new name is written whole, and refuses to overwrite anything.
        let copy = r"script\p63\n0_CameraTheBeginningI_scene1.lua";
        let target = write_new(&root, &mod_dir, copy, &spline).expect("the copy writes");
        assert!(target.is_file());
        let (_, copied) = read(&mod_dir, copy).expect("the copy reads");
        assert_eq!(copied.points.len(), 4);
        assert_eq!(copied.points[2].time, Some(12.0));
        assert!(write_new(&root, &mod_dir, copy, &spline).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
