// SPDX-License-Identifier: GPL-3.0-or-later
//! The MCP front: JSON-RPC 2.0 over stdio, derived from the same registry as the CLI and the
//! control channel.
//!
//! `initialize`, `tools/list` and `tools/call` are implemented; `tools/list` is the registry
//! itself, so a command added to the table appears to agents with no further work
//! (`docs/ARCHITECTURE.md` section 5). Framing is one JSON-RPC message per line, which is the stdio
//! transport's shape; a line over the size ceiling is refused rather than read.

use crate::commands::{self, Context};
use crate::wire::{self, LineRead};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::io::{BufReader, Write};

/// The MCP protocol revision this server answers with when a client does not ask for one.
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Every registry command as an MCP tool: `name` is the command id (one vocabulary, no second
/// namespace), `description` is its summary, `inputSchema` is its params schema.
pub fn tool_list() -> Vec<Value> {
    commands::COMMANDS
        .iter()
        .map(|c| {
            json!({
                "name": c.id,
                "description": c.summary,
                "inputSchema": commands::params_schema(c),
            })
        })
        .collect()
}

/// Answer one JSON-RPC message, or `None` when it is a notification (no reply expected).
pub fn handle_message(ctx: &Context, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let reply_id = id.clone().unwrap_or(Value::Null);
    match message.get("method").and_then(Value::as_str) {
        Some("initialize") => Some(reply(
            reply_id,
            json!({
                "protocolVersion": requested_version(message),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "sfkit", "version": env!("CARGO_PKG_VERSION") },
            }),
        )),
        // Notifications carry no id and expect no reply.
        Some("notifications/initialized") | Some("initialized") => None,
        Some("ping") => Some(reply(reply_id, json!({}))),
        Some("tools/list") => Some(reply(reply_id, json!({ "tools": tool_list() }))),
        Some("tools/call") => Some(call_tool(ctx, reply_id, message)),
        Some(other) => {
            id.map(|_| error_reply(reply_id, -32601, &format!("method not found: {other}")))
        }
        None => id.map(|_| error_reply(reply_id, -32600, "request needs a string 'method'")),
    }
}

/// Serve JSON-RPC messages on stdin/stdout until stdin closes.
pub fn serve_stdio(ctx: &Context) -> R<()> {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();
    let mut buf = Vec::new();
    loop {
        match wire::read_bounded_line(&mut reader, &mut buf, wire::MAX_LINE_BYTES)? {
            LineRead::Eof => break,
            LineRead::TooLong => {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "an MCP message exceeded the {}-byte limit",
                    wire::MAX_LINE_BYTES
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
                let message: Value = match serde_json::from_str(&text) {
                    Ok(value) => value,
                    Err(e) => {
                        write_message(
                            &mut writer,
                            &error_reply(Value::Null, -32700, &format!("parse error: {e}")),
                        )?;
                        continue;
                    }
                };
                if let Some(response) = handle_message(ctx, &message) {
                    write_message(&mut writer, &response)?;
                }
            }
        }
    }
    writer.flush().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("flush MCP replies")
            .context(e.to_string())
    })
}

fn call_tool(ctx: &Context, id: Value, message: &Value) -> Value {
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_reply(id, -32602, "tools/call needs params.name");
    };
    // A tool we do not have is a protocol-level method-not-found, not a tool error, so a client
    // can tell "no such command" from "the command refused".
    if commands::by_id(name).is_none() {
        return error_reply(id, -32601, &format!("unknown command '{name}'"));
    }
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match commands::dispatch(ctx, name, &arguments) {
        Ok(value) => reply(
            id,
            json!({
                "content": [{ "type": "text", "text": render(&value) }],
                "isError": false,
            }),
        ),
        Err(e) => reply(
            id,
            json!({
                "content": [{ "type": "text", "text": e.to_string() }],
                "isError": true,
            }),
        ),
    }
}

fn requested_version(message: &Value) -> String {
    message
        .get("params")
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION)
        .to_string()
}

fn reply(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn render(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| String::from("null"))
}

fn write_message<W: Write>(writer: &mut W, message: &Value) -> R<()> {
    writeln!(writer, "{}", render(message)).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("write MCP message")
            .context(e.to_string())
    })?;
    writer.flush().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("flush MCP message")
            .context(e.to_string())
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
    fn tools_list_covers_the_registry_exactly() {
        let tools = tool_list();
        assert_eq!(tools.len(), commands::COMMANDS.len());
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        for spec in commands::COMMANDS {
            assert!(names.contains(&spec.id), "missing tool {}", spec.id);
        }
    }

    #[test]
    fn initialize_echoes_the_requested_protocol_version() {
        let ctx = Context::new(std::env::temp_dir());
        let request = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}});
        let response = handle_message(&ctx, &request).unwrap();
        assert_eq!(
            response
                .pointer("/result/protocolVersion")
                .and_then(Value::as_str),
            Some("2025-06-18")
        );
    }

    #[test]
    fn an_unknown_tool_is_a_method_not_found() {
        let ctx = Context::new(std::env::temp_dir());
        let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"no.such.command"}});
        let response = handle_message(&ctx, &request).unwrap();
        assert_eq!(
            response.pointer("/error/code").and_then(Value::as_i64),
            Some(-32601)
        );
        assert!(response.to_string().contains("unknown command"));
    }
}
