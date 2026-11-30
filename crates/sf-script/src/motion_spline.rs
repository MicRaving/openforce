// SPDX-License-Identifier: GPL-3.0-or-later
//! The motion-spline file: the second program a camera flight names.
//!
//! # What the file is
//!
//! `Camera:ScriptAddSpline(since, until, speed, path)` (`script/GdsCameraHelper.lua:162`) names
//! a **file**, and that file is another program — not a Lua chunk the engine runs, but a text it
//! reads itself. Every shipped one has the same three sections, marked by its own comments:
//!
//! ```text
//! --<Preparing>------------------   Camera:MotionSpline_Reset()
//!                                 Camera:MotionSpline_SetBehaviour( 0 )
//! --<Setup Spline>----------------   Camera:MotionSpline_AddSplinePoint( x, y, z, t, [[script]] )
//! --<Setup Cursor>----------------   Camera:MotionSpline_SetMovementLength( v )
//!                                 Camera:MotionSpline_SetCorrection( v )
//!                                 Camera:MotionSpline_SetSlowDown( v )
//! ```
//!
//! (`script/p101/n5536_CameraRekrutierungI.lua:3-14`, the shape every one of the 799 shipped
//! files has.)
//!
//! # What a point carries
//!
//! * **`x, y, z`** — the point's position in the map's world frame, the same frame
//!   `ScriptAddDeploy` uses (`script/GdsCameraHelper.lua:188`).
//! * **the fourth number** — a **time in seconds**, stored by the engine at
//!   `CDrwSplinePoint +0x24`. It is **dead data for evaluation**: the point constructor, `SetTime`
//!   and the point copy write it, and `GetTime` — whose only caller is `CDrwSpline::Save` — is
//!   the only reader; **no evaluator loads it** (`evidence/wave-ah-rea-spline.md`, ledger
//!   `WAH-11-R1`). The field is still parsed and preserved because the file format carries it and
//!   a writer must round-trip it; the renderer never consults it.
//! * **the fifth argument** — a per-point mini-program of `Camera:ScriptSpline*` calls (the
//!   look-at events). It is optional: the three-argument form
//!   `AddSplinePoint(x, y, z)` carries neither a time nor a script
//!   (`script/p17/CameraSpline_Dive.lua:8`).
//!
//! # A point's script the engine cannot compile never runs — and the flight still flies
//!
//! The binding stores the fifth argument as a **string**: `MotionSpline_AddSplinePoint` checks
//! argument 6 with the Lua API's string test and hands the pointer straight to the spline
//! (`0x007BE630`, `0x007E75E0`). Nothing compiles it there, so a syntax error inside the
//! `[[ … ]]` block cannot stop the file's own chunk from running: every point is added.
//!
//! At the moment the camera crosses a point, `CDrwCamera`'s point handler copies the stored text,
//! **skips it when it is empty** (`0x007E9DCD` tests the length, `0x007E9DD2` jumps over the run)
//! and otherwise hands it to the script VM (`0x007E9DE0`), whose result it **discards**. A text
//! the VM cannot compile therefore runs *nothing at all* — Lua compiles a chunk before it runs it —
//! and the flight carries on. Four shipped flights are in exactly that state (three with a stray
//! `)` inside the block, one with the template placeholder `<MODIFIER[0..1]>`); they are
//! evaluable, with that point contributing no state. [`SplinePoint::runnable_calls`] says so, and
//! [`SplinePoint::script_fault`] reports what was lost.
//!
//! A file whose **own text** is not valid Lua is a different case: the engine loads it through the
//! VM (`0x007E76C0`), the load fails, it logs *"Error loading spline definition. Error is safe to
//! ignore! Camera file is %s"* and continues with **no points at all** (`0x007E7718`), which
//! `CDrwSpline::IsValid` then refuses. Such a file is refused here too, by name.
//!
//! # What this module does *not* do
//!
//! It assigns **no meaning** to a time, a behaviour or a correction: it reads the numbers and
//! keeps them. The point time is kept as dead data (see above); the curve and the clock are the
//! renderer's (`sf_render::motion_spline`), because that is where a camera exists, and the two
//! crates are both layer 4 — the seam is the program's own vocabulary, the engine's registered
//! verb names and their numbers, exactly as [`crate::camera_program`] does it.
//!
//! # Bounds
//!
//! [`MAX_FILE_BYTES`], [`MAX_POINTS`]. Every failure is a [`ParseError`] with a byte offset;
//! nothing here panics, indexes or allocates on a count the file chose (`AGENTS.md`, rule "No panics on input").

use crate::camera_program::{self, CameraArg, CameraCall};

/// The largest motion-spline file this parser accepts, in bytes.
pub const MAX_FILE_BYTES: usize = 256 * 1024;

/// The largest number of points in one motion-spline file.
pub const MAX_POINTS: usize = 4096;

/// The receiver every motion-spline call names.
pub const RECEIVER: &str = "Camera";

/// The prefix the motion-spline verbs carry.
pub const VERB_PREFIX: &str = "MotionSpline_";

