// SPDX-License-Identifier: GPL-3.0-or-later
//! Errors: the Lua 4.0 error model as Rust values.
//!
//! Lua 4.0 has two error channels, both observable from the host: a *syntax* error from
//! the parser and a *run-time* error from an executing chunk (`error`, a bad index, a
//! call to a non-function). Lua also reports a small set of resource failures. We model
//! exactly that with [`LuaErrorKind`], so a caller can distinguish "the chunk would never
//! compile" from "the chunk ran and raised".
//!
//! The message is the Lua message verbatim (for example
//! ``'end' expected;\n  last token read: `<eof>' at line 3 in "test"``). The engine's
//! `_ERRORMESSAGE` handler is a host concern and lives outside this crate.

use std::fmt;

use crate::value::Value;

/// Which channel produced a failure.
///
/// The variant names line up with Lua 4.0's own status vocabulary (`"syntax error"`,
/// `"run-time error"`, memory/limit failures) so `call`'s protected mode can report them
/// exactly as the reference does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LuaErrorKind {
    /// The chunk did not lex or parse.
    Syntax,
    /// The chunk executed and raised.
    Runtime,
    /// A documented resource bound was exceeded (memory, call depth, table size).
    Limit,
    /// The host environment refused (a missing file loader, for instance).
    Io,
    /// One of our own invariants failed. Never expected; reported rather than aborted.
    Internal,
}

impl LuaErrorKind {
    /// The name Lua 4.0 uses in `call`'s protected-mode error string.
    pub fn as_str(self) -> &'static str {
        match self {
            LuaErrorKind::Syntax => "syntax error",
            LuaErrorKind::Runtime => "run-time error",
            LuaErrorKind::Limit => "memory error",
            LuaErrorKind::Io => "file error",
            LuaErrorKind::Internal => "error in error handling",
        }
    }
}

impl fmt::Display for LuaErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One frame of the Lua call stack at the moment an error escaped: the chunk a function was
/// compiled from, the line it was running and how the function is named.
///
/// The engine's own console line names only the NPC and the error code (`0x008D0750`,
/// SCRIPT-01-04); a traceback is what makes a failure diagnosable, so the host asks for it
/// (owner item, scripts-r70). The frames are filled while the error unwinds: only a failed call
/// pays for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// The chunk name the reference spells in its messages (`file `script/p1/n0.lua'`).
    pub source: String,
    /// The line the frame was running, or 0 when the machine cannot tell.
    pub line: u32,
    /// How the function is named: `OnDeathEvent`, `function `GdsRtsFigure.AddGoods'', `main`.
    pub function: String,
}

impl Frame {
    /// `function at source:line`, the spelling a traceback line uses.
    pub fn describe(&self) -> String {
        let source = self.source.trim();
        let where_at = if source.is_empty() {
            "?".to_string()
        } else {
            source.to_string()
        };
        if self.line == 0 {
            format!("{} at {where_at}", self.function)
        } else {
            format!("{} at {where_at}:{}", self.function, self.line)
        }
    }
}

/// An error with the Lua message and its channel.
///
/// Equality compares the channel and the message only: the frames and the called host function
/// are diagnosis, so `assert_eq!` on an error a test provokes is not sensitive to how deep the
/// call stack happened to be (scripts-r70 review).
#[derive(Clone, Debug)]
pub struct LuaError {
    pub kind: LuaErrorKind,
    pub message: String,
    /// The Lua frames the error escaped through, innermost first. Empty when the error never
    /// entered a script (a syntax error, a refused load) or the machine kept no frames. Filled
    /// only on the way out of a failed call, so a call that succeeds never builds one.
    pub frames: Vec<Frame>,
    /// The host function whose call raised, when one did (`GdsRtsFigure.AddGoods`): a bad
    /// argument is named by the binding that refused it, not by the script line alone.
    pub called: Option<String>,
    /// Whether a host boundary has already reported this error to the console: a nested
    /// `run_file` reports once, not again as it passes through its caller.
    pub reported: bool,
    /// The Lua 5.5 error object, when the error was raised by 5.5 code (`error(v)`): a
    /// string, number, table, or any other value. `None` means the error is the message
    /// string itself (the 4.0 model and errors raised by the runtime).
    pub object: Option<Value>,
}

impl PartialEq for LuaError {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.message == other.message
    }
}

impl Eq for LuaError {}

