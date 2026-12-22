//! Colors: RGB, HSV, and an RGB color with an opacity.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// The opaque RGBA quad a framebuffer holds.
    pub const fn rgba(self) -> [u8; 4] {
        [self.r, self.g, self.b, 255]
    }
}

/// Hue in degrees, saturation and value from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

pub fn hsv_to_rgb(color: Hsv) -> Rgb {
    let hue = color.h.rem_euclid(360.0);
    let saturation = color.s.clamp(0.0, 1.0);
    let value = color.v.clamp(0.0, 1.0);
    let chroma = value * saturation;
    let sector = hue / 60.0;
    let secondary = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (red, green, blue) = match sector.floor() as u32 {
        0 => (chroma, secondary, 0.0),
        1 => (secondary, chroma, 0.0),
        2 => (0.0, chroma, secondary),
        3 => (0.0, secondary, chroma),
        4 => (secondary, 0.0, chroma),
        _ => (chroma, 0.0, secondary),
    };
    let offset = value - chroma;
    let component = |channel: f32| (255.0 * (channel + offset).clamp(0.0, 1.0)).round() as u8;
    Rgb::new(component(red), component(green), component(blue))
}

pub fn rgb_to_hsv(color: Rgb) -> Hsv {
    let red = f32::from(color.r) / 255.0;
    let green = f32::from(color.g) / 255.0;
    let blue = f32::from(color.b) / 255.0;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == red {
        60.0 * ((green - blue) / delta).rem_euclid(6.0)
    } else if max == green {
        60.0 * ((blue - red) / delta + 2.0)
    } else {
        60.0 * ((red - green) / delta + 4.0)
    };
    Hsv {
        h: hue,
        s: if max == 0.0 { 0.0 } else { delta / max },
        v: max,
    }
}

/// A color with its opacity. Written `RRGGBB` when opaque and `RRGGBBAA`
/// otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Accent {
    pub color: Rgb,
    pub alpha: u8,
}

impl Accent {
    pub const fn opaque(color: Rgb) -> Self {
        Self { color, alpha: 255 }
    }

    /// Parses `#RRGGBB` or `#RRGGBBAA`; the `#` is optional and the digits
    /// are case-insensitive.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('#');
        if !matches!(text.len(), 6 | 8) || !text.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&text[at..at + 2], 16).expect("hex digits");
        Some(Self {
            color: Rgb::new(byte(0), byte(2), byte(4)),
            alpha: if text.len() == 8 { byte(6) } else { 255 },
        })
    }

    /// `RRGGBB`, or `RRGGBBAA` when the accent is not opaque.
    pub fn digits(self) -> String {
        let Rgb { r, g, b } = self.color;
        if self.alpha == 255 {
            format!("{r:02X}{g:02X}{b:02X}")
        } else {
            format!("{r:02X}{g:02X}{b:02X}{:02X}", self.alpha)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_and_rgb_conversions_round_trip() {
        for color in [
            Rgb::new(0, 0, 0),
            Rgb::new(255, 255, 255),
            Rgb::new(0x82, 0xaa, 0xff),
            Rgb::new(0xe5, 0x48, 0x4d),
            Rgb::new(0x46, 0xa7, 0x58),
            Rgb::new(1, 2, 3),
        ] {
            let round_tripped = hsv_to_rgb(rgb_to_hsv(color));
            let distance = |a: u8, b: u8| a.abs_diff(b);
            assert!(
                distance(color.r, round_tripped.r) <= 1
                    && distance(color.g, round_tripped.g) <= 1
                    && distance(color.b, round_tripped.b) <= 1,
                "{color:?} round-tripped to {round_tripped:?}"
            );
        }
    }

    #[test]
    fn hsv_primaries_map_to_expected_hues() {
        assert_eq!(rgb_to_hsv(Rgb::new(0xff, 0, 0)).h, 0.0);
        assert!((rgb_to_hsv(Rgb::new(0, 0xff, 0)).h - 120.0).abs() < 0.5);
        assert!((rgb_to_hsv(Rgb::new(0, 0, 0xff)).h - 240.0).abs() < 0.5);
        assert_eq!(
            rgb_to_hsv(Rgb::new(0, 0, 0)),
            Hsv {
                h: 0.0,
                s: 0.0,
                v: 0.0
            }
        );
        assert_eq!(
            rgb_to_hsv(Rgb::new(0xff, 0xff, 0xff)),
            Hsv {
                h: 0.0,
                s: 0.0,
                v: 1.0
            }
        );
        assert_eq!(
            hsv_to_rgb(Hsv {
                h: 0.0,
                s: 1.0,
                v: 1.0
            }),
            Rgb::new(0xff, 0, 0)
        );
        assert_eq!(
            hsv_to_rgb(Hsv {
                h: 360.0,
                s: 1.0,
                v: 1.0
            }),
            Rgb::new(0xff, 0, 0)
        );
    }

    #[test]
    fn digits_parse_back_to_the_same_accent() {
        for accent in [
            Accent::opaque(Rgb::new(0x82, 0xaa, 0xff)),
            Accent {
                color: Rgb::new(0xe5, 0x48, 0x4d),
                alpha: 0x40,
            },
            Accent {
                color: Rgb::new(0, 0, 0),
                alpha: 0,
            },
        ] {
            assert_eq!(Accent::parse(&accent.digits()), Some(accent));
            assert_eq!(
                Accent::parse(&format!("#{}", accent.digits().to_lowercase())),
                Some(accent)
            );
        }
        assert_eq!(
            Accent::opaque(Rgb::new(1, 2, 3)).digits().len(),
            6,
            "opaque omits the alpha"
        );
    }

    #[test]
    fn parse_refuses_anything_but_six_or_eight_hex_digits() {
        for text in ["", "#", "12345", "1234567", "123456789", "GG0000", "12 456"] {
            assert_eq!(Accent::parse(text), None, "{text:?}");
        }
    }
}