/// One per-point verb whose meaning the engine's binary establishes, and how many numbers it
/// takes.
///
/// The nine rows are the per-point grammar: the three look verbs of wave AH and the six verbs of
/// `evidence/wave-ak-11-rea-verbs.md` (ledger `WAK-11-r1`). The count is the **registered
/// binding's** argument count, read at the binding: `ScriptSplineLookAtSpline` takes none,
/// `CreateCutScene` takes the seven of `0x007E8EB0`, the modifiers one each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerPointVerb {
    /// The registered name, without the `Camera:` receiver.
    pub name: &'static str,
    /// How many numbers the call must carry.
    pub numbers: usize,
}

/// The established per-point verbs, in the order `evidence/wave-ak-11-rea-verbs.md` names them.
///
/// `ScriptSplineCreateNpcCutScene`, `ScriptSplinePause`, `ScriptSplineSkipTime` and
/// `ScriptSplineCursorGoto` are **not** here: their rules are not established, and this crate
/// refuses them by name rather than letting a guessed meaning through.
pub const PER_POINT_VERBS: &[PerPointVerb] = &[
    PerPointVerb {
        name: "ScriptSplineLookAtPosition",
        numbers: 3,
    },
    PerPointVerb {
        name: "ScriptSplineLookAtNpc",
        numbers: 1,
    },
    PerPointVerb {
        name: "ScriptSplineAddTargetLookAtOffset",
        numbers: 3,
    },
    PerPointVerb {
        name: "ScriptSplineLookAtSpline",
        numbers: 0,
    },
    PerPointVerb {
        name: "ScriptSplineLookAtApproachingModifier",
        numbers: 1,
    },
    PerPointVerb {
        name: "ScriptSplineModifyCursorSpeed",
        numbers: 1,
    },
    PerPointVerb {
        name: "ScriptSplineModifyCursorSpeedModifier",
        numbers: 1,
    },
    PerPointVerb {
        name: "ScriptSplineCreateCutScene",
        numbers: 7,
    },
    PerPointVerb {
        name: "ScriptSplineCutSceneApproachingModifier",
        numbers: 1,
    },
];

/// A syntax failure: where, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset in the file.
    pub offset: usize,
    /// What was expected or exceeded.
    pub reason: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "motion spline at byte {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for ParseError {}

/// One point of a spline.
#[derive(Clone, Debug, PartialEq)]
pub struct SplinePoint {
    /// The position in the map's world frame.
    pub position: Option<[f64; 3]>,
    /// The fourth number, kept verbatim.
    ///
    /// The engine writes it (`CDrwSplinePoint +0x24`) and never evaluates it — only the file
    /// writer reads it (`evidence/wave-ah-rea-spline.md`). It is preserved for round-tripping,
    /// not for timing.
    pub time: Option<f64>,
    /// The per-point mini-program, lexed with the camera-program grammar.
    ///
    /// Empty when the text could not be read at all: `script_fault` then says why, and the
    /// engine would run nothing for this point either.
    pub script: Vec<CameraCall>,
    /// Why the engine's Lua cannot compile this point's script, when it cannot.
    ///
    /// `None` for the normal case. `Some` for the four shipped flights whose text is a syntax
    /// error (`)` inside the block, or the `<MODIFIER[0..1]>` placeholder): the engine runs no
    /// script for such a point, and neither does [`Self::runnable_calls`].
    fault: Option<ParseError>,
}

impl SplinePoint {
    /// The point's position, or `None` for a point taken at the camera's own position
    /// (`MotionSpline_AddSplinePointAtCamera()`, `script/p17/CameraSpline_Freeze.lua:8`).
    pub fn position(&self) -> Option<[f64; 3]> {
        self.position
    }

    /// The point's time on the spline's clock, if it carries one.
    ///
    /// Dead data for evaluation: no engine evaluator reads it (`WAH-11-R1`).
    pub fn time(&self) -> Option<f64> {
        self.time
    }

    /// The per-point mini-program.
    pub fn script(&self) -> &[CameraCall] {
        &self.script
    }

    /// Why the engine's Lua cannot compile this point's script, when it cannot.
    ///
    /// This is a **shipped defect in the file**, not a decoding failure of this crate: the text
    /// is kept verbatim in the file and is reported here so a caller can log it. The engine's
    /// behaviour is to run no script for that point and fly the rest.
    pub fn script_fault(&self) -> Option<&ParseError> {
        self.fault.as_ref()
    }

    /// The point's script calls as the **flight evaluator** should use them.
    ///
    /// A point whose script text the engine's Lua cannot compile contributes nothing — its chunk
    /// never runs — so this returns no calls for it, exactly as the engine does. A script that
    /// *is* a readable Lua call outside the established grammar stays an error here: the engine
    /// would run it, and this crate does not model it.
    pub fn runnable_calls(&self) -> Result<Vec<(&'static str, &[f64])>, ParseError> {
        if self.fault.is_some() {
            return Ok(Vec::new());
        }
        self.established_calls()
    }

