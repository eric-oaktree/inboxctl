//! What the picker shows, and how input changes it. The preview color is
//! meant to tint its target live; the host commits it when the picker
//! closes, unless it was canceled.

use crate::color::Accent;
use crate::color::Hsv;
use crate::color::Rgb;
use crate::color::hsv_to_rgb;
use crate::color::rgb_to_hsv;
use crate::layout::Rect;
use crate::nav::Direction;
use crate::nav::Parts;
use crate::palette::PALETTE;
use crate::palette::Swatches;
use crate::palette::swatch_index_of;

/// The control a pointer drag is moving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    SaturationValue,
    Hue,
    Alpha,
}

/// Opacity the picker starts at when the target has no accent yet: 80%.
pub const DEFAULT_ALPHA: u8 = 204;

/// The hex field holds `RRGGBBAA` at most.
pub const HEX_DIGITS: usize = 8;

/// Without the opacity strip the hex field holds `RRGGBB` at most.
pub const OPAQUE_HEX_DIGITS: usize = 6;

/// Keyboard step sizes for the square, the hue strip, and the opacity strip.
pub const KEY_SV_STEP: f32 = 0.02;
pub const KEY_HUE_STEP: f32 = 2.0;
pub const KEY_HUE_SECTOR: f32 = 60.0;
pub const KEY_ALPHA_STEP: f32 = 0.02;
pub const KEY_ALPHA_QUARTER: f32 = 0.25;
pub const KEY_COARSE_FACTOR: f32 = 5.0;

#[derive(Clone, Debug)]
pub struct ColorPicker {
    /// Preview color; `None` clears the target's color.
    pub color: Option<Accent>,
    /// Color when the picker was opened; cancel restores it.
    pub committed: Option<Accent>,
    pub hsv: Hsv,
    /// Opacity of the preview, kept apart from `color` so that clearing the
    /// color and then picking a swatch keeps it.
    pub alpha: u8,
    pub hex: String,
    /// The hex field holds digits typed since it last showed the color, so
    /// further digits extend them instead of starting over.
    pub hex_typing: bool,
    pub drag: Option<Drag>,
    /// The parts of the panel offered; [`Parts::ALL`] unless the host
    /// leaves some out with [`ColorPicker::with_parts`].
    pub parts: Parts,
    /// The swatches above the square; [`PALETTE`] unless the host gives
    /// another with [`ColorPicker::with_palette`].
    pub palette: Swatches,
}

impl ColorPicker {
    /// Opens on `current`. Without one, the square and the field start on
    /// `fallback` at [`DEFAULT_ALPHA`], while the preview stays cleared.
    pub fn new(current: Option<Accent>, fallback: Rgb) -> Self {
        let seed = current.unwrap_or(Accent {
            color: fallback,
            alpha: DEFAULT_ALPHA,
        });
        Self {
            color: current,
            committed: current,
            hsv: rgb_to_hsv(seed.color),
            alpha: seed.alpha,
            hex: seed.digits(),
            hex_typing: false,
            drag: None,
            parts: Parts::ALL,
            palette: PALETTE,
        }
    }

    /// Offers `palette` above the square instead of [`PALETTE`].
    pub fn with_palette(mut self, palette: Swatches) -> Self {
        self.palette = palette;
        self
    }

    /// Starts a picker that opened without a color at `alpha` rather than
    /// [`DEFAULT_ALPHA`], so a host can carry the opacity of the last pick
    /// over. A picker that opened on a color keeps that color's opacity.
    pub fn with_fresh_alpha(mut self, alpha: u8) -> Self {
        if self.committed.is_none()
            && self.parts.alpha
            && let Some(shown) = Accent::parse(&self.hex)
        {
            self.alpha = alpha;
            self.hex = Accent { alpha, ..shown }.digits();
        }
        self
    }

    /// The swatch at `index`, wrapping past the end.
    pub fn swatch(&self, index: usize) -> Rgb {
        self.palette[index % self.palette.len()]
    }

    /// The swatch holding `color`, if the palette offers it at all.
    pub fn swatch_index_of(&self, color: Rgb) -> Option<usize> {
        swatch_index_of(&self.palette, color)
    }

    /// Offers only `parts`. Without the opacity strip every color is
    /// opaque, the one the picker opened on included.
    pub fn with_parts(mut self, parts: Parts) -> Self {
        self.parts = parts;
        if !parts.alpha {
            let opaque = |accent: Accent| Accent::opaque(accent.color);
            self.color = self.color.map(opaque);
            self.committed = self.committed.map(opaque);
            self.alpha = 255;
            if let Some(shown) = Accent::parse(&self.hex) {
                self.hex = opaque(shown).digits();
            }
        }
        self
    }

