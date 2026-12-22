//! The numbered flag colors, and the IMAP keywords they travel as.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MessageFlags {
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub draft: bool,
    pub deleted: bool,
    /// Which of the numbered flags this message carries: 0 for a plain flag
    /// (or none at all), 1 through [`FLAG_COLORS`] for a colored one. Only
    /// meaningful while `flagged` is set; clearing the flag clears this too.
    pub color: u8,
}

/// Apple Mail spells a flag's color as a three-bit number over these
/// keywords, least significant first, on top of `\Flagged`. Value 0 is red
/// — which is what a plain flag already looks like there — so the numbered
/// flags start at 1 and the bits carry 1..=6.
pub(crate) const MAIL_FLAG_BITS: [&str; 3] = ["$MailFlagBit0", "$MailFlagBit1", "$MailFlagBit2"];

/// Thunderbird's labels, as a fallback for clients that do not speak the bit
/// encoding. Only the four whose default color matches one of ours are used:
/// `$label1` is Thunderbird's red, and red is the plain flag here, so it is
/// deliberately left alone.
pub(crate) const LABELS: [(u8, &str); 4] =
    [(1, "$label2"), (3, "$label3"), (4, "$label4"), (5, "$label5")];

/// Flags 7 through 9 have no color in either vocabulary. They travel as a
/// keyword of our own so they survive between inboxctl instances; every
/// other client sees the plain flag underneath.
pub(crate) const PRIVATE: [(u8, &str); 3] = [(7, "$icflag7"), (8, "$icflag8"), (9, "$icflag9")];

/// Every keyword the numbered flags claim, so a write can state the whole
/// target and leave nothing of the previous color behind.
pub fn flag_color_keywords() -> impl Iterator<Item = &'static str> {
    MAIL_FLAG_BITS
        .into_iter()
        .chain(LABELS.map(|(_, name)| name))
        .chain(PRIVATE.map(|(_, name)| name))
}

/// The keywords a message carrying `color` should have. Anything else in
/// [`flag_color_keywords`] is to be removed from it.
pub fn keywords_for_flag_color(color: u8) -> Vec<&'static str> {
    let mut out = Vec::new();
    if (1..=6).contains(&color) {
        for (bit, name) in MAIL_FLAG_BITS.iter().enumerate() {
            if color & (1 << bit) != 0 {
                out.push(*name);
            }
        }
    }
    out.extend(LABELS.iter().filter(|(n, _)| *n == color).map(|(_, name)| *name));
    out.extend(PRIVATE.iter().filter(|(n, _)| *n == color).map(|(_, name)| *name));
    out
}

/// Reads a color back out of a message's keywords.
///
/// The bit encoding wins outright: it is the finer vocabulary and the one we
/// always write. A value of 0 means a plain flag whatever else is present,
/// and 7 is a combination no client defines, so it reads as plain too. Only
/// when no bit keyword is set at all do the private keywords and then the
/// labels get a say — that is a message some other client flagged.
pub fn flag_color_from_keywords<'a>(keywords: impl Iterator<Item = &'a str>) -> u8 {
    let mut bits = 0u8;
    let mut fallback = 0u8;
    for keyword in keywords {
        if let Some(bit) = MAIL_FLAG_BITS.iter().position(|name| keyword.eq_ignore_ascii_case(name))
        {
            bits |= 1 << bit;
            continue;
        }
        if let Some((color, _)) =
            PRIVATE.iter().find(|(_, name)| keyword.eq_ignore_ascii_case(name))
        {
            fallback = *color;
            continue;
        }
        if fallback == 0
            && let Some((color, _)) =
                LABELS.iter().find(|(_, name)| keyword.eq_ignore_ascii_case(name))
        {
            fallback = *color;
        }
    }
    match bits {
        0 => fallback,
        1..=6 => bits,
        // All three bits is a combination no client defines; the plain flag
        // underneath is all it reliably means.
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::flags::FLAG_COLORS;

    fn color_of(keywords: &[&str]) -> u8 {
        flag_color_from_keywords(keywords.iter().copied())
    }

    #[test]
    fn every_numbered_flag_writes_keywords_that_read_back_as_itself() {
        for color in 1..=FLAG_COLORS {
            let written = keywords_for_flag_color(color);
            assert_eq!(color_of(&written), color, "flag {color} wrote {written:?}");
        }
    }

    #[test]
    fn a_plain_flag_claims_no_keyword_of_its_own() {
        assert!(keywords_for_flag_color(0).is_empty());
        assert_eq!(color_of(&[]), 0);
        // Apple Mail's red is the bit value 0: no bit keyword at all.
        assert_eq!(color_of(&["$Forwarded"]), 0);
    }

    #[test]
    fn the_bits_win_over_a_label_that_disagrees() {
        // Blue by the bits, green by the label: another client recolored it
        // and only the finer vocabulary is believed.
        assert_eq!(color_of(&["$MailFlagBit2", "$label3"]), 4);
    }

    #[test]
    fn a_label_speaks_only_when_no_bit_keyword_is_set() {
        assert_eq!(color_of(&["$label4"]), 4);
        // Thunderbird's red has no number here; it is a plain flag.
        assert_eq!(color_of(&["$label1"]), 0);
    }

    #[test]
    fn the_three_beyond_the_bit_encoding_travel_as_our_own_keyword() {
        assert_eq!(color_of(&["$icflag8"]), 8);
        // And a client that set bits as well is still believed first.
        assert_eq!(color_of(&["$icflag8", "$MailFlagBit1"]), 2);
    }

    #[test]
    fn the_bit_combination_no_client_defines_reads_as_a_plain_flag() {
        assert_eq!(color_of(&["$MailFlagBit0", "$MailFlagBit1", "$MailFlagBit2"]), 0);
    }

    #[test]
    fn keywords_are_matched_however_the_server_cases_them() {
        assert_eq!(color_of(&["$mailflagbit1"]), 2);
    }

    #[test]
    fn the_claimed_keywords_cover_everything_any_flag_writes() {
        let claimed: Vec<&str> = flag_color_keywords().collect();
        for color in 1..=FLAG_COLORS {
            for keyword in keywords_for_flag_color(color) {
                assert!(claimed.contains(&keyword), "{keyword} is written but never cleared");
            }
        }
    }
}
