//! The swatches offered above the square. A picker shows one palette of
//! [`PALETTE_SIZE`] colors; [`PALETTE`] unless the host gives it another,
//! one of the [`PRESETS`] or a palette of its own.

use crate::color::Rgb;

/// Swatches in every palette: two rows of [`PALETTE_COLUMNS`].
pub const PALETTE_SIZE: usize = 16;

/// The colors of one palette, in swatch order.
pub type Swatches = [Rgb; PALETTE_SIZE];

/// The tag-style palette a picker shows by default.
pub const PALETTE: Swatches = [
    Rgb::new(0xe5, 0x48, 0x4d), // red
    Rgb::new(0xf7, 0x6b, 0x15), // orange
    Rgb::new(0xff, 0xb2, 0x24), // amber
    Rgb::new(0xf5, 0xd9, 0x0a), // yellow
    Rgb::new(0x99, 0xd5, 0x2a), // lime
    Rgb::new(0x46, 0xa7, 0x58), // green
    Rgb::new(0x12, 0xa5, 0x94), // teal
    Rgb::new(0x00, 0xa2, 0xc7), // cyan
    Rgb::new(0x00, 0x90, 0xff), // blue
    Rgb::new(0x3e, 0x63, 0xdd), // indigo
    Rgb::new(0x6e, 0x56, 0xcf), // violet
    Rgb::new(0x8e, 0x4e, 0xc6), // purple
    Rgb::new(0xd6, 0x40, 0x9f), // pink
    Rgb::new(0xad, 0x7f, 0x58), // brown
    Rgb::new(0x5f, 0x7e, 0x97), // slate
    Rgb::new(0x8e, 0x90, 0x98), // gray
];

/// A palette with a name to offer it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub colors: Swatches,
}

/// The ready-made palettes, [`PALETTE`] first.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Default",
        colors: PALETTE,
    },
    Preset {
        name: "Pastel",
        colors: [
            Rgb::new(0xff, 0xad, 0xad),
            Rgb::new(0xff, 0xc8, 0xa2),
            Rgb::new(0xff, 0xd6, 0xa5),
            Rgb::new(0xfd, 0xff, 0xb6),
            Rgb::new(0xe4, 0xf1, 0xa8),
            Rgb::new(0xca, 0xff, 0xbf),
            Rgb::new(0xb5, 0xea, 0xd7),
            Rgb::new(0x9b, 0xf6, 0xff),
            Rgb::new(0xa0, 0xc4, 0xff),
            Rgb::new(0xbd, 0xb2, 0xff),
            Rgb::new(0xd0, 0xbf, 0xff),
            Rgb::new(0xff, 0xc6, 0xff),
            Rgb::new(0xf1, 0xc0, 0xe8),
            Rgb::new(0xe8, 0xd5, 0xc4),
            Rgb::new(0xcf, 0xd8, 0xdc),
            Rgb::new(0xe0, 0xe0, 0xe0),
        ],
    },
    Preset {
        name: "Neon",
        colors: [
            Rgb::new(0xff, 0x00, 0x54),
            Rgb::new(0xff, 0x54, 0x00),
            Rgb::new(0xff, 0xbd, 0x00),
            Rgb::new(0xff, 0xff, 0x00),
            Rgb::new(0x9e, 0xff, 0x00),
            Rgb::new(0x00, 0xff, 0x6e),
            Rgb::new(0x00, 0xff, 0xd5),
            Rgb::new(0x00, 0xd5, 0xff),
            Rgb::new(0x00, 0x80, 0xff),
            Rgb::new(0x3a, 0x0c, 0xff),
            Rgb::new(0x8f, 0x00, 0xff),
            Rgb::new(0xd4, 0x00, 0xff),
            Rgb::new(0xff, 0x00, 0xc8),
            Rgb::new(0xff, 0x00, 0x6e),
            Rgb::new(0xff, 0xff, 0xff),
            Rgb::new(0x1a, 0x1a, 0x1a),
        ],
    },
    Preset {
        name: "Earth",
        colors: [
            Rgb::new(0x8c, 0x2f, 0x39),
            Rgb::new(0xb2, 0x3a, 0x48),
            Rgb::new(0xc8, 0x55, 0x3d),
            Rgb::new(0xe0, 0x7a, 0x5f),
            Rgb::new(0xf2, 0xcc, 0x8f),
            Rgb::new(0xd4, 0xa3, 0x73),
            Rgb::new(0xa9, 0x84, 0x67),
            Rgb::new(0x6c, 0x58, 0x4c),
            Rgb::new(0x81, 0xb2, 0x9a),
            Rgb::new(0x52, 0x79, 0x6f),
            Rgb::new(0x58, 0x81, 0x57),
            Rgb::new(0xa3, 0xb1, 0x8a),
            Rgb::new(0x34, 0x4e, 0x41),
            Rgb::new(0x3d, 0x40, 0x5b),
            Rgb::new(0x7f, 0x55, 0x39),
            Rgb::new(0x9c, 0x66, 0x44),
        ],
    },
    Preset {
        name: "Grayscale",
        colors: grayscale(),
    },
];

/// Sixteen even steps from black to white.
const fn grayscale() -> Swatches {
    let mut colors = [Rgb::new(0, 0, 0); PALETTE_SIZE];
    let mut index = 0;
    while index < PALETTE_SIZE {
        let level = (index * 255 / (PALETTE_SIZE - 1)) as u8;
        colors[index] = Rgb::new(level, level, level);
        index += 1;
    }
    colors
}

/// Swatches per palette row.
pub const PALETTE_COLUMNS: usize = 8;

/// The default swatch at `index`, wrapping past the end.
pub fn palette_color(index: usize) -> Rgb {
    PALETTE[index % PALETTE.len()]
}

/// The default palette slot holding `color`, if the palette offers it at
/// all. A color mixed in the square or typed as hex usually has no slot.
pub fn palette_index_of(color: Rgb) -> Option<usize> {
    swatch_index_of(&PALETTE, color)
}

/// The slot of `swatches` holding `color`, if any.
pub fn swatch_index_of(swatches: &Swatches, color: Rgb) -> Option<usize> {
    swatches.iter().position(|swatch| *swatch == color)
}

/// The preset called `name`, ignoring case.
pub fn preset_named(name: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|preset| preset.name.eq_ignore_ascii_case(name))
}

/// Rows of swatches, not counting the "None" row beneath them.
pub fn palette_row_count() -> usize {
    PALETTE_SIZE.div_ceil(PALETTE_COLUMNS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distinct(colors: &Swatches) -> usize {
        let mut colors = colors.to_vec();
        colors.sort_unstable();
        colors.dedup();
        colors.len()
    }

    #[test]
    fn swatches_are_distinct_in_every_preset() {
        for preset in PRESETS {
            assert_eq!(distinct(&preset.colors), PALETTE_SIZE, "{}", preset.name);
        }
    }

    #[test]
    fn every_swatch_finds_its_own_slot() {
        for index in 0..PALETTE.len() {
            assert_eq!(palette_index_of(palette_color(index)), Some(index));
        }
        for preset in PRESETS {
            for (index, color) in preset.colors.iter().enumerate() {
                assert_eq!(swatch_index_of(&preset.colors, *color), Some(index));
            }
        }
    }

    #[test]
    fn presets_are_found_by_their_names() {
        assert_eq!(PRESETS[0].colors, PALETTE, "the default leads");
        for preset in PRESETS {
            assert_eq!(preset_named(preset.name), Some(preset));
            assert_eq!(preset_named(&preset.name.to_uppercase()), Some(preset));
        }
        assert_eq!(preset_named(""), None);
    }
}
