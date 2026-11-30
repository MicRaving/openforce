// SPDX-License-Identifier: GPL-3.0-or-later
//! The lexer acceptance suite. Everything here runs without a corpus; the 10,523-script
//! corpus parse gate needs the Lua sources on disk and lives in its own target.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_lua::lex::{lex, Token};

/// The tokens of a source, lines dropped.
fn spell(src: &str) -> Vec<Token> {
    lex(src.as_bytes())
        .unwrap()
        .into_iter()
        .map(|t| t.token)
        .collect()
}

/// The tokens of a byte source, lines dropped.
fn spell_bytes(src: &[u8]) -> Vec<Token> {
    lex(src).unwrap().into_iter().map(|t| t.token).collect()
}

fn n(name: &str) -> Token {
    Token::Name(name.to_string())
}

fn b(bytes: &[u8]) -> Token {
    Token::Str(bytes.to_vec())
}

#[test]
fn keywords_are_not_names() {
    // Lua 4.0 has 19 keywords (there is no boolean type, so `true` and `false` are ordinary
    // names that the corpus defines itself as numbers).
    let kws = [
        "and", "break", "do", "else", "elseif", "end", "for", "function", "if", "in", "local",
        "nil", "not", "or", "repeat", "return", "then", "until", "while",
    ];
    assert_eq!(kws.len(), 19);
    for kw in kws {
        let toks = spell(kw);
        assert_eq!(toks.len(), 2, "{kw}");
        assert_ne!(toks[0], n(kw), "{kw} must not lex as a name");
    }
    // A name that merely starts with a keyword stays a name.
    assert_eq!(spell("android"), vec![n("android"), Token::Eof]);
    assert_eq!(spell("iffs"), vec![n("iffs"), Token::Eof]);
    // `true` and `false` are names, not keywords.
    assert_eq!(spell("false"), vec![n("false"), Token::Eof]);
    assert_eq!(spell("true"), vec![n("true"), Token::Eof]);
}

#[test]
fn comments_are_not_tokens() {
    assert_eq!(spell("-- nothing"), vec![Token::Eof]);
    assert_eq!(spell("a -- trailing"), vec![n("a"), Token::Eof]);
    // A long comment swallows the rest of the line after its closing bracket, so a token on
    // the same line is part of the comment (measured on the reference binary).
    assert_eq!(spell("--[[ long\ncomment -- ]] a"), vec![Token::Eof]);
    // On the next line the token survives.
    assert_eq!(
        spell("--[[ long\ncomment -- ]]\na"),
        vec![n("a"), Token::Eof]
    );
    assert_eq!(spell("--[==[ levelled ]==]\na"), vec![n("a"), Token::Eof]);
}

#[test]
fn the_string_forms() {
    assert_eq!(spell("'hi'"), vec![b(b"hi"), Token::Eof]);
    assert_eq!(spell("[[x]]"), vec![b(b"x"), Token::Eof]);
    // The first newline after a long-bracket opener is skipped.
    let src = vec![91, 91, 10, 104, 101, 108, 108, 111, 93, 93];
    assert_eq!(spell_bytes(&src), vec![b(b"hello"), Token::Eof]);
    // A long string spanning lines keeps its interior newlines as contents.
    let src = vec![91, 91, 97, 10, 98, 93, 93];
    assert_eq!(spell_bytes(&src), vec![b(&[97, 10, 98]), Token::Eof]);
    // A level-2 long string keeps inner single brackets.
    assert_eq!(spell("[==[a]]b]==]"), vec![b(b"a]]b"), Token::Eof]);
    // Dashes inside a long string are contents, not a comment.
    assert_eq!(spell("[[--]]"), vec![b(b"--"), Token::Eof]);
}

#[test]
fn decimal_escapes_resolve_to_bytes() {
    // Two three-digit escapes resolve to two characters (0x41 0x42).
    assert_eq!(spell("'\\65\\66'"), vec![b(b"AB"), Token::Eof]);
    // A doubled backslash is an escaped backslash, not an escape start.
    assert_eq!(spell(r"'\\65'"), vec![b(b"\\65"), Token::Eof]);
}

