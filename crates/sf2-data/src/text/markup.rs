// SPDX-License-Identifier: GPL-3.0-or-later
//! A text line, split into its literal text and the two markup systems the database carries
//! (`docs/spec/SF2-TEXT.md`, SF2-TEXT-MARKUP).
//!
//! Both systems are pure functions over the shipped string; nothing here touches the exe:
//!
//! * **Expression and timing cues** in dialog lines: `<point>`, `<yes>`, `<no>`, `<eangry>`, … Every
//!   `<…>` token is one cue; the display and voice driver walks the line token by token and hands
//!   each token to its handler (`src: 0x00788270 [decomp]`, 24 % of Gold base's dialog lines).
//!   `<BR>`/`<br>` is a line break, not an expression.
//! * **Substitution slots**: `%N%` in spell help (236 of 525 strings in 9044) and `%1%`..`%5%` in the
//!   UI strings of 9003. The number is a parameter slot a caller fills (spec O4), so a parsed line
//!   keeps the index rather than substituting.
//!
//! A parsed line is **not rendered**: [`Line`] is the caller's model of what the line is made of
//! (text, cue, break, slot), and the renderer/voice driver decides what a cue does.

/// One piece of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span<'a> {
    /// Literal text, exactly as the database spells it.
    Text(&'a str),
    /// An `<…>` expression or timing cue, without its angle brackets (`point`, `eangry`, `No`).
    Cue(&'a str),
    /// A line break: `<BR>` or `<br>` (case-insensitive).
    Break,
    /// A `%N%` substitution slot, with its index.
    Slot(u32),
}

/// A text line, split into its spans in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line<'a> {
    spans: Vec<Span<'a>>,
}

impl<'a> Line<'a> {
    /// Split one database string.
    ///
    /// A `<` without a following `>` on the same run, and a `%` that is not a complete `%N%`, stay
    /// literal text: the splitter never panics and never drops a byte of the input.
    pub fn parse(text: &'a str) -> Self {
        let mut spans = Vec::new();
        let mut pos = 0usize;
        let mut literal = 0usize;
        while let Some(rest) = text.get(pos..) {
            let Some(ch) = rest.chars().next() else {
                break;
            };
            match ch {
                '<' => {
                    let after = rest.get(ch.len_utf8()..).unwrap_or("");
                    let Some(close) = after.find('>') else {
                        pos += ch.len_utf8();
                        continue;
                    };
                    let token = after.get(..close).unwrap_or("");
                    if token.is_empty() || token.contains('<') {
                        pos += ch.len_utf8();
                        continue;
                    }
                    push_text(&mut spans, text.get(literal..pos).unwrap_or(""));
                    if token.eq_ignore_ascii_case("br") || token.eq_ignore_ascii_case("br/") {
                        spans.push(Span::Break);
                    } else {
                        spans.push(Span::Cue(token));
                    }
                    pos += ch.len_utf8() + close + 1;
                    literal = pos;
                }
                '%' => match slot_at(rest) {
                    Some((index, len)) => {
                        push_text(&mut spans, text.get(literal..pos).unwrap_or(""));
                        spans.push(Span::Slot(index));
                        pos += len;
                        literal = pos;
                    }
                    None => pos += ch.len_utf8(),
                },
                _ => pos += ch.len_utf8(),
            }
        }
        push_text(&mut spans, text.get(literal..).unwrap_or(""));
        Self { spans }
    }

    /// The spans, in line order.
    pub fn spans(&self) -> &[Span<'a>] {
        &self.spans
    }

    /// Whether the line carries no cue, break or slot at all.
    pub fn is_plain(&self) -> bool {
        self.spans.iter().all(|s| matches!(s, Span::Text(_)))
    }

    /// Whether the line carries at least one `<…>` token (a cue or a break).
    pub fn has_markup(&self) -> bool {
        self.spans
            .iter()
            .any(|s| matches!(s, Span::Cue(_) | Span::Break))
    }

    /// The expression cues, in order.
    pub fn cues(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.spans.iter().filter_map(|s| match s {
            Span::Cue(name) => Some(*name),
            _ => None,
        })
    }

    /// The substitution slot indices, in order.
    pub fn slots(&self) -> impl Iterator<Item = u32> + '_ {
        self.spans.iter().filter_map(|s| match s {
            Span::Slot(index) => Some(*index),
            _ => None,
        })
    }

    /// The literal text with every cue, break and slot removed (the words a voice would speak).
    pub fn literal(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            if let Span::Text(text) = span {
                out.push_str(text);
            }
        }
        out
    }
}

fn push_text<'a>(spans: &mut Vec<Span<'a>>, text: &'a str) {
    if !text.is_empty() {
        spans.push(Span::Text(text));
    }
}

/// A slot at the start of `rest`, which begins with `%`: `%N%` with 1 to 3 digits.
fn slot_at(rest: &str) -> Option<(u32, usize)> {
    let body = rest.strip_prefix('%')?;
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let number = body.get(..digits)?;
    let after = body.get(digits..)?;
    if !after.starts_with('%') {
        return None;
    }
    let index = number.parse::<u32>().ok()?;
    Some((index, 1 + digits + 1))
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

    fn spans(text: &str) -> Vec<Span<'_>> {
        Line::parse(text).spans().to_vec()
    }

    #[test]
    fn a_line_splits_into_text_cues_breaks_and_slots() {
        assert_eq!(
            spans("<point>Hi %1%<BR>there"),
            [
                Span::Cue("point"),
                Span::Text("Hi "),
                Span::Slot(1),
                Span::Break,
                Span::Text("there")
            ]
        );
        assert_eq!(spans("<yes>"), [Span::Cue("yes")]);
        assert_eq!(spans("%22%"), [Span::Slot(22)]);
        assert_eq!(
            spans("a<br/>b"),
            [Span::Text("a"), Span::Break, Span::Text("b")]
        );
    }

    #[test]
    fn markup_free_text_is_one_span() {
        let line = Line::parse("I am sorry, Einar.");
        assert!(line.is_plain() && !line.has_markup());
        assert_eq!(line.literal(), "I am sorry, Einar.");
        assert!(Line::parse("").spans().is_empty());
    }

    #[test]
    fn a_broken_token_stays_literal() {
        // No closing '>', a lone '%', an unterminated slot, an empty token and a non-slot percent.
        for text in ["a <point b", "100% done", "%1", "%a%", "<>", "%%"] {
            let line = Line::parse(text);
            assert_eq!(line.literal(), text, "{text}");
            assert!(!line.has_markup(), "{text}");
        }
        // A second '<' inside an unfinished token starts a token of its own; the outer '<' stays
        // literal text and no byte of the line is dropped.
        let line = Line::parse("a <po<int> b");
        assert_eq!(line.cues().collect::<Vec<_>>(), ["int"]);
        assert_eq!(line.literal(), "a <po b");
    }

    #[test]
    fn the_slot_index_is_kept_rather_than_substituted() {
        let line = Line::parse("Heals for %9% Health Points.");
        assert_eq!(line.slots().collect::<Vec<_>>(), [9]);
        assert_eq!(line.literal(), "Heals for  Health Points.");
        assert_eq!(line.cues().count(), 0);
    }
}
