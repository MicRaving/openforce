//! Numbers in groups of three (UI-01-290, 0x008F7ED0).
//!
//! The original groups the digits of the purse's three coin counts, on the inventory page and on
//! the merchant's page, and of no other number the player sees. It takes the sign from the locale
//! of the machine; here it is the sign of the game's text language.

/// The sign between groups of three digits in `language` (the Windows locale's
/// `mon_thousands_sep` for that language). The space of French, Russian and Polish is a plain one:
/// the game's fonts have no glyph for the no-break space.
fn group_sign(language: u8) -> char {
    match sf_data::language::language(language).map(|l| l.tag) {
        Some("eng") => ',',
        Some("fra" | "rus" | "pol") => ' ',
        _ => '.',
    }
}

/// `value` with its digits in groups of three, in `language`'s sign.
///
/// The original cuts a group off only while the rest is **above** 1000, so exactly 1000 keeps its
/// four digits, alone and as the leading group.
fn grouped_in(value: u32, language: u8) -> String {
    let sign = group_sign(language);
    let mut rest = value;
    let mut tail = String::new();
    while rest > 1000 {
        tail = format!("{sign}{:03}{tail}", rest % 1000);
        rest /= 1000;
    }
    format!("{rest}{tail}")
}

/// `value` with its digits in groups of three, in the text language now in force.
pub fn grouped(value: u32) -> String {
    grouped_in(value, sf_data::language::text_language())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(tag: &str) -> u8 {
        sf_data::language::language_of_tag(tag).map_or(u8::MAX, |l| l.index)
    }

    #[test]
    fn digits_stand_in_groups_of_three_with_the_languages_sign() {
        assert_eq!(grouped_in(0, tag("ger")), "0");
        assert_eq!(grouped_in(999, tag("ger")), "999");
        assert_eq!(grouped_in(12_345, tag("ger")), "12.345");
        assert_eq!(grouped_in(12_345, tag("eng")), "12,345");
        assert_eq!(grouped_in(12_045, tag("fra")), "12 045");
        assert_eq!(grouped_in(4_294_967_295, tag("eng")), "4,294,967,295");
    }

    /// The original's own loop condition (`1000 < value`).
    #[test]
    fn a_thousand_itself_is_not_cut() {
        assert_eq!(grouped_in(1000, tag("eng")), "1000");
        assert_eq!(grouped_in(1001, tag("eng")), "1,001");
        assert_eq!(grouped_in(1_000_000, tag("eng")), "1000,000");
    }
}