#[test]
fn strings_are_byte_strings() {
    // An embedded NUL survives, and the length is the byte length.
    assert_eq!(spell(r"'a\0b'"), vec![b(b"a\0b"), Token::Eof]);
}

#[test]
fn the_two_number_syntaxes() {
    let cases = [
        ("3", 3.0),
        ("3.0", 3.0),
        (".5", 0.5),
        ("3.", 3.0),
        ("3e2", 300.0),
        ("3E-2", 0.03),
        ("0x10", 16.0),
        ("0xff", 255.0),
        ("0x1p4", 16.0),
        ("0x.8", 0.5),
    ];
    for (src, want) in cases {
        let toks = spell(src);
        assert_eq!(toks.len(), 2, "{src}: {toks:?}");
        match toks[0] {
            Token::Number(v) => assert!((v - want).abs() < 1e-12, "{src}: {v}"),
            ref other => panic!("{src}: expected a number, got {other:?}"),
        }
    }
    // A number adjacent to a name splits into two tokens.
    assert_eq!(spell("3a").len(), 3);
}

#[test]
fn the_operator_set() {
    assert_eq!(spell(".."), vec![Token::Concat, Token::Eof]);
    assert_eq!(spell("..."), vec![Token::Ellipsis, Token::Eof]);
    // Maximal munch: three dots, then one.
    assert_eq!(spell("...."), vec![Token::Ellipsis, Token::Dot, Token::Eof]);
    assert_eq!(spell("~="), vec![Token::Ne, Token::Eof]);
    assert_eq!(spell("=="), vec![Token::EqEq, Token::Eof]);
    assert_eq!(spell("#"), vec![Token::Hash, Token::Eof]);
    // `%` is the upvalue sigil in 4.0, not an operator: it must lex so the parser can report
    // the reference's "`)' expected" for `7 % 3`.
    assert_eq!(spell("%"), vec![Token::Percent, Token::Eof]);
    assert_eq!(spell("a.b.c").len(), 6);
}

#[test]
fn errors_name_the_line_and_reason() {
    let e = lex(b"'unterminated").unwrap_err().to_string();
    assert!(e.contains("string") && e.contains("line"), "{e}");
    let e = lex("[[open".as_bytes()).unwrap_err().to_string();
    assert!(e.contains("long"), "{e}");
    let e = lex(b"price = 1 $").unwrap_err().to_string();
    assert!(e.contains("symbol"), "{e}");
}

#[test]
fn lines_are_counted_across_long_strings() {
    let toks = lex(b"[[a\nb\nc]] x").unwrap();
    let last = toks.last().cloned();
    assert_eq!(last.map(|t| t.line), Some(3));
}

#[test]
fn ten_thousand_mutations_never_panic() {
    let src = b"local t = {} for i = 1, 10 do t[i] = i * 2 end print(#t)";
    let mut state: u64 = 0x0123_4567_89AB_CDEF;
    let mut parsed = 0usize;
    let mut refused = 0usize;
    for _ in 0..10_000 {
        let mut v = src.to_vec();
        for _ in 0..(1 + (next(&mut state) % 4)) {
            let idx = (next(&mut state) as usize) % v.len();
            if let Some(byte) = v.get_mut(idx) {
                *byte ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if next(&mut state).is_multiple_of(8) {
            let cut = (next(&mut state) as usize) % v.len();
            v.truncate(cut);
        }
        match lex(&v) {
            Ok(t) => {
                parsed += 1;
                assert!(!t.is_empty());
                assert_eq!(t.last().map(|x| x.token.clone()), Some(Token::Eof));
                assert!(t.iter().all(|x| x.line >= 1));
            }
            Err(_) => refused += 1,
        }
    }
    assert!(parsed > 0 && refused > 0, "both paths must be exercised");
    println!("lexer fuzz: {parsed} parsed, {refused} refused, no panic");
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let s = *state;
    s.wrapping_mul(0x2545_F491_4F6C_DD1D)
}
