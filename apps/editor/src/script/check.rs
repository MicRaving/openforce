// SPDX-License-Identifier: GPL-3.0-or-later
//! The syntax check: the Lua parser reads the buffer without running it.
//!
//! The 4.0 parser (`sf_lua::check`) checks the shipped dialect; a chunk that starts with the Lua
//! 5.5 marker goes to the 5.5 parser instead, the same choice `sf_lua::run` makes. The parser
//! stops at its first error, so a check reports at most one problem. Its messages name the line
//! (`... at line N in <chunk>`); the line is read from there.

use sf_lua::Dialect;

/// One syntax problem: the 1-based line it was found on and the parser's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// Check `src` for syntax errors. An empty result means the text parses.
pub fn check(chunk_name: &str, src: &str) -> Vec<Problem> {
    let bytes = src.as_bytes();
    let result = if sf_lua::wants_lua55(bytes) {
        sf_lua::parse55(chunk_name, bytes, Dialect::Lua55).map(|_| ())
    } else {
        sf_lua::check(chunk_name, bytes)
    };
    match result {
        Ok(()) => Vec::new(),
        Err(e) => vec![Problem {
            line: line_in_message(&e.message),
            message: first_line(&e.message),
        }],
    }
}

/// The number after the last `at line ` in a parser message, or 1 when there is none.
fn line_in_message(msg: &str) -> usize {
    const MARK: &str = "at line ";
    let digits: String = msg
        .rfind(MARK)
        .and_then(|i| msg.get(i + MARK.len()..))
        .map(|rest| rest.chars().take_while(|c| c.is_ascii_digit()).collect())
        .unwrap_or_default();
    digits
        .parse::<usize>()
        .ok()
        .filter(|&n| n >= 1)
        .unwrap_or(1)
}

/// The parser's first line, without its trailing `;`: the part before the `last token read` note.
fn first_line(msg: &str) -> String {
    msg.lines()
        .next()
        .unwrap_or(msg)
        .trim_end_matches(';')
        .trim()
        .to_string()
}

/// The check as Problems-dock rows (UX-04): the open script's syntax error, live as its idle check
/// runs. An adapter only - [`check`] stays the one definition of the syntax rule.
///
/// A buffer that was never saved has no file to open, so its row carries no **Go**; the message
/// names the chunk it was checked under.
pub fn problems(
    name: &str,
    path: Option<&std::path::Path>,
    problems: &[Problem],
) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Jump, Problem as Row, Severity, Source};

    problems
        .iter()
        .map(|problem| {
            let place = path
                .and_then(|path| path.file_name())
                .map_or_else(|| name.to_string(), |n| n.to_string_lossy().into_owned());
            let row = Row::new(
                Severity::Error,
                Source::Script,
                format!("{place}:{}", problem.line),
                problem.message.as_str(),
            );
            match path {
                Some(path) => row.going_to(Jump::Line {
                    path: path.to_path_buf(),
                    line: problem.line,
                }),
                None => row,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn good_sample_has_no_problems() {
        let src = "local x = 1\nfunction f(a, b)\n  return a + b\nend\nprint(f(x, 2))\n";
        assert!(check("sample.lua", src).is_empty());
    }

    #[test]
    fn bad_sample_reports_its_line() {
        let src = "local a = 1\n\nx = = 1\n";
        let problems = check("sample.lua", src);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].line, 3);
        assert!(!problems[0].message.is_empty());
    }

    #[test]
    fn missing_end_is_reported() {
        let src = "if x then\n  y = 1\n";
        assert_eq!(check("sample.lua", src).len(), 1);
    }

    #[test]
    fn unterminated_string_is_reported() {
        let src = "x = 'abc\ny = 2\n";
        assert!(!check("sample.lua", src).is_empty());
    }

    #[test]
    fn empty_text_is_fine_and_never_panics() {
        assert!(check("empty.lua", "").is_empty());
        for src in ["(", ")", "end", "[[", "--[[", "'", "a..", "@@@", "é"] {
            // Any answer is acceptable; a panic is not.
            let _ = check("odd.lua", src);
        }
    }

    #[test]
    fn line_is_read_from_the_message() {
        assert_eq!(line_in_message("x expected at line 12 in f.lua"), 12);
        assert_eq!(line_in_message("no position here"), 1);
        assert_eq!(line_in_message("bad at line 0"), 1);
    }

    #[test]
    fn first_line_drops_the_note() {
        assert_eq!(
            first_line("unexpected symbol;\n  last token read: `=' at line 3 in f"),
            "unexpected symbol"
        );
    }

    #[test]
    fn the_problems_adapter_names_the_file_and_the_line() {
        use crate::ui::problems::{Jump, Severity, Source};
        let problems = check("sample.lua", "local a = 1\n\nx = = 1\n");
        assert_eq!(problems.len(), 1);
        let rows = super::problems(
            "sample.lua",
            Some(std::path::Path::new("mods/demo/script/sample.lua")),
            &problems,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].severity, Severity::Error);
        assert_eq!(rows[0].source, Source::Script);
        assert_eq!(rows[0].place, "sample.lua:3");
        assert_eq!(
            rows[0].jump,
            Some(Jump::Line {
                path: std::path::PathBuf::from("mods/demo/script/sample.lua"),
                line: 3
            })
        );
        // A buffer without a file still reports; it has nowhere to go.
        let unsaved = super::problems("untitled.lua", None, &problems);
        assert_eq!(unsaved[0].place, "untitled.lua:3");
        assert!(unsaved[0].jump.is_none());
    }

    /// A small official script from the corpus, when the corpus is present. Corpus tests read
    /// `SPELLFORCE_LUA` (the official Lua tree), else `SPELLFORCE_CORPUS`, and skip when neither
    /// is set — the workspace's corpus rule (no hard-coded local path).
    fn small_official_script() -> Option<(PathBuf, String)> {
        let root = ["SPELLFORCE_LUA", "SPELLFORCE_CORPUS"]
            .iter()
            .find_map(|key| {
                std::env::var_os(key)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
            })?;
        let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && depth < 3 {
                    stack.push((path, depth + 1));
                    continue;
                }
                let small = entry.metadata().map(|m| m.len() < 4000).unwrap_or(false);
                if small && path.extension().and_then(|e| e.to_str()) == Some("lua") {
                    if let Ok(bytes) = std::fs::read(&path) {
                        // Skip compiled chunks (they start with ESC) and non-UTF-8 files.
                        if bytes.first() != Some(&0x1b) {
                            if let Ok(text) = String::from_utf8(bytes) {
                                return Some((path, text));
                            }
                        }
                    }
                }
            }
        }
        None
    }

    #[test]
    fn official_script_checks_clean() {
        let Some((path, text)) = small_official_script() else {
            println!("skip: the Lua corpus is absent (set SPELLFORCE_CORPUS)");
            return;
        };
        let name = Path::new(&path).display().to_string();
        let problems = check(&name, &text);
        assert!(problems.is_empty(), "{name}: {problems:?}");
    }
}
