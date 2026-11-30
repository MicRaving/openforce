// SPDX-License-Identifier: GPL-3.0-or-later
//! The `Camera:ScriptAdd*` program: the text a cutscene hands the engine, lexed and nothing more.
//!
//! # What the program is
//!
//! `ExecuteCameraScript{Script = <string>}` passes a **string program** to
//! `CGdsExecuteCameraScript:new(params.Script)` (`script/GdsCameraHelper.lua:279-289`), and
//! `CreateCameraScript` builds that string by concatenating what the `Add*` helpers return
//! (`:238-250`). Every call the shipped helpers emit has the shape
//! `Camera:<verb>(<arg>, <arg>, ...)` — `ScriptReset` (`:216`), `ScriptAddLookAt` (`:48`, `:64`),
//! `ScriptAddLookAtRelative` (`:80`), `ScriptAddMoveTo` (`:106`, `:122`),
//! `ScriptAddMoveToRelative` (`:138`), `ScriptAddSpline` (`:162`), `ScriptAddDeploy` (`:188`),
//! `ScriptStart` (`:225`) — and 132 shipped files carry such a program as a Lua long string, in
//! the same shape (e.g. `script/p104/n32014_cutsceneStartFlee.lua:8-13`).
//!
//! **It is not Lua, and that is measured, not assumed.** `AddSpline` inserts its path
//! **unquoted**: `"..splinefile.."` sits between two commas with no quote characters around it
//! (`:160-162`), so the helper's output is `Camera:ScriptAddSpline(0,10,0,script\\p101\\x.lua)`
//! — a syntax error for Lua, and accepted by the engine, which reads the string itself. So this
//! module is a lexer for that bespoke grammar: it records the receiver, the verb and the
//! argument tokens, and assigns them **no meaning**.
//!
//! # Where the meaning lives, and why the seam is a string
//!
//! The verbs' argument order, units and laws are the renderer's
//! (`sf_render::camera_path`), because that is where a camera exists. It cannot be expressed as
//! a dependency: `sf-script` and `sf-render` are both **layer 4** and `xtask/src/layers.rs`
//! refuses a same-layer edge in either direction. The seam is therefore the program's own
//! vocabulary — [`CameraCall::verb`] is the engine's registered name (class `CDrwCamera`,
//! `crates/sf-script/src/surface.rs:214-236`) and [`CameraCall::numeric_args`] is its numbers:
//!
//! ```ignore
//! let script = sf_script::camera_program::parse(program_text)?;
//! let mut path = sf_render::CameraProgram::new();
//! for call in script.calls() {
//!     let Some(args) = call.numeric_args() else { continue }; // a text argument: the
//!     path.push_verb(call.verb(), args)?;                     // renderer refuses the verb
//! }
//! ```
//!
//! # What is bounded (a script string is untrusted input)
//!
//! [`MAX_PROGRAM_BYTES`], [`MAX_CALLS`], [`MAX_ARGS`], [`MAX_IDENT_BYTES`] and
//! [`MAX_ARG_BYTES`]. Exceeding any is a [`ParseError`], never a panic and never an allocation
//! that the input chose (`AGENTS.md`, rule "No panics on input"). Nothing here reads the clock, the environment
//! or a file: the same text always lexes to the same calls.

/// The largest program this lexer accepts, in bytes.
pub const MAX_PROGRAM_BYTES: usize = 64 * 1024;

/// The largest number of calls in one program.
pub const MAX_CALLS: usize = 4096;

/// The largest number of arguments in one call.
pub const MAX_ARGS: usize = 12;

/// The largest receiver or verb name, in bytes.
pub const MAX_IDENT_BYTES: usize = 48;

/// The largest quoted or bare text argument, in bytes.
pub const MAX_ARG_BYTES: usize = 512;

/// The receiver every shipped camera call names (`GdsCameraHelper.lua:216` and all call sites).
pub const RECEIVER: &str = "Camera";

/// A syntax failure: where, and why. The reason is a fixed phrase so a report can group them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset in the program text.
    pub offset: usize,
    /// What was expected or exceeded.
    pub reason: &'static str,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "camera program at byte {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for ParseError {}

/// One argument token: a number, a quoted string, or a bare word (a path, in practice).
#[derive(Clone, Debug, PartialEq)]
pub enum CameraArg {
    /// A finite `f64`. `inf`/`nan` are refused at the lexer, not carried.
    Number(f64),
    /// A double-quoted string, **verbatim** (the quotes are not part of it, escapes are not
    /// interpreted). No modelled verb takes one; it is kept so a refusal can quote the path.
    Text(String),
    /// A bare token: `script\\p1\\003spline.lua` as `AddSpline` emits it (`:162`).
    Word(String),
}

