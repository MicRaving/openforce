// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua 4.0's pattern matching: the engine in `strfind` and `gsub`.
//!
//! The grammar is the pinned manual's section 5.4, which is *not* Perl: `%` is the escape and
//! class marker (no `\d`), a class outside a set is a single character (`%a` is one letter,
//! not one-or-more), quantifiers are `+` `*` `-` `?` after a class, set or literal, captures
//! are bare parentheses, `()` is the *position* capture, `^` anchors the start, and `%bxy`
//! matches a balanced pair.
//!
//! The matcher returns the offset just past the whole match, so `strfind`'s end result and
//! `gsub`'s copy are exact rather than re-derived from the pattern.

/// One compiled item of a pattern.
#[derive(Clone, Debug)]
pub enum Pat {
    /// A character class, either a class code or a set.
    Class(Class),
    /// A literal byte.
    Lit(u8),
    /// `^` — matches only at the subject's start.
    AnchorStart,
    /// `$` — matches only at the subject's end.
    AnchorEnd,
    /// A quantified class.
    Quant(Class, Quant),
    /// A quantified literal byte.
    QuantLit(u8, Quant),
    /// `(` — start a capture.
    OpenCapture,
    /// `)` — close a capture.
    CloseCapture,
    /// `%bxy` — match a balanced pair.
    Balance(u8, u8),
}

/// What a single pattern item matches.
#[derive(Clone, Debug)]
pub enum Class {
    /// A class code: `a` letters, `d` digits, `s` space, `w` alnum, `l` lower, `u` upper,
    /// `p` punctuation, `c` control, `x` hex digit, `.` anything.
    Code(char),
    /// An explicit `[...]` set, possibly negated.
    Set(Vec<u8>, bool),
}

/// A quantifier suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quant {
    /// `+` — one or more, greedy.
    Plus,
    /// `*` — zero or more, greedy.
    Star,
    /// `-` — zero or more, lazy.
    Minus,
    /// `?` — zero or one.
    Quest,
}

/// Compile a Lua 4.0 pattern, refusing what the reference refuses.
pub fn compile(p: &[u8]) -> Result<Vec<Pat>, String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut captures = 0usize;
    while i < p.len() {
        let b = p.get(i).copied().unwrap_or(b'%');
        match b {
            // A class escape: `%a`, `%d`, ... or `%bxy` for a balanced pair.
            b'%' => {
                let n = p.get(i + 1).copied().unwrap_or(b'%');
                if n == b'b' {
                    let x = p.get(i + 2).copied().unwrap_or(0);
                    let y = p.get(i + 3).copied().unwrap_or(0);
                    if x == 0 || y == 0 {
                        return Err("malformed pattern (missing arguments to `%b')".to_string());
                    }
                    out.push(Pat::Balance(x, y));
                    i += 4;
                    continue;
                }
                let cls = class_for(n)
                    .ok_or_else(|| "malformed pattern (invalid `%' escape)".to_string())?;
                // Step past both bytes of the escape so the quantifier lookup sees what
                // follows the class, not the class's own letter.
                i += 2;
                push_quant(&mut out, p, &mut i, cls);
                continue;
            }
            b'[' => {
                let (members, negate, end) = parse_set(p, i)?;
                let cls = Class::Set(members, negate);
                i = end + 1;
                push_quant(&mut out, p, &mut i, cls);
                continue;
            }
            b'^' => {
                // An anchor only at the pattern's start; anywhere else an ordinary byte.
                if i == 0 {
                    out.push(Pat::AnchorStart);
                    i += 1;
                } else {
                    push_quant_lit(&mut out, p, &mut i, b);
                }
                continue;
            }
            b'(' => {
                if p.get(i + 1) == Some(&b')') {
                    // A position capture: it records where the match got to.
                    out.push(Pat::OpenCapture);
                    out.push(Pat::CloseCapture);
                    i += 2;
                    continue;
                }
                out.push(Pat::OpenCapture);
                captures += 1;
                i += 1;
                continue;
            }
            b')' => {
                out.push(Pat::CloseCapture);
                i += 1;
                continue;
            }
            b'$' => {
                // An anchor only as the pattern's last byte; anywhere else an ordinary byte.
                if i + 1 == p.len() {
                    out.push(Pat::AnchorEnd);
                    i += 1;
                } else {
                    push_quant_lit(&mut out, p, &mut i, b);
                }
                continue;
            }
            b'.' => {
                i += 1;
                push_quant(&mut out, p, &mut i, Class::Code('.'));
                continue;
            }
            // Any other byte is a literal, not a class: `l` matches only the byte `l`,
            // while "any lowercase letter" is spelled `%l`.
            _ => {
                push_quant_lit(&mut out, p, &mut i, b);
                continue;
            }
        }
    }
    if captures > 32 {
        return Err("too many captures".to_string());
    }
    Ok(out)
}