    /// The per-point mini-program as the `(verb, numbers)` pairs a caller needs.
    ///
    /// This is the seam the renderer takes (`sf_render::motion_spline::SplineBuilder::point`):
    /// the engine's registered verb names and their numbers. A call that carries a text argument
    /// has no numbers, and a script that could not be read at all has no calls: both are
    /// **refused** here rather than dropped.
    pub fn script_calls(&self) -> Result<Vec<(&str, &[f64])>, ParseError> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let mut calls = Vec::with_capacity(self.script.len());
        for call in &self.script {
            let args = call.numeric_args().ok_or_else(|| ParseError {
                offset: call.offset,
                reason: format!(
                    "the point's script calls `{}` with a text argument, which has no numbers",
                    call.verb
                ),
            })?;
            calls.push((call.verb.as_str(), args));
        }
        Ok(calls)
    }

    /// The per-point mini-program, checked against the **established** per-point grammar.
    ///
    /// Unlike [`SplinePoint::script_calls`], this refuses a verb that is not one of
    /// [`PER_POINT_VERBS`] and a call whose argument count does not match its binding's — so the
    /// six verbs of `evidence/wave-ak-11-rea-verbs.md` are parsed as a closed set, and a
    /// placeholder such as `ScriptSplineLookAtApproachingModifier(<MODIFIER[0..1]>)` is refused
    /// with its verb named.
    ///
    /// A point whose text could not be read at all is refused with the fault that stopped it;
    /// [`SplinePoint::runnable_calls`] is the reader that treats that case the way the engine
    /// does.
    pub fn established_calls(&self) -> Result<Vec<(&'static str, &[f64])>, ParseError> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let mut calls = Vec::with_capacity(self.script.len());
        for call in &self.script {
            let row = PER_POINT_VERBS
                .iter()
                .find(|row| row.name == call.verb)
                .ok_or_else(|| ParseError {
                    offset: call.offset,
                    reason: format!(
                        "`{}` is not an established per-point verb (the established nine are in \
                         `PER_POINT_VERBS`)",
                        call.verb
                    ),
                })?;
            let args = call.numeric_args().ok_or_else(|| ParseError {
                offset: call.offset,
                reason: format!(
                    "the point's script calls `{}` with a text argument, which has no numbers",
                    call.verb
                ),
            })?;
            if args.len() != row.numbers {
                return Err(ParseError {
                    offset: call.offset,
                    reason: format!(
                        "`{}` takes {} number(s), the call states {}",
                        call.verb,
                        row.numbers,
                        args.len()
                    ),
                });
            }
            calls.push((row.name, args));
        }
        Ok(calls)
    }
}

/// A parsed motion-spline file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionSpline {
    points: Vec<SplinePoint>,
    movement_length: Option<f64>,
    behaviour: Option<f64>,
    correction: Option<f64>,
    slowdown: Option<f64>,
}

impl MotionSpline {
    /// The points, in the order the file writes them.
    pub fn points(&self) -> &[SplinePoint] {
        &self.points
    }

    /// `SetMovementLength`: the movement's own length, in seconds as the file states it.
    ///
    /// It is **not** the clock of a `ScriptAddSpline` flight: `ScriptAddSpline` overwrites it with
    /// `until - since` (`0x7E4083`). It is carried because a movement driven directly through
    /// `MotionSpline_Load` + `ScriptSpline*` uses it; the parser assigns it no further meaning.
    pub fn movement_length(&self) -> Option<f64> {
        self.movement_length
    }

    /// `SetBehaviour`: 0 in 791 shipped files, 1 in 8. The meaning is not established; the value
    /// is carried, not interpreted.
    pub fn behaviour(&self) -> Option<f64> {
        self.behaviour
    }

    /// `SetCorrection`: the unit is not established; the value is carried, not interpreted.
    pub fn correction(&self) -> Option<f64> {
        self.correction
    }

    /// `SetSlowDown`: the unit is not established; the value is carried, not interpreted.
    pub fn slowdown(&self) -> Option<f64> {
        self.slowdown
    }
}

/// Parse a motion-spline file.
///
/// Accepts whitespace and Lua comments (`--` to the end of the line, `--[[ … ]]` blocks) between
/// the calls, and refuses: a file over [`MAX_FILE_BYTES`], more than [`MAX_POINTS`] points, a
/// call that is not `Camera:MotionSpline_*`, an argument list that is neither three numbers nor
/// four numbers plus a `[[ … ]]` block, and a number that is not finite.
///
/// A per-point script that the engine's Lua cannot compile is **kept as a fault, not refused**:
/// see [`SplinePoint::script_fault`]. The engine adds such a point and runs nothing for it, so
/// the flight is evaluable.
pub fn parse(text: &str) -> Result<MotionSpline, ParseError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(ParseError {
            offset: 0,
            reason: format!("the file is longer than {MAX_FILE_BYTES} bytes"),
        });
    }
    let mut scanner = Scanner::new(text);
    let mut spline = MotionSpline::default();
    loop {
        scanner.skip_trivia();
        if scanner.peek().is_none() {
            break;
        }
        let call = scanner.call()?;
        match call.verb.as_str() {
            "MotionSpline_Reset" => {
                expect_numbers(&call, 0)?;
                spline.points.clear();
                spline.movement_length = None;
                spline.behaviour = None;
                spline.correction = None;
                spline.slowdown = None;
            }
            "MotionSpline_SetBehaviour" => {
                spline.behaviour = Some(expect_one(&call)?);
            }
            "MotionSpline_SetMovementLength" => {
                spline.movement_length = Some(expect_one(&call)?);
            }
            "MotionSpline_SetCorrection" => {
                spline.correction = Some(expect_one(&call)?);
            }
            "MotionSpline_SetSlowDown" => {
                spline.slowdown = Some(expect_one(&call)?);
            }
            "MotionSpline_AddSplinePoint" => {
                if spline.points.len() >= MAX_POINTS {
                    return Err(ParseError {
                        offset: call.offset,
                        reason: format!("the file has more than {MAX_POINTS} points"),
                    });
                }
                spline.points.push(point_of(&call)?);
            }
            "MotionSpline_AddSplinePointAtCamera" => {
                expect_numbers(&call, 0)?;
                if spline.points.len() >= MAX_POINTS {
                    return Err(ParseError {
                        offset: call.offset,
                        reason: format!("the file has more than {MAX_POINTS} points"),
                    });
                }
                spline.points.push(SplinePoint {
                    position: None,
                    time: None,
                    script: Vec::new(),
                    fault: None,
                });
            }
            other => {
                return Err(ParseError {
                    offset: call.offset,
                    reason: format!("`{other}` is not a motion-spline call"),
                })
            }
        }
    }
    Ok(spline)
}