    /// How many digits the hex field takes before it starts over.
    pub fn hex_limit(&self) -> usize {
        if self.parts.alpha {
            HEX_DIGITS
        } else {
            OPAQUE_HEX_DIGITS
        }
    }

    /// The color the target keeps when the picker goes away. Only a cancel
    /// brings back the color it opened with; every other way out keeps the
    /// preview.
    pub fn closing_color(&self, cancel: bool) -> Option<Accent> {
        if cancel { self.committed } else { self.color }
    }

    /// Previews `color` at the opacity the picker already has.
    pub fn set_rgb(&mut self, color: Rgb) {
        self.hsv = rgb_to_hsv(color);
        self.show(Accent {
            color,
            alpha: self.alpha,
        });
    }

    pub fn set_from_hsv(&mut self) {
        self.show(Accent {
            color: hsv_to_rgb(self.hsv),
            alpha: self.alpha,
        });
    }

    /// Sets the opacity. A cleared color comes back as the color the square
    /// shows, the way dragging the square would bring it back. Without the
    /// opacity strip the color stays opaque.
    pub fn set_alpha(&mut self, alpha: u8) {
        let alpha = if self.parts.alpha { alpha } else { 255 };
        let color = self
            .color
            .map_or_else(|| hsv_to_rgb(self.hsv), |accent| accent.color);
        self.show(Accent { color, alpha });
    }

    fn show(&mut self, accent: Accent) {
        self.color = Some(accent);
        self.alpha = accent.alpha;
        self.hex = accent.digits();
        self.hex_typing = false;
    }

    /// Types one digit into the hex field. Six digits are an opaque color
    /// and two more set its opacity; each previews as soon as it parses.
    pub fn type_hex(&mut self, character: char) {
        if !character.is_ascii_hexdigit() {
            return;
        }
        // Typing into the field as shown restarts it (select-all-and-type),
        // as does typing into a full one.
        if !self.hex_typing || self.hex.len() >= self.hex_limit() {
            self.hex.clear();
        }
        self.hex_typing = true;
        self.hex.push(character.to_ascii_uppercase());
        if let Some(accent) = Accent::parse(&self.hex) {
            self.color = Some(accent);
            self.hsv = rgb_to_hsv(accent.color);
            self.alpha = accent.alpha;
        }
    }

    pub fn backspace_hex(&mut self) {
        self.hex.pop();
        self.hex_typing = true;
    }

    /// Nudges the saturation/value square. `coarse` takes the larger step so
    /// crossing the square does not need fifty presses.
    pub fn nudge_square(&mut self, direction: Direction, coarse: bool) {
        let step = KEY_SV_STEP * coarse_factor(coarse);
        match direction {
            Direction::Left => self.hsv.s = (self.hsv.s - step).clamp(0.0, 1.0),
            Direction::Right => self.hsv.s = (self.hsv.s + step).clamp(0.0, 1.0),
            Direction::Up => self.hsv.v = (self.hsv.v + step).clamp(0.0, 1.0),
            Direction::Down => self.hsv.v = (self.hsv.v - step).clamp(0.0, 1.0),
        }
        self.set_from_hsv();
    }

    /// Nudges the hue strip. Left and right walk the spectrum a couple of
    /// degrees at a time; up and down jump a whole sixth of the wheel, so the
    /// six primaries are always a few presses away.
    pub fn nudge_hue(&mut self, direction: Direction, coarse: bool) {
        let step = KEY_HUE_STEP * coarse_factor(coarse);
        let delta = match direction {
            Direction::Left => -step,
            Direction::Right => step,
            Direction::Up => KEY_HUE_SECTOR,
            Direction::Down => -KEY_HUE_SECTOR,
        };
        self.hsv.h = (self.hsv.h + delta).rem_euclid(360.0);
        self.set_from_hsv();
    }

    /// Nudges the opacity strip: left and right in small steps, up and down
    /// a quarter of the way at a time.
    pub fn nudge_alpha(&mut self, direction: Direction, coarse: bool) {
        let step = KEY_ALPHA_STEP * coarse_factor(coarse);
        let delta = match direction {
            Direction::Left => -step,
            Direction::Right => step,
            Direction::Up => KEY_ALPHA_QUARTER,
            Direction::Down => -KEY_ALPHA_QUARTER,
        };
        let opacity = (f32::from(self.alpha) / 255.0 + delta).clamp(0.0, 1.0);
        self.set_alpha((opacity * 255.0).round() as u8);
    }

