// SPDX-License-Identifier: GPL-3.0-or-later
//! The wrapped-text node (UI-TREE-10): one caption broken into lines of at most `wrap` characters,
//! drawn one line per `line_h` pixels down the node's rectangle. This is the Custom Campaigns
//! description's "one label per wrapped line" (MOD-02-17) as one node.

/// How a [`Kind::Paragraph`](super::Kind::Paragraph) breaks its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wrap {
    /// Characters per line.
    pub chars: usize,
    /// Pixels (canvas) from one line's top to the next.
    pub line_h: u32,
    /// Lines drawn at most.
    pub max_lines: usize,
}

/// `text` broken into lines: a `\n` starts a paragraph, words are kept whole and joined by one
/// space, a line holds at most `wrap.chars` characters (a longer word has a line of its own), and
/// only the first `wrap.max_lines` lines are kept.
pub fn wrap_lines(text: &str, wrap: Wrap) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let fits =
                line.is_empty() || line.chars().count() + 1 + word.chars().count() <= wrap.chars;
            if fits {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            } else {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
            }
        }
        lines.push(line);
    }
    lines.into_iter().take(wrap.max_lines).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Wrap = Wrap {
        chars: 10,
        line_h: 24,
        max_lines: 3,
    };

    #[test]
    fn words_are_kept_whole_and_lines_are_capped() {
        assert_eq!(wrap_lines("aaa bbb ccc ddd", W), vec!["aaa bbb", "ccc ddd"]);
        assert_eq!(
            wrap_lines("one two three four five six seven", W),
            vec!["one two", "three four", "five six"]
        );
    }

    #[test]
    fn a_newline_starts_a_paragraph_and_a_long_word_has_its_own_line() {
        assert_eq!(wrap_lines("ab\n\ncd", W), vec!["ab", "", "cd"]);
        assert_eq!(
            wrap_lines("a incomprehensible b", W),
            vec!["a", "incomprehensible", "b"]
        );
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        assert_eq!(wrap_lines("", W), vec![String::new()]);
    }
}
