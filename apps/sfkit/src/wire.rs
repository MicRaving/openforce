// SPDX-License-Identifier: GPL-3.0-or-later
//! The JSON-lines request shape shared by the control channel and `sfkit command batch`.
//!
//! One request per line, one reply per line, over any byte stream that implements
//! [`BufRead`]/[`Write`] — a TCP connection for the control channel, a file or stdin for the
//! batch front. The shape is
//!
//! ```text
//! request:  {"id": <any>, "command": "<command id>", "params": { ... }}
//! reply:    {"id": <echo>, "ok": true,  "result": <value>}
//!        or {"id": <echo>, "ok": false, "error": {"kind": "<...>", "message": "<...>"}}
//! ```
//!
//! `id` is opaque to the registry and echoed unchanged, so a client can match replies to
//! requests. Both fronts route every request through [`commands::dispatch`], which is what
//! makes the three-front vocabulary automatic rather than a second list to maintain.

use crate::commands::{self, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::io::{BufRead, Read, Write};

/// The most bytes one request line may carry, so a client cannot make the reader allocate
/// without bound (`AGENTS.md`, rule "No panics on input").
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// One call to the shared reader: a whole line, the end of the stream, or a line that ran past
/// the size ceiling.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineRead {
    Line,
    Eof,
    TooLong,
}

/// Read one newline-terminated line into `buf`, never reading more than `max` bytes of content.
///
/// A final line without a trailing newline is still a line. If the content reaches the ceiling
/// before a newline, [`LineRead::TooLong`] is returned and the caller should refuse the request
/// rather than keep reading a stream it can no longer frame.
pub fn read_bounded_line<Rd: BufRead>(
    reader: &mut Rd,
    buf: &mut Vec<u8>,
    max: usize,
) -> R<LineRead> {
    buf.clear();
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let read = Read::take(&mut *reader, limit)
        .read_until(b'\n', buf)
        .map_err(|e| {
            Error::new(ErrorKind::Io)
                .context("read request line")
                .context(e.to_string())
        })?;
    if read == 0 {
        return Ok(LineRead::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if u64::try_from(read).unwrap_or(u64::MAX) > max as u64 {
        return Ok(LineRead::TooLong);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(LineRead::Line)
}

/// Dispatch one request line against `ctx` and render the reply line.
pub fn handle_line(ctx: &Context, line: &str) -> String {
    let request = match serde_json::from_str::<Value>(line) {
        Ok(value) => value,
        Err(e) => {
            return render(&json!({
                "id": Value::Null,
                "ok": false,
                "error": { "kind": "schema", "message": format!("request is not JSON: {e}") },
            }))
        }
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(command) = request.get("command").and_then(Value::as_str) else {
        return render(&json!({
            "id": id,
            "ok": false,
            "error": { "kind": "schema", "message": "request needs a string 'command'" },
        }));
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    match commands::dispatch(ctx, command, &params) {
        Ok(result) => render(&json!({ "id": id, "ok": true, "result": result })),
        Err(e) => render(&json!({
            "id": id,
            "ok": false,
            "error": { "kind": e.kind().to_string(), "message": e.to_string() },
        })),
    }
}

/// Answer request lines from `reader` on `writer` until the stream ends. This is the control
/// channel's per-connection loop and the `command batch` loop in one place.
pub fn serve_lines<Rd: BufRead, Wr: Write>(
    ctx: &Context,
    reader: &mut Rd,
    writer: &mut Wr,
) -> R<()> {
    let mut buf = Vec::new();
    loop {
        match read_bounded_line(reader, &mut buf, MAX_LINE_BYTES)? {
            LineRead::Eof => break,
            LineRead::TooLong => {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "a request line exceeded the {MAX_LINE_BYTES}-byte limit"
                )))
            }
            LineRead::Line => {
                if buf.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(&buf);
                if text.trim().is_empty() {
                    continue;
                }
                let reply = handle_line(ctx, &text);
                writeln!(writer, "{reply}").map_err(|e| {
                    Error::new(ErrorKind::Io)
                        .context("write reply")
                        .context(e.to_string())
                })?;
            }
        }
    }
    writer.flush().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("flush replies")
            .context(e.to_string())
    })
}

fn render(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| {
        String::from(
            "{\"ok\":false,\"error\":{\"kind\":\"internal\",\"message\":\"reply was not serialisable\"}}",
        )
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

    #[test]
    fn a_reply_is_only_a_reach_when_the_registry_knew_the_command() {
        let ctx = Context::new(std::env::temp_dir());
        let known = handle_line(
            &ctx,
            "{\"id\":1,\"command\":\"echo\",\"params\":{\"value\":\"x\"}}",
        );
        let known: Value = serde_json::from_str(&known).unwrap();
        assert_eq!(known.get("ok").and_then(Value::as_bool), Some(true));
        assert!(!known.to_string().contains("unknown command"));

        let unknown = handle_line(&ctx, "{\"id\":2,\"command\":\"no.such.command\"}");
        let unknown: Value = serde_json::from_str(&unknown).unwrap();
        assert_eq!(unknown.get("ok").and_then(Value::as_bool), Some(false));
        assert!(unknown.to_string().contains("unknown command"));
    }

    #[test]
    fn a_line_over_the_ceiling_is_refused_not_read() {
        let mut reader = std::io::BufReader::new(std::io::Cursor::new(vec![b'a'; 16]));
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_line(&mut reader, &mut buf, 8).unwrap(),
            LineRead::TooLong
        );
    }
}