    /// Moves the dragged control to the pointer at (`x`, `y`). `rect` is the
    /// dragged control's rectangle; a pointer outside it pins to its edge.
    /// Returns false when no drag is in progress.
    pub fn drag_to(&mut self, x: f64, y: f64, rect: Rect) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let across = ((x - f64::from(rect.x)) / f64::from(rect.width.max(1))).clamp(0.0, 1.0);
        let down = ((y - f64::from(rect.y)) / f64::from(rect.height.max(1))).clamp(0.0, 1.0);
        match drag {
            Drag::SaturationValue => {
                self.hsv.s = across as f32;
                self.hsv.v = (1.0 - down) as f32;
                self.set_from_hsv();
            }
            Drag::Hue => {
                self.hsv.h = (across * 360.0) as f32;
                self.set_from_hsv();
            }
            Drag::Alpha => self.set_alpha((across * 255.0).round() as u8),
        }
        true
    }
}

fn coarse_factor(coarse: bool) -> f32 {
    if coarse { KEY_COARSE_FACTOR } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::palette_color;

    const FALLBACK: Rgb = Rgb::new(0x8a, 0xad, 0xf4);

    fn picker(current: Option<Accent>) -> ColorPicker {
        ColorPicker::new(current, FALLBACK)
    }

    fn opaque(r: u8, g: u8, b: u8) -> Option<Accent> {
        Some(Accent::opaque(Rgb::new(r, g, b)))
    }

    #[test]
    fn seeds_from_the_current_color() {
        let current = opaque(0xe5, 0x48, 0x4d);
        let picker = picker(current);
        assert_eq!(picker.color, current);
        assert_eq!(picker.committed, current);
        assert_eq!(Accent::parse(&picker.hex), current);

        let fresh = ColorPicker::new(None, FALLBACK);
        assert_eq!(fresh.color, None);
        assert_eq!(fresh.committed, None);
        assert_eq!(fresh.hsv, rgb_to_hsv(FALLBACK));
    }

    #[test]
    fn closing_keeps_the_preview_unless_canceled() {
        let opened = opaque(0x10, 0x20, 0x30);
        let mut picker = picker(opened);
        picker.set_rgb(Rgb::new(0xe5, 0x48, 0x4d));
        assert_eq!(picker.closing_color(false), picker.color);
        assert_eq!(picker.closing_color(true), opened);

        picker.color = None;
        assert_eq!(
            picker.closing_color(false),
            None,
            "a cleared color stays cleared"
        );
        assert_eq!(picker.closing_color(true), opened);
    }

    #[test]
    fn typing_hex_digits_applies_color_only_when_complete() {
        let mut picker = picker(opaque(0, 0, 0));
        assert_eq!(picker.hex, "000000", "seeded color fills the field");
        for character in "82AA".chars() {
            picker.type_hex(character);
        }
        assert_eq!(picker.hex, "82AA", "typing into a shown field restarts it");
        assert_eq!(picker.color, opaque(0, 0, 0), "partial hex keeps the color");
        picker.type_hex('F');
        picker.type_hex('F');
        assert_eq!(picker.color, opaque(0x82, 0xaa, 0xff));
        assert_eq!(picker.hex, "82AAFF");
        assert_eq!(
            picker.committed,
            opaque(0, 0, 0),
            "preview never touches committed"
        );

        // Non-hex characters are ignored; backspace keeps the last complete
        // color.
        picker.type_hex('g');
        assert_eq!(picker.hex, "82AAFF");
        picker.backspace_hex();
        assert_eq!(picker.hex, "82AAF");
        assert_eq!(
            picker.color,
            opaque(0x82, 0xaa, 0xff),
            "backspace keeps the color"
        );
        picker.type_hex('0');
        assert_eq!(picker.hex, "82AAF0");
        assert_eq!(picker.color, opaque(0x82, 0xaa, 0xf0));
    }

    #[test]
    fn typing_eight_hex_digits_sets_the_opacity() {
        let mut picker = picker(opaque(0, 0, 0));
        for character in "82AAFF".chars() {
            picker.type_hex(character);
        }
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(255));
        picker.type_hex('8');
        assert_eq!(picker.hex, "82AAFF8", "a seventh digit extends the field");
        assert_eq!(
            picker.color.map(|accent| accent.alpha),
            Some(255),
            "seven digits keep the color"
        );
        picker.type_hex('0');
        assert_eq!(
            picker.color,
            Some(Accent {
                color: Rgb::new(0x82, 0xaa, 0xff),
                alpha: 0x80
            })
        );
        assert_eq!(picker.alpha, 0x80, "the opacity strip follows the field");
        picker.type_hex('1');
        assert_eq!(picker.hex, "1", "a full field restarts");

        // Six digits name an opaque color, whatever the opacity was.
        for character in "23456".chars() {
            picker.type_hex(character);
        }
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(255));
        assert_eq!(picker.alpha, 255);
    }

    #[test]
    fn a_translucent_color_seeds_the_field_with_eight_digits() {
        let accent = Accent {
            color: Rgb::new(0xe5, 0x48, 0x4d),
            alpha: 0x40,
        };
        let picker = picker(Some(accent));
        assert_eq!(Accent::parse(&picker.hex), Some(accent));
        assert_eq!(picker.alpha, 0x40);
    }

    #[test]
    fn selecting_a_swatch_updates_hsv_and_hex() {
        let mut picker = picker(None);
        picker.set_rgb(palette_color(0));
        let expected = Accent {
            color: palette_color(0),
            alpha: picker.alpha,
        };
        assert_eq!(picker.color, Some(expected));
        assert_eq!(picker.hsv, rgb_to_hsv(palette_color(0)));
        assert_eq!(picker.hex, expected.digits());
    }

    #[test]
    fn a_given_palette_replaces_the_default_swatches() {
        let preset = crate::palette::PRESETS[1].colors;
        let picker = picker(None).with_palette(preset);
        for (index, color) in preset.iter().enumerate() {
            assert_eq!(picker.swatch(index), *color);
            assert_eq!(picker.swatch_index_of(*color), Some(index));
        }
        assert_eq!(picker.swatch(preset.len()), preset[0], "indices wrap");
    }

    #[test]
    fn a_fresh_alpha_seeds_only_a_picker_without_a_color() {
        for alpha in [0, 0x33, 0x80, 255] {
            let fresh = picker(None).with_fresh_alpha(alpha);
            assert_eq!(fresh.alpha, alpha);
            assert_eq!(Accent::parse(&fresh.hex).map(|a| a.alpha), Some(alpha));
            assert_eq!(fresh.color, None, "seeding previews nothing");

            let mut picked = fresh.clone();
            picked.set_rgb(palette_color(4));
            assert_eq!(picked.color.map(|accent| accent.alpha), Some(alpha));

            let colored = Accent {
                color: palette_color(1),
                alpha: 0x20,
            };
            let kept = picker(Some(colored)).with_fresh_alpha(alpha);
            assert_eq!(kept.alpha, colored.alpha);

            let opaque_only = picker(None)
                .with_parts(Parts {
                    alpha: false,
                    ..Parts::ALL
                })
                .with_fresh_alpha(alpha);
            assert_eq!(opaque_only.alpha, 255);
        }
    }

    #[test]
    fn no_color_yet_opens_translucent() {
        let fresh = picker(None);
        assert!(fresh.alpha < 255, "no color yet starts below full opacity");
        assert_eq!(
            Accent::parse(&fresh.hex).map(|accent| accent.alpha),
            Some(fresh.alpha)
        );

        let mut picked = picker(None);
        picked.set_rgb(palette_color(2));
        assert_eq!(picked.color.map(|accent| accent.alpha), Some(fresh.alpha));

        // An existing color keeps its own opacity.
        assert_eq!(picker(Some(Accent::opaque(palette_color(2)))).alpha, 255);
    }

    #[test]
    fn swatches_and_the_square_keep_the_opacity() {
        let mut picker = picker(None);
        picker.set_alpha(0x60);
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(0x60));
        picker.set_rgb(palette_color(3));
        assert_eq!(
            picker.color,
            Some(Accent {
                color: palette_color(3),
                alpha: 0x60
            })
        );
        picker.nudge_hue(Direction::Right, false);
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(0x60));

        // Clearing the color keeps the opacity for the next pick.
        picker.color = None;
        picker.set_rgb(palette_color(5));
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(0x60));
    }

    #[test]
    fn opacity_on_a_cleared_color_brings_back_the_squares_color() {
        let mut picker = picker(None);
        picker.set_alpha(0x80);
        assert_eq!(
            picker.color,
            Some(Accent {
                color: hsv_to_rgb(picker.hsv),
                alpha: 0x80
            })
        );
    }

    #[test]
    fn nudges_move_the_square_and_the_hue_strip() {
        let mut picker = picker(opaque(0x80, 0x40, 0x40));
        let start = picker.hsv;
        picker.nudge_square(Direction::Right, false);
        assert!(picker.hsv.s > start.s && picker.hsv.v == start.v);
        assert_eq!(picker.hex, picker.color.unwrap().digits());
        picker.nudge_square(Direction::Up, false);
        assert!(picker.hsv.v > start.v);

        // Coarse takes the larger step, and both axes stay in range.
        let mut fine = self::picker(opaque(0x80, 0x40, 0x40));
        let mut coarse = fine.clone();
        fine.nudge_square(Direction::Right, false);
        coarse.nudge_square(Direction::Right, true);
        assert!(coarse.hsv.s > fine.hsv.s);
        for _ in 0..200 {
            fine.nudge_square(Direction::Left, true);
            fine.nudge_square(Direction::Down, true);
        }
        assert_eq!((fine.hsv.s, fine.hsv.v), (0.0, 0.0));

        let mut hue = self::picker(opaque(0xff, 0, 0));
        hue.nudge_hue(Direction::Left, false);
        assert!(
            (hue.hsv.h - (360.0 - KEY_HUE_STEP)).abs() < 0.01,
            "hue wraps below zero: {}",
            hue.hsv.h
        );
        hue.nudge_hue(Direction::Up, false);
        assert!((hue.hsv.h - (KEY_HUE_SECTOR - KEY_HUE_STEP)).abs() < 0.01);
        for _ in 0..12 {
            hue.nudge_hue(Direction::Down, false);
            assert!((0.0..360.0).contains(&hue.hsv.h));
        }
    }

    #[test]
    fn nudges_move_the_opacity_strip() {
        let mut picker = picker(opaque(0x80, 0x40, 0x40));
        picker.nudge_alpha(Direction::Left, false);
        let fine = picker.alpha;
        assert!(fine < 255);
        let mut coarse = self::picker(opaque(0x80, 0x40, 0x40));
        coarse.nudge_alpha(Direction::Left, true);
        assert!(coarse.alpha < fine, "coarse takes the larger step");

        for _ in 0..10 {
            picker.nudge_alpha(Direction::Down, false);
        }
        assert_eq!(picker.alpha, 0, "the strip stops at transparent");
        for _ in 0..10 {
            picker.nudge_alpha(Direction::Up, false);
        }
        assert_eq!(picker.alpha, 255, "and at opaque");
        assert_eq!(Accent::parse(&picker.hex), picker.color);
    }

    #[test]
    fn dragging_follows_the_pointer_and_pins_to_the_edges() {
        let rect = Rect {
            x: 10,
            y: 20,
            width: 100,
            height: 50,
        };
        let mut picker = picker(opaque(0x80, 0x40, 0x40));
        assert!(!picker.drag_to(60.0, 45.0, rect), "no drag, no change");

        picker.drag = Some(Drag::SaturationValue);
        assert!(picker.drag_to(10.0, 20.0, rect));
        assert_eq!(
            (picker.hsv.s, picker.hsv.v),
            (0.0, 1.0),
            "top left is white"
        );
        picker.drag_to(1_000.0, 1_000.0, rect);
        assert_eq!(
            (picker.hsv.s, picker.hsv.v),
            (1.0, 0.0),
            "outside pins to the corner"
        );

        picker.drag = Some(Drag::Hue);
        picker.drag_to(60.0, 0.0, rect);
        assert!((picker.hsv.h - 180.0).abs() < 0.01);

        picker.drag = Some(Drag::Alpha);
        picker.drag_to(-5.0, 0.0, rect);
        assert_eq!(picker.color.map(|accent| accent.alpha), Some(0));
        assert_eq!(Accent::parse(&picker.hex), picker.color);
    }

    #[test]
    fn without_the_opacity_strip_every_color_is_opaque() {
        let translucent = Some(Accent {
            color: Rgb::new(0x33, 0x66, 0x99),
            alpha: 0x40,
        });
        let mut picker = picker(translucent).with_parts(Parts {
            alpha: false,
            ..Parts::ALL
        });
        assert_eq!(picker.color, opaque(0x33, 0x66, 0x99));
        assert_eq!(picker.closing_color(true), opaque(0x33, 0x66, 0x99));
        assert_eq!(picker.hex, "336699");
        picker.set_alpha(0x10);
        assert_eq!(picker.color, opaque(0x33, 0x66, 0x99));

        // Six digits fill the field; a seventh starts it over.
        for character in "FF8000A".chars() {
            picker.type_hex(character);
        }
        assert_eq!(picker.hex, "A");
        assert_eq!(picker.color, opaque(0xff, 0x80, 0x00));
    }
}
