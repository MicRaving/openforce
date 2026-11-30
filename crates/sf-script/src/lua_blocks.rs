// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua long-string blocks of a source file.
//!
//! A shipped camera program is written as a Lua long string (`[[ … ]]`), and a motion-spline
//! file's per-point script is one too. Reading them needs one rule set, and it is the rule set
//! of **Lua**: a `--` comment runs to the end of the line, a `--[[ … ]]` block is a comment, and
//! a `[[` inside a quoted string is not a block.
//!
//! The scanner is a byte scanner, so it never indexes and never allocates on a count the file
//! chose (`AGENTS.md`, rule "No panics on input"). The blocks it returns are borrowed from the text it was given.

/// The `[[ … ]]` blocks of a Lua source, in file order, with the comments skipped.
///
/// A commented-out program is not shipped behaviour: `script/P213/n32592_CutsceneExtro.lua`
/// keeps five of its flights inside `--[[ … ]]`, and `script/p84/goblin_battle_004.lua` keeps
/// whole `MotionSpline_AddSplinePoint` lines behind `--`. Both are skipped here, as Lua would.
pub fn long_strings(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out: Vec<&str> = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let (_, rest) = bytes.split_at(index);
        if rest.starts_with(b"--[[") {
            let (_, tail) = rest.split_at(4);
            match tail.windows(2).position(|w| w == b"]]") {
                Some(at) => index = index.saturating_add(4 + at + 2),
                None => break,
            }
        } else if rest.starts_with(b"--") {
            match rest.iter().position(|b| *b == b'\n') {
                Some(at) => index = index.saturating_add(at + 1),
                None => break,
            }
        } else if rest.starts_with(b"[[") {
            let (_, tail) = rest.split_at(2);
            match tail.windows(2).position(|w| w == b"]]") {
                Some(at) => {
                    // `[[` and `]]` are ASCII, so both offsets are UTF-8 boundaries.
                    let (block, _) = tail.split_at(at);
                    if let Ok(block) = std::str::from_utf8(block) {
                        out.push(block);
                    }
                    index = index.saturating_add(2 + at + 2);
                }
                None => break,
            }
        } else if rest.starts_with(b"\"") || rest.starts_with(b"'") {
            // A quoted string can carry `[[`; skip it whole, escapes included.
            let Some(quote) = rest.first().copied() else {
                break;
            };
            let mut step = 1usize;
            while step < rest.len() {
                match rest.get(step) {
                    Some(b'\\') => step += 2,
                    Some(byte) if *byte == quote => {
                        step += 1;
                        break;
                    }
                    _ => step += 1,
                }
            }
            index = index.saturating_add(step);
        } else {
            index = index.saturating_add(1);
        }
    }
    out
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
    fn a_block_is_found_and_a_commented_one_is_not() {
        let text = "a = [[\nCamera:ScriptReset()\n]]\n--[[ Camera:ScriptReset() ]]\n-- a comment\nb = [[x]]\n";
        let blocks = long_strings(text);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].contains("ScriptReset"));
        assert_eq!(blocks[1], "x");
    }

    #[test]
    fn a_long_string_inside_a_quoted_string_is_not_a_block() {
        let text = "a = \"[[ not a block ]]\"\nb = [[real]]\n";
        let blocks = long_strings(text);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0], "real");
    }

    #[test]
    fn an_unterminated_block_stops_the_scan_without_panicking() {
        let blocks = long_strings("a = [[ never closed\n");
        assert!(blocks.is_empty());
    }
}
