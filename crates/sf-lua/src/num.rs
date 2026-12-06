// SPDX-License-Identifier: GPL-3.0-or-later
//! Numbers: the two conversions a Lua 4.0 runtime owns exactly.
//!
//! The reference stores numbers as C `double` and converts them with
//! `NUMBER_FMT "%.16g"` (`src/llimits.h` of the pinned `lua-4.0.tar.gz`) and parses them
//! with `strtod` (`luaO_str2d`, which additionally trims surrounding whitespace and
//! rejects trailing garbage). Both are reproduced here so that `tostring`, `..`, and
//! string-number coercion produce byte-identical results to the reference.

/// Format a number the way Lua 4.0's `tostring` does: C `printf("%.16g")`.
///
/// Rust's formatter cannot express `%g`, so the digits are produced once in scientific
/// form and re-assembled per C's rule: scientific notation only when the base-10
/// exponent is `< -4` or `>= precision`, trailing zeros dropped, exponent always signed
/// and zero-padded to two digits.
pub fn format_number(x: f64) -> String {
    format_number_prec(x, 16)
}

/// [`format_number`] with C's `%g` precision: 16 significant digits for the 4.0 spelling,
/// 14 for Lua 5.0's `LUAI_NUMFMT "%.14g"` (`luaconf.h` of the 5.0 reference).
pub fn format_number_prec(x: f64, precision: usize) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.to_string();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let mag = x.abs();
    if mag == 0.0 {
        return format!("{sign}0");
    }
    let prec = precision.max(1);
    // A whole number below 10^(precision-1) has at most that many digits, all significant:
    // "%.*g" prints them and nothing else (the fixed branch below trims its fraction of
    // zeros away). The scripts' `"name"..id` concatenations meet this on every call
    // (perf-r68), and 5.0's 14 digits make the bare-integer spelling run to 1e13.
    if prec <= 17 && mag < 10f64.powi(prec as i32 - 1) && mag.fract() == 0.0 {
        return format!("{sign}{}", mag as u64);
    }
    format_digits_at(sign, mag, prec)
}

/// `%.*g` of a finite, non-zero magnitude, behind `sign`.
fn format_digits_at(sign: &str, mag: f64, prec: usize) -> String {
    // `prec` significant digits, like "%.16g".
    let sci = format!("{mag:.*e}", prec.saturating_sub(1));
    let mut parts = sci.splitn(2, 'e');
    let mantissa = match parts.next() {
        Some(m) => m,
        None => return sci,
    };
    let exp: i32 = match parts.next().and_then(|e| e.parse().ok()) {
        Some(e) => e,
        None => return sci,
    };
    let top = i32::try_from(prec).unwrap_or(i32::MAX) - 1;
    if exp < -4 || exp > top {
        let trimmed = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!(
            "{sign}{trimmed}e{}{:02}",
            if exp < 0 { '-' } else { '+' },
            exp.unsigned_abs()
        );
    }
    // Fixed notation with the significant digits that fit. Only a *fractional* trailing
    // zero may be trimmed: in 1000000000000000 every zero is a significant digit.
    let decimals = (top - exp).max(0) as usize;
    let fixed = format!("{mag:.decimals$}");
    let trimmed = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        fixed.as_str()
    };
    format!("{sign}{trimmed}")
}

/// C `strtod` as the engine's CRT reads it: an optional sign, digits with an optional
/// fraction, an optional exponent — **and** a hexadecimal `0x` form, because the reference
/// answers 16 for `tonumber("0x10")` and reproducing that is what makes our coercion
/// identical to the original's.
///
/// Returns the value and the number of bytes the longest valid prefix consumed.
pub fn parse_double_prefix(bytes: &[u8]) -> Option<(f64, usize)> {
    if bytes.len() >= 3 && bytes.first() == Some(&b'0') {
        if let Some(mark) = bytes.get(1).copied() {
            if mark == b'x' || mark == b'X' {
                return parse_hex_prefix(bytes);
            }
        }
    }
    let mut p = 0usize;
    if bytes.get(p) == Some(&b'+') || bytes.get(p) == Some(&b'-') {
        p += 1;
    }
    let int_start = p;
    while matches!(bytes.get(p), Some(c) if c.is_ascii_digit()) {
        p += 1;
    }
    let int_digits = p - int_start;
    let mut end = if int_digits > 0 { Some(p) } else { None };
    if bytes.get(p) == Some(&b'.') {
        let frac_start = p + 1;
        let mut q = frac_start;
        while matches!(bytes.get(q), Some(c) if c.is_ascii_digit()) {
            q += 1;
        }
        if q > frac_start {
            end = Some(q); // ".5" or "1.25"
        } else if int_digits > 0 {
            end = Some(p + 1); // "1." is a valid C double
        }
        p = q;
    }
    end?;
    if matches!(bytes.get(p), Some(b'e') | Some(b'E')) {
        let mut q = p + 1;
        if bytes.get(q) == Some(&b'+') || bytes.get(q) == Some(&b'-') {
            q += 1;
        }
        let exp_start = q;
        while matches!(bytes.get(q), Some(c) if c.is_ascii_digit()) {
            q += 1;
        }
        if q > exp_start {
            end = Some(q);
        }
    }
    let end = end?;
    let text = std::str::from_utf8(bytes.get(..end)?).ok()?;
    let value: f64 = text.parse().ok()?;
    Some((value, end))
}