impl LuaError {
    pub fn new(kind: LuaErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            frames: Vec::new(),
            called: None,
            reported: false,
            object: None,
        }
    }

    /// Attach a Lua 5.5 error object to this error.
    pub fn with_object(mut self, value: Value) -> Self {
        self.object = Some(value);
        self
    }

    /// The error object a protected call hands back: the 5.5 object when one was raised,
    /// otherwise the message string (Lua's rule: a nil error object becomes a string).
    pub fn error_value(&self) -> Value {
        match &self.object {
            Some(v) if !v.is_nil() => v.clone(),
            _ => Value::str(&self.message),
        }
    }

    pub fn syntax(message: impl Into<String>) -> Self {
        Self::new(LuaErrorKind::Syntax, message)
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new(LuaErrorKind::Runtime, message)
    }

    /// The script file and line the error came from.
    ///
    /// The **message's own place wins** when it has one: the 5.5 front end prefixes
    /// `line N:` (`interp55::at_line`) and a syntax message ends `at line N in file `x'`, and a
    /// frame's line is only as precise as the last line the machine noted in that function
    /// (scripts-r70 review). Otherwise the innermost frame answers.
    pub fn location(&self) -> Option<(String, u32)> {
        if let Some((file, line)) = split_location(&self.message) {
            return Some((file, line));
        }
        if let Some(line) = split_line_prefix(&self.message) {
            if let Some(file) = self.frames.first().map(|f| f.source.clone()) {
                return Some((file, line));
            }
        }
        let first = self.frames.first()?;
        Some((first.source.clone(), first.line))
    }

    /// The innermost `n` frames as one traceback line, innermost first. `a (f:1) <- b (f:2)`.
    pub fn traceback(&self, n: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        for frame in self.frames.iter().take(n) {
            parts.push(frame.describe());
        }
        parts.join(" <- ")
    }

    /// Attach the frames the error escaped through, if it has none yet: the innermost catcher
    /// wins, so the first caller to see the error records the deepest stack.
    pub fn at(&mut self, frames: Vec<Frame>) {
        if self.frames.is_empty() {
            self.frames = frames;
        }
    }
}

/// The leading `source:line: text` of a Lua message (`x:3:`, `script/p1/n0.lua:12:`), when it
/// has one. A syntax message's tail is looked at too (`... at line N in file `x'`).
fn split_location(message: &str) -> Option<(String, u32)> {
    if let Some((file, rest)) = message.split_once(':') {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            let line: u32 = digits.parse().ok()?;
            let file = file.trim_end_matches('\'').trim_start_matches("file `");
            if !file.is_empty() && !file.contains(' ') {
                return Some((file.to_string(), line));
            }
        }
    }
    // The parser's tail: "at line N in file `path'".
    let at = message.rfind(" at line ")? + " at line ".len();
    let rest = message.get(at..)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let line: u32 = digits.parse().ok()?;
    let tail = rest.get(digits.len()..)?.trim_start();
    let file = tail.strip_prefix("in file `")?.trim_end_matches('\'');
    (!file.is_empty()).then(|| (file.to_string(), line))
}

/// The 5.5 front end's own prefix `line N: text` (`interp55::at_line`), when the message has it.
fn split_line_prefix(message: &str) -> Option<u32> {
    let rest = message.strip_prefix("line ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || !rest.get(digits.len()..)?.starts_with(':') {
        return None;
    }
    digits.parse().ok()
}

impl fmt::Display for LuaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LuaError {}

/// Fallible work in this crate returns `R<T>`.
pub type R<T> = Result<T, LuaError>;

impl From<sf_core::error::Error> for LuaError {
    /// A workspace error becomes the nearest Lua channel. Context is kept in the message
    /// so a failure from a host-provided file loader is still diagnosable.
    fn from(e: sf_core::error::Error) -> Self {
        use sf_core::error::ErrorKind::*;
        let kind = match e.kind() {
            Io => LuaErrorKind::Io,
            Limit => LuaErrorKind::Limit,
            Parse | Schema => LuaErrorKind::Syntax,
            Unsupported | Internal => LuaErrorKind::Internal,
            _ => LuaErrorKind::Internal,
        };
        Self {
            kind,
            message: e.to_string(),
            frames: Vec::new(),
            called: None,
            reported: false,
            object: None,
        }
    }
}

impl From<LuaError> for sf_core::error::Error {
    fn from(e: LuaError) -> Self {
        use sf_core::error::ErrorKind::*;
        let kind = match e.kind {
            LuaErrorKind::Io => Io,
            LuaErrorKind::Limit => Limit,
            LuaErrorKind::Syntax => Parse,
            LuaErrorKind::Runtime | LuaErrorKind::Internal => Internal,
        };
        sf_core::error::Error::new(kind).context(e.message)
    }
}