/// One parsed call, before it is given its meaning.
struct Call {
    verb: String,
    offset: usize,
    numbers: Vec<f64>,
    /// The `[[ … ]]` argument, when the call carries one.
    block: Option<(usize, String)>,
}

fn expect_numbers(call: &Call, want: usize) -> Result<Vec<f64>, ParseError> {
    if call.numbers.len() != want {
        return Err(ParseError {
            offset: call.offset,
            reason: format!(
                "`{}` takes {want} number(s), the call states {}",
                call.verb,
                call.numbers.len()
            ),
        });
    }
    if let Some((offset, _)) = &call.block {
        return Err(ParseError {
            offset: *offset,
            reason: format!("`{}` takes no text argument", call.verb),
        });
    }
    Ok(call.numbers.clone())
}

/// The one number a single-argument call states.
fn expect_one(call: &Call) -> Result<f64, ParseError> {
    let numbers = expect_numbers(call, 1)?;
    numbers.first().copied().ok_or_else(|| ParseError {
        offset: call.offset,
        reason: format!("`{}` states no number", call.verb),
    })
}

/// The point of an `AddSplinePoint` call: three numbers, or four numbers and a script.
fn point_of(call: &Call) -> Result<SplinePoint, ParseError> {
    if call.block.is_some() {
        if call.numbers.len() != 4 {
            return Err(ParseError {
                offset: call.offset,
                reason: format!(
                    "`{}` with a script takes 4 numbers, the call states {}",
                    call.verb,
                    call.numbers.len()
                ),
            });
        }
        let (offset, block) = call.block.clone().unwrap_or_default();
        let (script, fault) = script_of(offset, &block);
        let numbers = call.numbers.clone();
        let position = position_of(&numbers).ok_or_else(|| ParseError {
            offset: call.offset,
            reason: format!("`{}` states no position", call.verb),
        })?;
        let time = numbers.get(3).copied().ok_or_else(|| ParseError {
            offset: call.offset,
            reason: format!("`{}` states no time", call.verb),
        })?;
        return Ok(SplinePoint {
            position: Some(position),
            time: Some(time),
            script,
            fault,
        });
    }
    if call.numbers.len() != 3 {
        return Err(ParseError {
            offset: call.offset,
            reason: format!(
                "`{}` takes 3 numbers (or 4 and a script), the call states {}",
                call.verb,
                call.numbers.len()
            ),
        });
    }
    let numbers = call.numbers.clone();
    let position = position_of(&numbers).ok_or_else(|| ParseError {
        offset: call.offset,
        reason: format!("`{}` states no position", call.verb),
    })?;
    Ok(SplinePoint {
        position: Some(position),
        time: None,
        script: Vec::new(),
        fault: None,
    })
}

/// The point's script, and the fault that keeps the engine from running it.
///
/// A text the engine's Lua cannot compile is **not** a reason to refuse the file: the text is
/// stored as a string and only run when the camera crosses the point, where a failed compile
/// runs nothing and the flight continues (`0x007E9DCD`, §"A point's script the engine cannot
/// compile never runs" in the module doc). The text is dropped from `script` because there is
/// no call to evaluate, and the reason is kept in `fault` so nothing is silently lost.
///
/// Two shipped shapes reach this: a text that does not lex at all (a stray `)`, a malformed
/// number), and a call with a **bare word** argument — `<MODIFIER[0..1]>` is a template
/// placeholder, and `<` begins no Lua expression, so that chunk does not compile either. A
/// **quoted** text argument is a valid Lua string and stays a refusal, not a fault: the engine
/// would run that call and this crate does not model it.
fn script_of(offset: usize, block: &str) -> (Vec<CameraCall>, Option<ParseError>) {
    let script = match camera_program::parse(block) {
        Ok(script) => script,
        Err(error) => {
            return (
                Vec::new(),
                Some(ParseError {
                    offset: offset.saturating_add(error.offset),
                    reason: format!("the point's script does not lex: {error}"),
                }),
            )
        }
    };
    if let Some(call) = script.calls().iter().find(|call| {
        call.args
            .iter()
            .any(|arg| matches!(arg, CameraArg::Word(_)))
    }) {
        return (
            Vec::new(),
            Some(ParseError {
                offset: offset.saturating_add(call.offset),
                reason: format!(
                    "`{}` is called with a bare word, which is not a Lua expression: the \
                     engine's Lua cannot compile the point's script, so it never runs",
                    call.verb
                ),
            }),
        );
    }
    (script.calls().to_vec(), None)
}