/// One `Camera:<verb>(...)` call.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraCall {
    /// The registered verb name, without the `Camera:` receiver and without the parentheses.
    pub verb: String,
    /// Every argument token, in the order written.
    pub args: Vec<CameraArg>,
    /// Byte offset of the call's first character.
    pub offset: usize,
    numbers: Vec<f64>,
    all_numbers: bool,
}

impl CameraCall {
    /// The argument numbers, in order, when **every** argument is a number.
    ///
    /// `None` when any argument is text — the renderer's `push_verb` takes numbers, so a call
    /// with a text argument reaches it as "this verb is not one the path evaluator models",
    /// which is the honest answer for `ScriptAddSpline`.
    pub fn numeric_args(&self) -> Option<&[f64]> {
        self.all_numbers.then_some(self.numbers.as_slice())
    }

    /// The first text argument, quoted or bare.
    pub fn text_arg(&self) -> Option<&str> {
        self.args.iter().find_map(|arg| match arg {
            CameraArg::Text(text) | CameraArg::Word(text) => Some(text.as_str()),
            CameraArg::Number(_) => None,
        })
    }
}

/// A lexed program: its calls, in program order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CameraScript {
    calls: Vec<CameraCall>,
}

impl CameraScript {
    /// The calls, in the order the program writes them.
    pub fn calls(&self) -> &[CameraCall] {
        &self.calls
    }

    /// How many calls the program contains.
    pub fn len(&self) -> usize {
        self.calls.len()
    }

    /// True when the program names nothing.
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// The verb names, in order — what a report quotes.
    pub fn verbs(&self) -> impl Iterator<Item = &str> {
        self.calls.iter().map(|call| call.verb.as_str())
    }
}

/// Lex a camera program.
///
/// Accepts `Camera:<verb>(<args>)` separated by whitespace and `;` (`GdsCameraHelper.lua:356`
/// writes two calls on one line, `;`-separated). Refuses: a program over
/// [`MAX_PROGRAM_BYTES`], a receiver that is not [`RECEIVER`], a call over [`MAX_CALLS`], an
/// argument list over [`MAX_ARGS`], an identifier over [`MAX_IDENT_BYTES`], a text argument over
/// [`MAX_ARG_BYTES`], an unterminated string, a non-finite number, and any byte that is not part
/// of the grammar. It does **not** judge whether a verb exists: that is the renderer's table.
pub fn parse(text: &str) -> Result<CameraScript, ParseError> {
    if text.len() > MAX_PROGRAM_BYTES {
        return Err(ParseError {
            offset: 0,
            reason: "program is longer than 65536 bytes",
        });
    }
    let mut cursor = Cursor::new(text);
    let mut calls: Vec<CameraCall> = Vec::new();
    loop {
        cursor.skip_separators();
        if cursor.peek().is_none() {
            break;
        }
        if calls.len() >= MAX_CALLS {
            return Err(ParseError {
                offset: cursor.offset,
                reason: "program has more than 4096 calls",
            });
        }
        calls.push(cursor.call()?);
    }
    Ok(CameraScript { calls })
}

