// SPDX-License-Identifier: GPL-3.0-or-later
//! The text format, and why a bad line is a warning rather than a failure.
//!
//! ```text
//! # a comment
//! camera.ease_seconds = 0.3
//! camera.zoom_distance = 15, 30, 45, 45
//! audio.max_voices = 64
//! ```
//!
//! One `section.key = value` per line. `#` or `;` starts a comment, on its own line or after a
//! value (outside double quotes); a blank line is skipped. A value is a decimal for a float key, a
//! whole number for an int key, `true`/`false` (also `on`/`off`, `yes`/`no`, `1`/`0`), a
//! comma-separated list **as long as the key's default** for a list key, and quoted or bare text for
//! a text key.
//!
//! **Nothing in this module rejects a file.** A line that does not parse, names no key, has the
//! wrong kind or repeats a key becomes a [`Problem`]; the caller collects them as warnings and the
//! key keeps the value it had. A typo therefore never keeps the game from starting, and a mod
//! written for a newer build still loads on an older one (the keys it adds are simply reported).

use crate::keys::{self, Key, Kind, Section};
use crate::values::Value;

/// One `section.key = value` that named a registry key and parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    /// The key.
    pub key: Key,
    /// The value, already type-checked against the key.
    pub value: Value,
    /// The 1-based line in the file.
    pub line: usize,
}

/// A line that did nothing, with the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The 1-based line in the file.
    pub line: usize,
    /// What is wrong, in one sentence.
    pub message: String,
}

/// Parse one layer's text against the real registry.
pub fn parse_layer(text: &str) -> (Vec<Setting>, Vec<Problem>) {
    parse_layer_in(text, keys::KEY_SLICES)
}

/// Parse one layer's text against any key slices (a test's small registry, the real one).
pub fn parse_layer_in(text: &str, sections: &[&[Key]]) -> (Vec<Setting>, Vec<Problem>) {
    let mut settings: Vec<Setting> = Vec::new();
    let mut problems: Vec<Problem> = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    for (index, raw) in text.lines().enumerate() {
        let line = index.saturating_add(1);
        let content = strip_comment(raw).trim();
        if content.is_empty() {
            continue;
        }
        let Some((name, value)) = content.split_once('=') else {
            problems.push(Problem {
                line,
                message: format!("\"{content}\" is not `section.key = value`"),
            });
            continue;
        };
        let name = name.trim();
        let Some((section_name, key_name)) = name.split_once('.') else {
            problems.push(Problem {
                line,
                message: format!(
                    "\"{name}\" has no section; write it as `section.key`, for example `camera.ease_seconds`"
                ),
            });
            continue;
        };
        let Some(section) = Section::parse(section_name) else {
            problems.push(Problem {
                line,
                message: format!(
                    "unknown section \"{section_name}\"; the sections are {}",
                    sections_list()
                ),
            });
            continue;
        };
        let key_name = key_name.trim().to_ascii_lowercase();
        let Some(key) = keys::find_in(sections, section, &key_name) else {
            problems.push(Problem {
                line,
                message: format!(
                    "unknown key \"{}.{key_name}\"; see docs/CONFIG-REFERENCE.md",
                    section.name()
                ),
            });
            continue;
        };
        match parse_value(key, value.trim()) {
            Ok(parsed) => {
                if let Some(earlier) = settings
                    .iter()
                    .find(|s| s.key.key == key.key && s.key.section == key.section)
                {
                    problems.push(Problem {
                        line,
                        message: format!(
                            "\"{}\" is already given on line {}; this value wins",
                            key.path(),
                            earlier.line
                        ),
                    });
                }
                settings.push(Setting {
                    key,
                    value: parsed,
                    line,
                });
            }
            Err(message) => problems.push(Problem {
                line,
                message: format!("\"{}\": {message}", key.path()),
            }),
        }
    }
    (settings, problems)
}

/// The value of `key` from a file's text: `Ok(value)`, or `Err(why)`.
fn parse_value(key: Key, text: &str) -> Result<Value, String> {
    match key.kind {
        Kind::F32 => {
            let value = text
                .parse::<f32>()
                .map_err(|_| format!("\"{text}\" is not a number"))?;
            if !value.is_finite() {
                return Err(format!("\"{text}\" is not a finite number"));
            }
            Ok(Value::F32(value))
        }
        Kind::F32List => {
            let want = match key.default {
                crate::keys::DefaultValue::F32List(list) => list.len(),
                _ => 0,
            };
            let mut out = Vec::with_capacity(want);
            for part in text.split(',') {
                let part = part.trim();
                let value = part
                    .parse::<f32>()
                    .map_err(|_| format!("\"{part}\" is not a number"))?;
                if !value.is_finite() {
                    return Err(format!("\"{part}\" is not a finite number"));
                }
                out.push(value);
            }
            if out.len() != want {
                return Err(format!(
                    "expects {want} comma-separated number{}, got {}",
                    if want == 1 { "" } else { "s" },
                    out.len()
                ));
            }
            Ok(Value::F32List(out))
        }
        Kind::Int => {
            let value = text
                .parse::<i64>()
                .map_err(|_| format!("\"{text}\" is not a whole number"))?;
            Ok(Value::Int(value))
        }
        Kind::Bool => match text.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Ok(Value::Bool(true)),
            "false" | "off" | "no" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!("\"{text}\" is not true/false (or on/off, 1/0)")),
        },
        Kind::Text => {
            let value = text.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            if value.is_empty() {
                return Err("empty text".to_string());
            }
            Ok(Value::Text(value.to_string()))
        }
    }
}

/// The line up to an unquoted `#` or `;`.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (at, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => return line.get(..at).unwrap_or(line),
            _ => {}
        }
    }
    line
}

fn sections_list() -> String {
    Section::ALL
        .iter()
        .map(|s| s.name())
        .collect::<Vec<_>>()
        .join(", ")
}