/// The `x, y, z` of a point, when the call states them.
fn position_of(numbers: &[f64]) -> Option<[f64; 3]> {
    let x = numbers.first().copied()?;
    let y = numbers.get(1).copied()?;
    let z = numbers.get(2).copied()?;
    Some([x, y, z])
}

/// A byte cursor that never indexes: `split_first`/`split_at` only (`AGENTS.md`, rule "No panics on input").
struct Scanner<'a> {
    rest: &'a [u8],
    offset: usize,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Scanner {
            rest: text.as_bytes(),
            offset: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    fn bump(&mut self) -> Result<u8, ParseError> {
        let (first, tail) = self.rest.split_first().ok_or(ParseError {
            offset: self.offset,
            reason: "the file ends inside a call".to_string(),
        })?;
        self.rest = tail;
        self.offset = self.offset.saturating_add(1);
        Ok(*first)
    }

    fn take_while(&mut self, keep: impl Fn(u8) -> bool) -> &'a [u8] {
        let mut len = 0usize;
        for byte in self.rest {
            if !keep(*byte) {
                break;
            }
            len = len.saturating_add(1);
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        self.offset = self.offset.saturating_add(len);
        head
    }

    fn expect(&mut self, want: u8, reason: &str) -> Result<(), ParseError> {
        if self.peek() == Some(want) {
            let _ = self.bump();
            Ok(())
        } else {
            Err(ParseError {
                offset: self.offset,
                reason: reason.to_string(),
            })
        }
    }

    /// Skip whitespace and Lua comments.
    fn skip_trivia(&mut self) {
        loop {
            while matches!(self.peek(), Some(byte) if byte.is_ascii_whitespace()) {
                let _ = self.bump();
            }
            if self.rest.starts_with(b"--[[") {
                let (_, tail) = self.rest.split_at(4);
                match tail.windows(2).position(|w| w == b"]]") {
                    Some(at) => self.skip_bytes(4 + at + 2),
                    None => self.skip_bytes(self.rest.len()),
                }
                continue;
            }
            if self.rest.starts_with(b"--") {
                match self.rest.iter().position(|b| *b == b'\n') {
                    Some(at) => self.skip_bytes(at + 1),
                    None => self.skip_bytes(self.rest.len()),
                }
                continue;
            }
            return;
        }
    }

    /// Step over `len` bytes.
    fn skip_bytes(&mut self, len: usize) {
        let len = len.min(self.rest.len());
        let (_, tail) = self.rest.split_at(len);
        self.rest = tail;
        self.offset = self.offset.saturating_add(len);
    }

    fn ident(&mut self) -> Result<&'a str, ParseError> {
        let start = self.offset;
        let bytes = self.take_while(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if bytes.is_empty() {
            return Err(ParseError {
                offset: start,
                reason: "expected a name".to_string(),
            });
        }
        std::str::from_utf8(bytes).map_err(|_| ParseError {
            offset: start,
            reason: "a name is not UTF-8".to_string(),
        })
    }

    fn number(&mut self) -> Result<f64, ParseError> {
        let start = self.offset;
        let bytes = self.take_while(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'+' | b'e' | b'E')
        });
        if bytes.is_empty() {
            return Err(ParseError {
                offset: start,
                reason: "expected a number".to_string(),
            });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| ParseError {
            offset: start,
            reason: "a number is not ASCII".to_string(),
        })?;
        let value: f64 = text.parse().map_err(|_| ParseError {
            offset: start,
            reason: format!("`{text}` is not a number"),
        })?;
        if !value.is_finite() {
            return Err(ParseError {
                offset: start,
                reason: "a number is not finite".to_string(),
            });
        }
        Ok(value)
    }

    /// A Lua long string: `[[ … ]]`, kept verbatim.
    fn long_string(&mut self) -> Result<(usize, String), ParseError> {
        let start = self.offset;
        self.expect(b'[', "expected `[[`")?;
        self.expect(b'[', "expected `[[`")?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.peek() {
                Some(b']') if self.rest.starts_with(b"]]") => {
                    let _ = self.bump();
                    let _ = self.bump();
                    break;
                }
                Some(byte) => {
                    let _ = self.bump();
                    out.push(byte);
                }
                None => {
                    return Err(ParseError {
                        offset: start,
                        reason: "a long string is not closed".to_string(),
                    })
                }
            }
            if out.len() > MAX_FILE_BYTES {
                return Err(ParseError {
                    offset: start,
                    reason: "a long string is too long".to_string(),
                });
            }
        }
        let text = String::from_utf8(out).map_err(|_| ParseError {
            offset: start,
            reason: "a long string is not UTF-8".to_string(),
        })?;
        Ok((start, text))
    }

    fn call(&mut self) -> Result<Call, ParseError> {
        let offset = self.offset;
        let receiver = match self.peek() {
            Some(byte) if byte.is_ascii_alphanumeric() || byte == b'_' => self.ident()?,
            Some(b')') => {
                return Err(ParseError {
                    offset,
                    reason: "a stray `)` after a call: the file's text does not close where it \
                             should"
                        .to_string(),
                })
            }
            Some(byte) => {
                return Err(ParseError {
                    offset,
                    reason: format!(
                        "expected a `Camera:MotionSpline_*` call, found `{}`",
                        byte as char
                    ),
                })
            }
            None => {
                return Err(ParseError {
                    offset,
                    reason: "the file ends between calls".to_string(),
                })
            }
        };
        if receiver != RECEIVER {
            return Err(ParseError {
                offset,
                reason: format!("expected the `{RECEIVER}` receiver, the call names `{receiver}`"),
            });
        }
        self.expect(b':', "expected `:` between the receiver and the verb")?;
        let verb = self.ident()?.to_string();
        if !verb.starts_with(VERB_PREFIX) {
            return Err(ParseError {
                offset,
                reason: format!("`{verb}` is not a motion-spline call"),
            });
        }
        self.expect(b'(', "expected `(` after the verb")?;
        let mut numbers: Vec<f64> = Vec::new();
        let mut block: Option<(usize, String)> = None;
        loop {
            // A Lua comment may sit anywhere, and two shipped files put one inside the argument
            // list (`script/P63/n3112_CameraRandolfI.lua:7`).
            self.skip_trivia();
            match self.peek() {
                Some(b')') => {
                    let _ = self.bump();
                    break;
                }
                None => {
                    return Err(ParseError {
                        offset: self.offset,
                        reason: "the argument list is not closed".to_string(),
                    })
                }
                _ => {}
            }
            if block.is_some() {
                return Err(ParseError {
                    offset: self.offset,
                    reason: "the call carries more arguments than it may".to_string(),
                });
            }
            if self.rest.starts_with(b"[[") {
                block = Some(self.long_string()?);
            } else {
                numbers.push(self.number()?);
            }
            self.skip_trivia();
            match self.peek() {
                Some(b',') => {
                    let _ = self.bump();
                }
                Some(b')') => {
                    let _ = self.bump();
                    break;
                }
                None => {
                    return Err(ParseError {
                        offset: self.offset,
                        reason: "the argument list is not closed".to_string(),
                    })
                }
                _ => {
                    return Err(ParseError {
                        offset: self.offset,
                        reason: "expected `,` or `)` after an argument".to_string(),
                    })
                }
            }
        }
        Ok(Call {
            verb,
            offset,
            numbers,
            block,
        })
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

    /// The shipped file, verbatim (`script/p101/n5536_CameraRekrutierungI.lua`).
    const SHIPPED: &str = "-- Motion Spline Script:\n\
        \n\
        --<Preparing>---------------------------------\n\
           Camera:MotionSpline_Reset()\n\
           Camera:MotionSpline_SetBehaviour( 0 )\n\
        --<Setup Spline>----------------------------\n\
           Camera:MotionSpline_AddSplinePoint( 424.689026 , 177.080780 , 16.629637 , 0.000000 , [[Camera:ScriptSplineLookAtPosition(412.738,160.009,12.600);]] )\n\
           Camera:MotionSpline_AddSplinePoint( 422.556641 , 178.091782 , 16.240097 , 0.000000 , [[]] )\n\
        --<Setup Cursor>----------------------------\n\
           Camera:MotionSpline_SetMovementLength( 25.000000 )\n\
           Camera:MotionSpline_SetCorrection( 0.351563 )\n\
           Camera:MotionSpline_SetSlowDown( 0.000000 )\n";

    #[test]
    fn the_shipped_file_reads_to_its_points_and_its_cursor() {
        let spline = parse(SHIPPED).expect("the shipped file parses");
        assert_eq!(spline.points().len(), 2);
        assert_eq!(
            spline.points()[0].position(),
            Some([424.689026, 177.080780, 16.629637])
        );
        assert_eq!(spline.points()[0].time(), Some(0.0));
        assert_eq!(spline.movement_length(), Some(25.0));
        assert_eq!(spline.behaviour(), Some(0.0));
        assert_eq!(spline.correction(), Some(0.351563));
        assert_eq!(spline.slowdown(), Some(0.0));
        // The per-point script is lexed with the camera grammar: one call, one verb.
        let script = spline.points()[0].script();
        assert_eq!(script.len(), 1);
        assert_eq!(script[0].verb, "ScriptSplineLookAtPosition");
        assert_eq!(
            script[0].numeric_args(),
            Some([412.738, 160.009, 12.600].as_slice())
        );
        // The second point carries an empty script.
        assert!(spline.points()[1].script().is_empty());
    }

    /// The six per-point verbs of `evidence/wave-ak-11-rea-verbs.md`, in a shipped-shaped file.
    const SIX_VERBS: &str = "   Camera:MotionSpline_AddSplinePoint( 1.0 , 2.0 , 3.0 , 0.0 , [[Camera:ScriptSplineLookAtPosition(4,5,6);\n\
        Camera:ScriptSplineLookAtApproachingModifier(0.05);\n\
        Camera:ScriptSplineModifyCursorSpeed(0.5);\n\
        Camera:ScriptSplineModifyCursorSpeedModifier(0.3);\n\
        Camera:ScriptSplineCreateCutScene(7,8,9,10,11,12,5);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 2.0 , 2.0 , 3.0 , 0.0 , [[Camera:ScriptSplineLookAtSpline();\n\
        Camera:ScriptSplineCutSceneApproachingModifier(0.01);]] )\n";

    #[test]
    fn all_six_per_point_verbs_parse_with_their_binding_arities() {
        let spline = parse(SIX_VERBS).expect("the six-verb file parses");
        let first = spline.points()[0]
            .established_calls()
            .expect("the first point follows the established grammar");
        assert_eq!(
            first.iter().map(|(verb, _)| *verb).collect::<Vec<_>>(),
            vec![
                "ScriptSplineLookAtPosition",
                "ScriptSplineLookAtApproachingModifier",
                "ScriptSplineModifyCursorSpeed",
                "ScriptSplineModifyCursorSpeedModifier",
                "ScriptSplineCreateCutScene",
            ]
        );
        assert_eq!(first[1].1, &[0.05]);
        assert_eq!(first[4].1, &[7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 5.0]);
        let second = spline.points()[1]
            .established_calls()
            .expect("the second point follows the established grammar");
        assert_eq!(
            second.iter().map(|(verb, _)| *verb).collect::<Vec<_>>(),
            vec![
                "ScriptSplineLookAtSpline",
                "ScriptSplineCutSceneApproachingModifier"
            ]
        );
        // `LookAtSpline` takes no numbers, and the table says so.
        assert_eq!(second[0].1.len(), 0);
    }

    #[test]
    fn a_verb_outside_the_established_per_point_grammar_is_refused_by_name() {
        for (text, verb) in [
            (
                "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplinePause(1);]])",
                "ScriptSplinePause",
            ),
            (
                "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtSpline(1);]])",
                "ScriptSplineLookAtSpline",
            ),
        ] {
            let spline = parse(text).expect("the file parses lexically");
            let error = spline.points()[0]
                .established_calls()
                .expect_err("the call is refused");
            assert!(
                error.reason.contains(verb),
                "expected `{verb}` in `{}`",
                error.reason
            );
        }
    }

    #[test]
    fn the_shipped_placeholder_modifier_is_a_fault_not_a_refusal() {
        // `script/P205/n32356_CameraDariusBrief.lua:16` ships
        // `ScriptSplineLookAtApproachingModifier(<MODIFIER[0..1]>)`: a template placeholder,
        // not an expression. `<` begins no Lua expression, so the engine's Lua cannot compile
        // the point's script and runs nothing for it (`0x007E9DCD`) — the flight still flies.
        let text = "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtApproachingModifier(<MODIFIER[0..1]>);]])";
        let spline = parse(text).expect("the file parses; the placeholder is inside a long string");
        let point = &spline.points()[0];
        assert!(
            point.script().is_empty(),
            "the unreadable script has no calls"
        );
        let fault = point
            .script_fault()
            .expect("the fault is kept, not dropped");
        assert!(
            fault
                .reason
                .contains("ScriptSplineLookAtApproachingModifier"),
            "{}",
            fault.reason
        );
        assert!(fault.reason.contains("bare word"), "{}", fault.reason);
        // The flight evaluator runs no script for this point, exactly as the engine does ...
        assert!(point
            .runnable_calls()
            .expect("the flight is evaluable")
            .is_empty());
        // ... and the strict reader still refuses it, so the fault cannot be lost silently.
        assert!(point.established_calls().is_err());
    }

    #[test]
    fn a_point_script_the_lua_cannot_compile_is_kept_and_does_not_refuse_the_file() {
        // The three shipped shapes: a stray `)` (Bote9, goblin_battle_004/005), a malformed
        // number (CameraSpline_complete2), and a chunk that does not lex at all.
        for (text, needle) in [
            (
                "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtPosition(4,5,6););]])",
                "does not lex",
            ),
            (
                "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtApproachingModifier(0.0.08);]])",
                "does not lex",
            ),
            (
                "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Kamera:ScriptSplineLookAtPosition(4,5,6);]])",
                "does not lex",
            ),
        ] {
            let spline = parse(text).expect("the file itself is valid");
            let point = &spline.points()[0];
            let fault = point.script_fault().expect("the fault is kept");
            assert!(fault.reason.contains(needle), "{}", fault.reason);
            assert!(point.runnable_calls().expect("evaluable").is_empty());
            assert!(point.script_calls().is_err(), "the strict reader refuses");
            assert!(point.established_calls().is_err());
        }
    }

    #[test]
    fn a_readable_script_outside_the_established_grammar_is_still_a_refusal() {
        // The control for the fault rule: a valid Lua call to a verb whose meaning is not
        // established is *run* by the engine, so refusing it is not the same thing as a
        // compile failure and must not be swallowed.
        for text in [
            // An established verb with the wrong arity: valid Lua, unmodelled binding.
            "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtSpline(1);]])",
            // A quoted string argument: valid Lua, and no modelled verb takes one.
            "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplineLookAtPosition(\"a\");]])",
        ] {
            let spline = parse(text).expect("the file itself is valid");
            let point = &spline.points()[0];
            assert!(point.script_fault().is_none(), "{text}");
            assert!(
                point.runnable_calls().is_err(),
                "`{text}` must still refuse the flight"
            );
        }
        // An unestablished verb, likewise.
        let text = "Camera:MotionSpline_AddSplinePoint(1,2,3,4,[[Camera:ScriptSplinePause(1);]])";
        let spline = parse(text).expect("the file itself is valid");
        assert!(spline.points()[0].runnable_calls().is_err());
        assert!(spline.points()[0].script_fault().is_none());
    }

    #[test]
    fn the_three_argument_point_form_carries_neither_time_nor_script() {
        // `script/p17/CameraSpline_Dive.lua:8`.
        let text =
            "   Camera:MotionSpline_AddSplinePoint( 492.185028 , 201.689499 , 157.439575 )\n";
        let spline = parse(text).expect("the three-argument form parses");
        assert_eq!(spline.points().len(), 1);
        assert_eq!(spline.points()[0].time(), None);
        assert!(spline.points()[0].script().is_empty());
        assert_eq!(
            spline.points()[0].position(),
            Some([492.185028, 201.689499, 157.439575])
        );
    }

    #[test]
    fn a_comment_is_not_a_call() {
        let text = "-- Camera:MotionSpline_SetMovementLength( 30 )\n\
                    --[[ Camera:MotionSpline_Reset() ]]\n\
                    Camera:MotionSpline_SetMovementLength( 30.0 )\n";
        let spline = parse(text).expect("the comments are skipped");
        assert_eq!(spline.movement_length(), Some(30.0));
    }

    #[test]
    fn a_comment_may_sit_inside_the_argument_list() {
        // `script/P63/n3112_CameraRandolfI.lua:7` ships a block comment between the point's
        // script and the closing bracket.
        let text = "   Camera:MotionSpline_AddSplinePoint( 198.127792 , 349.746460 , 31.376495 , 0.000000 , [[Camera:ScriptSplineLookAtNpc(0);]]) --[[Camera:ScriptSplineLookAtPosition(193.656,350.246,36.360);]]\n";
        let spline = parse(text).expect("the comment inside the argument list is skipped");
        assert_eq!(spline.points().len(), 1);
        assert_eq!(
            spline.points()[0].position(),
            Some([198.127792, 349.746460, 31.376495])
        );
        assert_eq!(spline.points()[0].script().len(), 1);
        assert_eq!(spline.points()[0].script()[0].verb, "ScriptSplineLookAtNpc");
    }

    #[test]
    fn a_stray_bracket_after_a_call_is_refused_and_says_where() {
        // The shipped `script/P63/n3112_CameraRandolfI.lua:7` has one: the call closes, a
        // commented-out alternative script follows, and then a second `)`. Whether the engine
        // tolerates that is not established, so the file is refused - by name and by byte.
        let text = "   Camera:MotionSpline_AddSplinePoint( 198.127792 , 349.746460 , 31.376495 , 0.000000 , [[Camera:ScriptSplineLookAtNpc(0);]]) --[[Camera:ScriptSplineLookAtPosition(193.656,350.246,36.360);]] )\n";
        let error = parse(text).expect_err("the stray bracket is refused");
        assert!(error.reason.contains("stray `)`"), "{}", error.reason);
        assert!(error.offset > 180, "{}", error.offset);
    }

    #[test]
    fn the_parser_refuses_what_it_cannot_read_and_says_where() {
        for (text, reason) in [
            ("Kamera:MotionSpline_Reset()", "receiver"),
            ("Camera:MotionSpline_Reset(", "not closed"),
            ("Camera:ScriptAddSpline(0,1)", "not a motion-spline call"),
            ("Camera:MotionSpline_AddSplinePoint(1,2)", "takes 3 numbers"),
            (
                "Camera:MotionSpline_SetMovementLength(1,2)",
                "takes 1 number",
            ),
            (
                "Camera:MotionSpline_SetMovementLength(1.2.3)",
                "is not a number",
            ),
            ("Camera:MotionSpline_SetMovementLength(1e999)", "not finite"),
        ] {
            let error = parse(text).expect_err("the text is refused");
            assert!(
                error.reason.contains(reason),
                "`{text}`: expected a reason containing `{reason}`, got `{}`",
                error.reason
            );
        }
    }

    #[test]
    fn a_file_over_the_bound_is_refused_rather_than_allocated() {
        let text = " ".repeat(MAX_FILE_BYTES + 1);
        assert!(parse(&text)
            .expect_err("the file is refused")
            .reason
            .contains("longer than"));
    }
}