/// Parse a hexadecimal float prefix: the value and the bytes consumed. `0x1F`,
/// `0X.8p1` — the fraction and the `p` (binary) exponent are both optional.
fn parse_hex_prefix(bytes: &[u8]) -> Option<(f64, usize)> {
    let mut i = 2usize;
    let mut digits: Vec<u8> = Vec::new();
    while let Some(b) = bytes.get(i).copied() {
        if b.is_ascii_hexdigit() {
            digits.push(b);
            i += 1;
        } else {
            break;
        }
    }
    let mut frac_digits: Vec<u8> = Vec::new();
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while let Some(b) = bytes.get(i).copied() {
            if b.is_ascii_hexdigit() {
                frac_digits.push(b);
                i += 1;
            } else {
                break;
            }
        }
    }
    if digits.is_empty() && frac_digits.is_empty() {
        return None;
    }
    let mut value = 0f64;
    for d in &digits {
        value = value * 16.0 + f64::from(hex_val(*d));
    }
    let mut scale = 1f64;
    for d in &frac_digits {
        scale /= 16.0;
        value += f64::from(hex_val(*d)) * scale;
    }
    // A binary exponent `pN` means 2**N.
    if matches!(bytes.get(i), Some(b'p') | Some(b'P')) {
        let mut j = i + 1;
        let neg = matches!(bytes.get(j), Some(b'-'));
        if neg || matches!(bytes.get(j), Some(b'+')) {
            j += 1;
        }
        let exp_start = j;
        while matches!(bytes.get(j), Some(c) if c.is_ascii_digit()) {
            j += 1;
        }
        if j > exp_start {
            if let Ok(text) = std::str::from_utf8(bytes.get(exp_start..j)?) {
                if let Ok(exp) = text.parse::<i32>() {
                    value *= 2f64.powi(if neg { -exp } else { exp });
                    i = j;
                }
            }
        }
    }
    Some((value, i))
}

/// The value of one hex digit.
fn hex_val(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => u32::from(b - b'0'),
        b'a'..=b'f' => u32::from(b - b'a') + 10,
        b'A'..=b'F' => u32::from(b - b'A') + 10,
        _ => 0,
    }
}

/// Lua 4.0's `luaO_str2d`: parse a double, allowing leading and trailing whitespace and
/// nothing else after the number.
pub fn string_to_number(bytes: &[u8]) -> Option<f64> {
    let mut start = 0usize;
    while matches!(bytes.get(start), Some(c) if c.is_ascii_whitespace()) {
        start += 1;
    }
    let (value, used) = parse_double_prefix(bytes.get(start..)?)?;
    let rest = bytes.get((start + used)..)?;
    if rest.iter().any(|c| !c.is_ascii_whitespace()) {
        return None; // invalid trailing characters
    }
    Some(value)
}

/// Truncate a number to an integer the way the C cast in `luaL_check_int` does:
/// toward zero, and undefined for out-of-range values (we saturate instead of wrapping).
pub fn to_integer(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    if x >= i64::MAX as f64 {
        return i64::MAX;
    }
    if x <= i64::MIN as f64 {
        return i64::MIN;
    }
    x.trunc() as i64
}

