// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal base64 for opaque payload spans in the JSON dump (`RFC 4648`, padded).
//!
//! The alternative (hex) doubles size on a payload that can be megabytes (the scatter grid
//! is 1 MB). Decoding validates strictly: a bad character or bad padding is an error, never
//! a lossy best-effort.

use sf_core::error::{Error, ErrorKind, R};

fn alphabet() -> [u8; 64] {
    let mut a = [0u8; 64];
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (dst, src) in a.iter_mut().zip(table.iter()) {
        *dst = *src;
    }
    a
}

fn char_at(table: &[u8; 64], i: u32) -> char {
    match table.get(i as usize) {
        Some(c) => *c as char,
        None => '=',
    }
}

fn value_of(table: &[u8; 64], b: u8) -> Option<u32> {
    table.iter().position(|c| *c == b).map(|i| i as u32)
}

/// Encode bytes as standard padded base64.
pub fn encode(bytes: &[u8]) -> String {
    let table = alphabet();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < bytes.len() {
        let chunk = bytes.get(i..).unwrap_or(&[]);
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(char_at(&table, (n >> 18) & 0x3f));
        out.push(char_at(&table, (n >> 12) & 0x3f));
        if chunk.len() > 1 {
            out.push(char_at(&table, (n >> 6) & 0x3f));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char_at(&table, n & 0x3f));
        } else {
            out.push('=');
        }
        i = i.saturating_add(3);
        if chunk.len() < 3 {
            break;
        }
    }
    out
}

/// Decode standard padded base64. Rejects bad characters, bad length and bad padding.
pub fn decode(s: &str) -> R<Vec<u8>> {
    let table = alphabet();
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "base64 length {} is not a multiple of 4",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut i = 0;
    while i < bytes.len() {
        let group = bytes.get(i..i.saturating_add(4)).unwrap_or(&[]);
        let mut n: u32 = 0;
        for (k, b) in group.iter().enumerate() {
            let v = if *b == b'=' {
                if k < 2 {
                    return Err(Error::new(ErrorKind::Schema)
                        .context("base64 padding in the wrong position"));
                }
                0
            } else {
                value_of(&table, *b).ok_or_else(|| {
                    Error::new(ErrorKind::Schema)
                        .context(format!("base64 character 0x{b:02x} is not in the alphabet"))
                })?
            };
            n |= v << (18 - 6 * k);
        }
        let pad = group.iter().filter(|b| **b == b'=').count();
        if pad > 2 {
            return Err(
                Error::new(ErrorKind::Schema).context("base64: more than two padding characters")
            );
        }
        let be = n.to_be_bytes();
        match pad {
            0 => out.extend_from_slice(be.get(1..).unwrap_or(&[])),
            1 => out.extend_from_slice(be.get(1..3).unwrap_or(&[])),
            _ => out.extend_from_slice(be.get(1..2).unwrap_or(&[])),
        }
        i = i.saturating_add(4);
    }
    Ok(out)
}