/// Handle a class followed by an optional quantifier, advancing `i` past both.
fn push_quant(out: &mut Vec<Pat>, _p: &[u8], i: &mut usize, cls: Class) {
    let next = _p.get(*i).copied().unwrap_or(0);
    if let Some(q) = quant_of(next) {
        out.push(Pat::Quant(cls, q));
        *i += 1;
        return;
    }
    out.push(Pat::Class(cls));
}

/// Handle a literal byte followed by an optional quantifier, advancing `i` past both.
fn push_quant_lit(out: &mut Vec<Pat>, p: &[u8], i: &mut usize, lit: u8) {
    let next = p.get(*i + 1).copied().unwrap_or(0);
    if let Some(q) = quant_of(next) {
        out.push(Pat::QuantLit(lit, q));
        *i += 2;
        return;
    }
    out.push(Pat::Lit(lit));
    *i += 1;
}

fn quant_of(b: u8) -> Option<Quant> {
    Some(match b {
        b'+' => Quant::Plus,
        b'*' => Quant::Star,
        b'-' => Quant::Minus,
        b'?' => Quant::Quest,
        _ => return None,
    })
}

/// A `%x` class, or an escaped literal byte for anything that is not a class code.
fn class_for(b: u8) -> Option<Class> {
    Some(match b {
        b'a' => Class::Code('a'),
        b'd' => Class::Code('d'),
        b's' => Class::Code('s'),
        b'w' => Class::Code('w'),
        b'l' => Class::Code('l'),
        b'u' => Class::Code('u'),
        b'p' => Class::Code('p'),
        b'c' => Class::Code('c'),
        b'x' => Class::Code('x'),
        other => Class::Set(vec![other], false),
    })
}

/// Does this class match one byte?
fn class_matches(cls: &Class, b: u8) -> bool {
    match cls {
        Class::Code(c) => match c {
            'a' => b.is_ascii_alphabetic(),
            'd' => b.is_ascii_digit(),
            's' => b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' || b == 0x0b || b == 0x0c,
            'w' => b.is_ascii_alphanumeric(),
            'l' => b.is_ascii_lowercase(),
            'u' => b.is_ascii_uppercase(),
            'p' => b.is_ascii_punctuation(),
            'c' => b.is_ascii_control(),
            'x' => b.is_ascii_hexdigit(),
            '.' => true,
            _ => false,
        },
        Class::Set(set, negated) => set.contains(&b) ^ negated,
    }
}

/// Parse a `[...]` set, returning its members, the negation flag, and the closing bracket.
fn parse_set(p: &[u8], start: usize) -> Result<(Vec<u8>, bool, usize), String> {
    let mut i = start + 1;
    let mut negate = false;
    if p.get(i) == Some(&b'^') {
        negate = true;
        i += 1;
    }
    let mut members: Vec<u8> = Vec::new();
    // A `]` as the first character is a literal member.
    if p.get(i) == Some(&b']') {
        members.push(b']');
        i += 1;
    }
    while i < p.len() {
        let b = p.get(i).copied().unwrap_or(0);
        if b == b']' {
            return Ok((members, negate, i));
        }
        if b == b'%' {
            let n = p.get(i + 1).copied().unwrap_or(b'%');
            if let Some(cls) = class_for(n) {
                for c in 0u8..=255 {
                    if class_matches(&cls, c) {
                        members.push(c);
                    }
                }
                i += 2;
                continue;
            }
            members.push(n);
            i += 2;
            continue;
        }
        // A range `a-z`.
        if p.get(i + 1) == Some(&b'-') && p.get(i + 2).is_some() && p.get(i + 2) != Some(&b']') {
            let lo = b;
            let hi = p.get(i + 2).copied().unwrap_or(0);
            for c in lo..=hi {
                members.push(c);
            }
            i += 3;
            continue;
        }
        members.push(b);
        i += 1;
    }
    Err("malformed pattern (missing `]')".to_string())
}

// --------------------------------------------------------------------- matching

/// The capture state threaded through the matcher: captures started but not closed, and
/// the ranges already completed.
struct Caps<'a> {
    open: &'a mut Vec<usize>,
    done: &'a mut Vec<(usize, usize)>,
}

/// Try to match the compiled pattern at `at` in `s`. On success, fills `caps` with the
/// capture ranges; the bool says whether anything matched.
pub fn match_here(prog: &[Pat], s: &[u8], at: usize, caps: &mut Vec<(usize, usize)>) -> bool {
    let mut open = Vec::new();
    let mut cs = Caps {
        open: &mut open,
        done: caps,
    };
    match_here_at(prog, 0, s, at, &mut cs).is_some()
}

