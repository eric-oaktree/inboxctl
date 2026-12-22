//! The color vocabulary shared by every rules file: `#rrggbb`, `#rgb` or a name
//! from a small palette.
//!
//! The names are the theme's to define — `red` on a purple field is not the
//! `red` that reads on a near-black one — so the active theme pushes its
//! own eleven through [`set_palette`] and every later `parse_color` answers
//! with them. A rules file already parsed keeps the colors it resolved to,
//! which is why the GUI re-reads its rule files when the theme changes.

use std::sync::RwLock;

/// An sRGB color; the GUI converts to its own color type.
pub type Rgb = (u8, u8, u8);

/// The named colors a rules file can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub orange: Rgb,
    pub blue: Rgb,
    /// `purple` and `magenta` are one name.
    pub purple: Rgb,
    pub cyan: Rgb,
    pub pink: Rgb,
    pub white: Rgb,
    pub black: Rgb,
    /// `gray` and `grey` are one name.
    pub gray: Rgb,
}

/// What the names mean until a theme says otherwise.
pub const DEFAULT_PALETTE: Palette = Palette {
    red: (0xe0, 0x6c, 0x75),
    green: (0x98, 0xc3, 0x79),
    yellow: (0xe5, 0xc0, 0x7b),
    orange: (0xd1, 0x9a, 0x66),
    blue: (0x61, 0xaf, 0xef),
    purple: (0xc6, 0x78, 0xdd),
    cyan: (0x56, 0xb6, 0xc2),
    pink: (0xe0, 0x6c, 0x9f),
    white: (0xff, 0xff, 0xff),
    black: (0x00, 0x00, 0x00),
    gray: (0x7d, 0x86, 0x96),
};

static PALETTE: RwLock<Palette> = RwLock::new(DEFAULT_PALETTE);

/// What the names resolve to right now.
pub fn palette() -> Palette {
    *PALETTE.read().expect("palette lock")
}

/// Puts a theme's named colors into effect for every later
/// [`parse_color`].
pub fn set_palette(palette: Palette) {
    *PALETTE.write().expect("palette lock") = palette;
}

/// `#rrggbb`, `#rgb` (each digit doubled, so `#f80` is `#ff8800`) or a
/// named color from the active palette.
pub fn parse_color(value: &str) -> Result<Rgb, String> {
    if let Some(hex) = value.strip_prefix('#') {
        if !matches!(hex.len(), 3 | 6) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("invalid color `{value}` (expected #rrggbb or #rgb)"));
        }
        let channel = |i: usize| match hex.len() {
            6 => u8::from_str_radix(&hex[i..i + 2], 16).unwrap(),
            _ => u8::from_str_radix(&hex[i / 2..i / 2 + 1], 16).unwrap() * 0x11,
        };
        return Ok((channel(0), channel(2), channel(4)));
    }
    let palette = palette();
    match value.to_lowercase().as_str() {
        "red" => Ok(palette.red),
        "green" => Ok(palette.green),
        "yellow" => Ok(palette.yellow),
        "orange" => Ok(palette.orange),
        "blue" => Ok(palette.blue),
        "purple" | "magenta" => Ok(palette.purple),
        "cyan" => Ok(palette.cyan),
        "pink" => Ok(palette.pink),
        "white" => Ok(palette.white),
        "black" => Ok(palette.black),
        "gray" | "grey" => Ok(palette.gray),
        other => Err(format!("unknown color `{other}` (use a name, #rrggbb or #rgb)")),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_color;

    #[test]
    fn a_three_digit_hex_doubles_each_digit() {
        assert_eq!(parse_color("#f80"), Ok((0xff, 0x88, 0x00)));
        assert_eq!(parse_color("#ABC"), Ok((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_color("#ff8800"), parse_color("#f80"));
    }

    #[test]
    fn other_hex_lengths_are_refused() {
        for bad in ["#f8", "#f800", "#f8000", "#f800000", "#ggg"] {
            assert!(parse_color(bad).is_err(), "{bad}");
        }
    }
}