/// A byte cursor that never indexes: `split_first`/`split_at` only (`AGENTS.md`, rule "No panics on input").
struct Cursor<'a> {
    rest: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Cursor {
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
            reason: "the program ends inside a call",
        })?;
        self.rest = tail;
        self.offset = self.offset.saturating_add(1);
        Ok(*first)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(byte) if byte.is_ascii_whitespace()) {
            let _ = self.bump();
        }
    }

    fn skip_separators(&mut self) {
        loop {
            match self.peek() {
                Some(byte) if byte.is_ascii_whitespace() || byte == b';' => {
                    let _ = self.bump();
                }
                _ => return,
            }
        }
    }

    fn expect(&mut self, want: u8, reason: &'static str) -> Result<(), ParseError> {
        if self.peek() == Some(want) {
            let _ = self.bump();
            Ok(())
        } else {
            Err(ParseError {
                offset: self.offset,
                reason,
            })
        }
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

    fn ident(&mut self, reason: &'static str) -> Result<&'a str, ParseError> {
        let start = self.offset;
        let bytes = self.take_while(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if bytes.is_empty() {
            return Err(ParseError {
                offset: start,
                reason,
            });
        }
        if bytes.len() > MAX_IDENT_BYTES {
            return Err(ParseError {
                offset: start,
                reason: "identifier is longer than 48 bytes",
            });
        }
        std::str::from_utf8(bytes).map_err(|_| ParseError {
            offset: start,
            reason: "identifier is not UTF-8",
        })
    }

    fn call(&mut self) -> Result<CameraCall, ParseError> {
        let offset = self.offset;
        let receiver = self.ident("expected a receiver name (`Camera`)")?;
        if receiver != RECEIVER {
            return Err(ParseError {
                offset,
                reason: "expected the `Camera` receiver: every shipped camera call names it",
            });
        }
        self.skip_space();
        self.expect(b':', "expected `:` between the receiver and the verb")?;
        self.skip_space();
        let verb = self
            .ident("expected a verb name after `Camera:`")?
            .to_string();
        self.skip_space();
        self.expect(b'(', "expected `(` after the verb")?;

        let mut args: Vec<CameraArg> = Vec::new();
        let mut numbers: Vec<f64> = Vec::new();
        let mut all_numbers = true;
        loop {
            self.skip_space();
            match self.peek() {
                Some(b')') => {
                    let _ = self.bump();
                    break;
                }
                None => {
                    return Err(ParseError {
                        offset: self.offset,
                        reason: "the argument list is not closed",
                    })
                }
                _ => {}
            }
            if args.len() >= MAX_ARGS {
                return Err(ParseError {
                    offset: self.offset,
                    reason: "a call has more than 12 arguments",
                });
            }
            let arg = self.argument()?;
            match &arg {
                CameraArg::Number(value) => numbers.push(*value),
                CameraArg::Text(_) | CameraArg::Word(_) => all_numbers = false,
            }
            args.push(arg);
            self.skip_space();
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
                        reason: "the argument list is not closed",
                    })
                }
                _ => {
                    return Err(ParseError {
                        offset: self.offset,
                        reason: "expected `,` or `)` after an argument",
                    })
                }
            }
        }
        Ok(CameraCall {
            verb,
            args,
            offset,
            numbers,
            all_numbers,
        })
    }

    fn argument(&mut self) -> Result<CameraArg, ParseError> {
        let start = self.offset;
        match self.peek() {
            Some(b'"') => self.text(start),
            Some(byte) if byte.is_ascii_digit() || byte == b'-' || byte == b'+' || byte == b'.' => {
                let bytes = self.take_while(|byte| {
                    byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'+' | b'e' | b'E')
                });
                let text = std::str::from_utf8(bytes).map_err(|_| ParseError {
                    offset: start,
                    reason: "a number is not ASCII",
                })?;
                let value: f64 = text.parse().map_err(|_| ParseError {
                    offset: start,
                    reason: "a token starting with a digit is not a number",
                })?;
                if !value.is_finite() {
                    return Err(ParseError {
                        offset: start,
                        reason: "a number is not finite",
                    });
                }
                Ok(CameraArg::Number(value))
            }
            Some(_) => {
                // Lua 4.0 joins numbers into a string with `%.14g` and paths arrive unquoted
                // from `AddSpline` (`:162`), so a bare token is a word, not an error.
                let bytes = self.take_while(|byte| {
                    !matches!(byte, b',' | b')' | b'"') && !byte.is_ascii_whitespace()
                });
                if bytes.is_empty() {
                    return Err(ParseError {
                        offset: start,
                        reason: "expected an argument",
                    });
                }
                if bytes.len() > MAX_ARG_BYTES {
                    return Err(ParseError {
                        offset: start,
                        reason: "a text argument is longer than 512 bytes",
                    });
                }
                let text = std::str::from_utf8(bytes).map_err(|_| ParseError {
                    offset: start,
                    reason: "a text argument is not UTF-8",
                })?;
                Ok(CameraArg::Word(text.to_string()))
            }
            None => Err(ParseError {
                offset: start,
                reason: "expected an argument",
            }),
        }
    }

    fn text(&mut self, start: usize) -> Result<CameraArg, ParseError> {
        let _ = self.bump(); // the opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.peek() {
                Some(b'"') => {
                    let _ = self.bump();
                    break;
                }
                // A backslash escapes the next byte: `"script\\p1\\x.lua"` stays verbatim.
                Some(b'\\') => {
                    let _ = self.bump();
                    out.push(b'\\');
                    let next = self.bump()?;
                    out.push(next);
                }
                Some(byte) => {
                    let _ = self.bump();
                    out.push(byte);
                }
                None => {
                    return Err(ParseError {
                        offset: start,
                        reason: "a string argument is not closed",
                    })
                }
            }
            if out.len() > MAX_ARG_BYTES {
                return Err(ParseError {
                    offset: start,
                    reason: "a text argument is longer than 512 bytes",
                });
            }
        }
        let text = String::from_utf8(out).map_err(|_| ParseError {
            offset: start,
            reason: "a string argument is not UTF-8",
        })?;
        Ok(CameraArg::Text(text))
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

    #[test]
    fn the_helpers_own_output_lexes_to_its_verbs_and_numbers() {
        // The exact text `CreateCameraScript{CameraReset(), AddLookAt(22,1,111,222,16),
        // AddMoveTo(22,1,111,234,22), CameraStart()}` produces (`GdsCameraHelper.lua:248-252`,
        // emitted at `:216`, `:48`, `:106`, `:225`).
        let text = "\tCamera:ScriptReset()\n\tCamera:ScriptAddLookAt(0,22,1,111,222,16)\n\tCamera:ScriptAddMoveTo(0,22,1,111,234,22)\n\tCamera:ScriptStart()\n";
        let script = parse(text).unwrap();
        assert_eq!(
            script.verbs().collect::<Vec<_>>(),
            vec![
                "ScriptReset",
                "ScriptAddLookAt",
                "ScriptAddMoveTo",
                "ScriptStart"
            ]
        );
        assert_eq!(
            script.calls()[1].numeric_args().unwrap(),
            &[0.0, 22.0, 1.0, 111.0, 222.0, 16.0]
        );
    }

    #[test]
    fn a_semicolon_separates_calls_and_a_value_keeps_its_rank() {
        // `CutSceneEnd_StopAnyCamera` (`GdsCameraHelper.lua:356`) writes two calls on one line.
        let script =
            parse(" Camera:ScriptDeactivateControllers(); Camera:SetViewAngles(0.8, 0.8) ")
                .unwrap();
        assert_eq!(
            script.verbs().collect::<Vec<_>>(),
            vec!["ScriptDeactivateControllers", "SetViewAngles"]
        );
        assert_eq!(script.calls()[1].numeric_args().unwrap(), &[0.8, 0.8]);
    }

    #[test]
    fn an_unescaped_path_is_a_word_and_a_quoted_one_is_text() {
        // `AddSpline` inserts the path with no quotes (`:160-162`) ...
        let bare = parse(r#"Camera:ScriptAddSpline(0,10,0,script\\p101\\x.lua)"#).unwrap();
        assert_eq!(bare.calls()[0].text_arg(), Some(r"script\\p101\\x.lua"));
        assert!(bare.calls()[0].numeric_args().is_none());
        // ... and the hand-written p59 program quotes it (`script/p59/n1363.lua:12`).
        let quoted =
            parse(r#"Camera:ScriptAddSpline(10,25,0,"script\\p1\\003spline.lua")"#).unwrap();
        assert_eq!(
            quoted.calls()[0].text_arg(),
            Some(r"script\\p1\\003spline.lua")
        );
    }

    #[test]
    fn a_lua_printf_number_reads_back_as_the_same_value() {
        // Lua 4.0 formats a number with `%.14g`, so `0.1 + 0.2` arrives as `0.3`.
        let script = parse("Camera:ScriptAddDeploy(0,0.3,1e+06,-0.5,2.5e-3,0,0,0)").unwrap();
        let args = script.calls()[0].numeric_args().unwrap();
        assert_eq!(args, &[0.0, 0.3, 1_000_000.0, -0.5, 0.0025, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn the_lexer_refuses_a_program_it_cannot_read_and_says_where() {
        for (text, reason) in [
            ("Kamera:ScriptReset()", "`Camera` receiver"),
            ("Camera ScriptReset()", "`:`"),
            ("Camera:ScriptReset(", "not closed"),
            ("Camera:ScriptReset(1", "not closed"),
            (
                "Camera:ScriptAddMoveTo(1,2,3,4,5,6) junk(",
                "`Camera` receiver",
            ),
            ("Camera:ScriptAddMoveTo(1 2)", "after an argument"),
            (r#"Camera:ScriptAddSpline(0,1,"unterminated)"#, "not closed"),
            (
                "Camera:ScriptAddDeploy(1.2.3,0,1,2,3,4,5,6)",
                "not a number",
            ),
            ("Camera:ScriptAddDeploy(1e999,0,1,2,3,4,5,6)", "not finite"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(
                err.reason.contains(reason),
                "`{text}`: expected a reason containing `{reason}`, got `{}`",
                err.reason
            );
        }
    }

    #[test]
    fn a_program_over_the_bound_is_refused_rather_than_allocated() {
        let one_call = "Camera:R();";
        let text = one_call.repeat(MAX_CALLS + 1);
        assert_eq!(
            parse(&text).unwrap_err().reason,
            "program has more than 4096 calls"
        );
        let too_long = " ".repeat(MAX_PROGRAM_BYTES + 1);
        assert_eq!(
            parse(&too_long).unwrap_err().reason,
            "program is longer than 65536 bytes"
        );
    }

    #[test]
    fn fourteen_arguments_are_refused() {
        let text = "Camera:ScriptAddDeploy(0,1,2,3,4,5,6,7,8,9,10,11,12)";
        assert_eq!(
            parse(text).unwrap_err().reason,
            "a call has more than 12 arguments"
        );
    }

    #[test]
    fn lexing_is_deterministic_and_order_preserving() {
        let text =
            "Camera:ScriptReset()\nCamera:ScriptAddMoveTo(0,2,1,1,2,3)\nCamera:ScriptStart()";
        let first = parse(text).unwrap();
        let second = parse(text).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.len(), 3);
    }
}