/// The recursive matcher. `cs` carries the capture state; the result is `Some(end)` on
/// success.
fn match_here_at(prog: &[Pat], pat_at: usize, s: &[u8], at: usize, cs: &mut Caps) -> Option<usize> {
    let Some(pat) = prog.get(pat_at) else {
        // No pattern left: the match succeeds and ends where the scan got to.
        return Some(at);
    };
    match pat {
        Pat::AnchorStart => {
            if at != 0 {
                return None;
            }
            match_here_at(prog, pat_at + 1, s, at, cs)
        }
        Pat::AnchorEnd => {
            if at != s.len() {
                return None;
            }
            match_here_at(prog, pat_at + 1, s, at, cs)
        }
        Pat::Lit(c) => {
            if s.get(at) == Some(c) {
                match_here_at(prog, pat_at + 1, s, at + 1, cs)
            } else {
                None
            }
        }
        Pat::Class(cls) => match s.get(at) {
            Some(b) if class_matches(cls, *b) => match_here_at(prog, pat_at + 1, s, at + 1, cs),
            _ => None,
        },
        Pat::Quant(cls, q) => {
            let pred = |b: u8| class_matches(cls, b);
            match_run(prog, pat_at, s, at, run_len(s, at, &pred), *q, cs)
        }
        Pat::QuantLit(c, q) => {
            let pred = |b: u8| b == *c;
            match_run(prog, pat_at, s, at, run_len(s, at, &pred), *q, cs)
        }
        Pat::OpenCapture => {
            cs.open.push(at);
            if let Some(end) = match_here_at(prog, pat_at + 1, s, at, cs) {
                return Some(end);
            }
            cs.open.pop();
            None
        }
        Pat::CloseCapture => {
            let start = cs.open.pop()?;
            cs.done.push((start, at));
            let end = match_here_at(prog, pat_at + 1, s, at, cs);
            if end.is_some() {
                return end;
            }
            cs.done.pop();
            cs.open.push(start);
            None
        }
        Pat::Balance(x, y) => {
            if s.get(at) != Some(x) {
                return None;
            }
            let mut depth = 1i32;
            let mut i = at + 1;
            while i < s.len() {
                let b = s.get(i).copied().unwrap_or(0);
                if b == *x {
                    depth += 1;
                } else if b == *y {
                    depth -= 1;
                    if depth == 0 {
                        return match_here_at(prog, pat_at + 1, s, i + 1, cs);
                    }
                }
                i += 1;
            }
            None
        }
    }
}

/// The length of the byte run from `at` that `pred` accepts.
fn run_len(s: &[u8], at: usize, pred: &dyn Fn(u8) -> bool) -> usize {
    let mut run = 0usize;
    while s.get(at + run).copied().is_some_and(pred) {
        run += 1;
    }
    run
}

/// Shared body for both quantified items. Greedy quantifiers give back one byte at a
/// time from the longest run; the lazy `-` extends the shortest run.
fn match_run(
    prog: &[Pat],
    pat_at: usize,
    s: &[u8],
    at: usize,
    run: usize,
    q: Quant,
    cs: &mut Caps,
) -> Option<usize> {
    let min = match q {
        Quant::Plus => 1,
        _ => 0,
    };
    if run < min {
        return None;
    }
    let max = match q {
        Quant::Quest => run.min(1),
        _ => run,
    };
    let first = if q == Quant::Minus { min } else { max };
    let last = if q == Quant::Minus { max } else { min };
    let mut take = first;
    loop {
        let snap_done = cs.done.len();
        let snap_open = cs.open.len();
        if let Some(end) = match_here_at(prog, pat_at + 1, s, at + take, cs) {
            return Some(end);
        }
        cs.done.truncate(snap_done);
        cs.open.truncate(snap_open);
        if take == last {
            return None;
        }
        if q == Quant::Minus {
            take += 1;
        } else {
            take -= 1;
        }
    }
}

/// Does this pattern start with an anchor, which only matches at position 0?
pub fn anchored(prog: &[Pat]) -> bool {
    matches!(prog.first(), Some(Pat::AnchorStart))
}

/// Match at `at` and return the end offset, or None.
pub fn match_at(
    prog: &[Pat],
    s: &[u8],
    at: usize,
    caps: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    let mut open = Vec::new();
    let mut cs = Caps {
        open: &mut open,
        done: caps,
    };
    match_here_at(prog, 0, s, at, &mut cs)
}