/// The 5.5 float→integer conversion (§3.4.3): a float becomes an integer only when the
/// value is exactly representable as one — `3.0` converts, `3.5` and `2^70` do not.
pub fn float_to_integer(x: f64) -> Option<i64> {
    if x == x.trunc() && x.is_finite() && x >= i64::MIN as f64 && x <= i64::MAX as f64 {
        Some(x as i64)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{format_digits_at, format_number, parse_double_prefix, string_to_number};

    #[test]
    fn whole_numbers_print_as_the_general_percent_g_path_prints_them() {
        let mut probes: Vec<f64> = (1..=100_000).map(f64::from).collect();
        let mut x = 1.0f64;
        while x < 1e15 {
            probes.extend([x - 1.0, x, x + 1.0, x * 7.0 - 3.0]);
            x *= 10.0;
        }
        probes.extend([
            999_999_999_999_999.0,
            123_456_789_012_345.0,
            4_294_967_296.0,
        ]);
        for p in probes.into_iter().filter(|p| *p >= 1.0 && *p < 1e15) {
            assert_eq!(format_number(p), format_digits_at("", p, 16), "{p}");
            assert_eq!(format_number(-p), format_digits_at("-", p, 16), "-{p}");
        }
    }

    #[test]
    fn percent_g_formatting_matches_c() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(-0.0), "-0");
        assert_eq!(format_number(1.0), "1");
        assert_eq!(format_number(1.5), "1.5");
        assert_eq!(format_number(1.0 / 3.0), "0.3333333333333333");
        assert_eq!(format_number(2.0 / 3.0), "0.6666666666666666");
        assert_eq!(format_number(1e15), "1000000000000000");
        assert_eq!(format_number(1e16), "1e+16");
        assert_eq!(format_number(1e-4), "0.0001");
        assert_eq!(format_number(1e-5), "1e-05");
        assert_eq!(format_number(123456789.0), "123456789");
        assert_eq!(format_number(1e300), "1e+300");
        assert_eq!(format_number(f64::INFINITY), "inf");
        assert_eq!(format_number(f64::NAN), "nan");
        // The f64 nearest pi prints as its 16 significant digits (%.16g).
        assert_eq!(format_number(std::f64::consts::PI), "3.141592653589793");
        // %.16g of 0.1+0.2 shows sixteen significant digits (3.000000000000000e-01); the
        // residue is the seventeenth digit and is trimmed, so C prints "0.3" too.
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(-1000.0), "-1000");
    }

    #[test]
    fn strtod_prefix_grammar() {
        assert_eq!(parse_double_prefix(b"12"), Some((12.0, 2)));
        assert_eq!(parse_double_prefix(b"12abc"), Some((12.0, 2)));
        assert_eq!(parse_double_prefix(b"1e"), Some((1.0, 1)));
        assert_eq!(parse_double_prefix(b"1e5"), Some((100000.0, 3)));
        assert_eq!(parse_double_prefix(b"-1.5e-2"), Some((-0.015, 7)));
        assert_eq!(parse_double_prefix(b".5"), Some((0.5, 2)));
        assert_eq!(parse_double_prefix(b"1."), Some((1.0, 2)));
        assert_eq!(parse_double_prefix(b".e3"), None);
        assert_eq!(parse_double_prefix(b"inf"), None);
        assert_eq!(parse_double_prefix(b""), None);
        assert_eq!(parse_double_prefix(b"-+1"), None);
    }

    /// Hexadecimal literals, measured on the reference: `tonumber("0x10")` answers 16.
    #[test]
    fn hex_literals_match_the_reference() {
        assert_eq!(parse_double_prefix(b"0x10"), Some((16.0, 4)));
        assert_eq!(parse_double_prefix(b"0xff"), Some((255.0, 4)));
        assert_eq!(parse_double_prefix(b"0x.8"), Some((0.5, 4)));
        assert_eq!(parse_double_prefix(b"0x1p4"), Some((16.0, 5)));
        assert_eq!(string_to_number(b" 0x10 "), Some(16.0));
        assert_eq!(string_to_number(b"0xzz"), None);
        assert_eq!(string_to_number(b"0x"), None);
    }

    #[test]
    fn str2d_trims_whitespace_and_rejects_trailing() {
        assert_eq!(string_to_number(b"  10  "), Some(10.0));
        assert_eq!(string_to_number(b"10\t"), Some(10.0));
        assert_eq!(string_to_number(b"10x"), None);
        assert_eq!(string_to_number(b""), None);
        assert_eq!(string_to_number(b"  "), None);
        assert_eq!(string_to_number(b"3.25"), Some(3.25));
        assert_eq!(string_to_number(b"1e3x"), None);
    }

    #[test]
    fn to_integer_truncates_toward_zero() {
        assert_eq!(super::to_integer(3.9), 3);
        assert_eq!(super::to_integer(-3.9), -3);
        assert_eq!(super::to_integer(3.0), 3);
    }
}
