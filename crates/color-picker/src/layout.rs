//! Where every control of the panel sits, in pixels, with the panel's top
//! left corner at (0, 0). The host moves it into place and draws on it, so
//! drawing and hit-testing share one layout and can never disagree.

use crate::nav::Control;
use crate::nav::Parts;
use crate::palette::PALETTE;
use crate::palette::PALETTE_COLUMNS;
use crate::palette::palette_row_count;
use crate::state::HEX_DIGITS;
use crate::state::OPAQUE_HEX_DIGITS;

/// Label of the row that clears the color.
pub const CLEAR_LABEL: &str = "None";
pub const CANCEL_LABEL: &str = "Cancel";
pub const APPLY_LABEL: &str = "OK";
/// Label of the button that opens the host's palette choice.
pub const PALETTE_LABEL: &str = "Palette";

// Panel layout sizes, in points scaled by `Metrics::scale`.
pub const SWATCH_POINTS: f64 = 18.0;
pub const SWATCH_GAP_POINTS: f64 = 5.0;
pub const SV_SIZE_POINTS: f64 = 110.0;
pub const SIDE_GAP_POINTS: f64 = 10.0;
pub const SIDE_WIDTH_POINTS: f64 = 56.0;
pub const PREVIEW_HEIGHT_POINTS: f64 = 34.0;
pub const HEX_PAD_POINTS: f64 = 6.0;
pub const HUE_HEIGHT_POINTS: f64 = 12.0;
pub const BUTTON_PAD_X_POINTS: f64 = 8.0;
pub const BUTTON_PAD_Y_POINTS: f64 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// Builds a rectangle from wide coordinates, saturating each one.
    pub fn saturating(x: i64, y: i64, width: i64, height: i64) -> Self {
        Self {
            x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            width: width.clamp(0, i64::from(u32::MAX)) as u32,
            height: height.clamp(0, i64::from(u32::MAX)) as u32,
        }
    }

    pub fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    pub fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= f64::from(self.x)
            && y >= f64::from(self.y)
            && x < self.right() as f64
            && y < self.bottom() as f64
    }

    /// The overlap of the two, if they overlap at all.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > left && bottom > top)
            .then(|| Self::saturating(left, top, right - left, bottom - top))
    }
}

/// What the layout is measured in: the host's text cell, its scale factor,
/// and the padding of the menu the panel sits in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Size of one character of the host's font, in pixels.
    pub cell_width: i64,
    pub cell_height: i64,
    /// Pixels per point.
    pub scale: f64,
    /// Space between the panel's edge and its content, in pixels.
    pub pad_x: i64,
    pub pad_y: i64,
    /// Space between the panel's rows, in pixels.
    pub gap: i64,
}

impl Metrics {
    /// `points` in pixels, never less than one.
    pub fn points(&self, points: f64) -> i64 {
        (points * self.scale).round().max(1.0) as i64
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub width: i64,
    pub height: i64,
    /// Every control and where it sits, in no particular order.
    pub controls: Vec<(Control, Rect)>,
    /// The swatch showing the preview color, beside the square.
    pub preview: Rect,
    /// The hex field, under the preview.
    pub hex_field: Rect,
    /// The palette button, at the bottom of the column under the hex
    /// field. The host decides whether to show it and what it opens.
    pub palette_button: Rect,
}

impl Layout {
    pub fn new(metrics: Metrics) -> Self {
        Self::with_parts(metrics, Parts::ALL)
    }

    /// The layout of a panel showing only `parts`. A missing part takes its
    /// row with it, so the rows below move up.
    pub fn with_parts(metrics: Metrics, parts: Parts) -> Self {
        let Metrics {
            cell_width,
            cell_height,
            pad_x,
            pad_y,
            gap,
            ..
        } = metrics;
        let cell_width = cell_width.max(1);
        let cell_height = cell_height.max(1);
        let points = |value: f64| metrics.points(value);
        let title_height = cell_height;
        let swatch = points(SWATCH_POINTS);
        let swatch_gap = points(SWATCH_GAP_POINTS);
        let palette_rows = palette_row_count() as i64;
        let columns = PALETTE_COLUMNS as i64;
        let palette_width = columns * swatch + (columns - 1) * swatch_gap;
        // The "None" row sits with the swatches rather than the buttons:
        // clearing the color is a palette choice, and keeping it here puts
        // it one step below the bottom swatch row for the keyboard.
        let none_height = swatch.max(cell_height);
        let swatches_height = palette_rows * swatch + (palette_rows - 1) * swatch_gap;
        let palette_height = match parts.clear {
            true => swatches_height + swatch_gap + none_height,
            false => swatches_height,
        };
        // Without the opacity strip the field never holds the two alpha
        // digits.
        let hex_digits = if parts.alpha {
            HEX_DIGITS
        } else {
            OPAQUE_HEX_DIGITS
        };
        let sv_size = points(SV_SIZE_POINTS);
        let side_gap = points(SIDE_GAP_POINTS);
        let button = |label: &str| {
            label.chars().count() as i64 * cell_width + points(BUTTON_PAD_X_POINTS) * 2
        };
        let button_height = cell_height + points(BUTTON_PAD_Y_POINTS) * 2;
        let side_width = points(SIDE_WIDTH_POINTS)
            .max(hex_digits as i64 * cell_width + points(HEX_PAD_POINTS) * 2)
            .max(button(PALETTE_LABEL));
        let preview_height = points(PREVIEW_HEIGHT_POINTS);
        let hex_height = cell_height + points(HEX_PAD_POINTS);
        let side_height = preview_height + points(HEX_PAD_POINTS) * 2 + hex_height + button_height;
        let sv_row_height = sv_size.max(side_height);
        let hue_height = points(HUE_HEIGHT_POINTS);
        let inner_width = palette_width.max(sv_size + side_gap + side_width);
        let title_row = if parts.back { title_height + gap } else { 0 };
        let alpha_row = if parts.alpha { hue_height + gap } else { 0 };
        let height = pad_y
            + title_row
            + palette_height
            + gap
            + sv_row_height
            + gap
            + hue_height
            + gap
            + alpha_row
            + button_height
            + pad_y;
        let width = inner_width + pad_x * 2;

        let mut controls = Vec::with_capacity(PALETTE.len() + 7);
        let mut y = pad_y;
        if parts.back {
            controls.push((
                Control::Back,
                Rect::saturating(pad_x, y, cell_width + points(4.0), title_height),
            ));
        }
        y += title_row;
        for index in 0..PALETTE.len() {
            let column = (index % PALETTE_COLUMNS) as i64;
            let row = (index / PALETTE_COLUMNS) as i64;
            controls.push((
                Control::Swatch(index),
                Rect::saturating(
                    pad_x + column * (swatch + swatch_gap),
                    y + row * (swatch + swatch_gap),
                    swatch,
                    swatch,
                ),
            ));
        }
        if parts.clear {
            controls.push((
                Control::Clear,
                Rect::saturating(
                    pad_x,
                    y + palette_rows * (swatch + swatch_gap),
                    inner_width,
                    none_height,
                ),
            ));
        }
        y += palette_height + gap;
        let side_x = pad_x + sv_size + side_gap;
        controls.push((
            Control::SaturationValue,
            Rect::saturating(pad_x, y, sv_size, sv_size),
        ));
        let preview = Rect::saturating(side_x, y, side_width, preview_height);
        let hex_field = Rect::saturating(
            side_x,
            y + preview_height + points(HEX_PAD_POINTS),
            side_width,
            hex_height,
        );
        let palette_button = Rect::saturating(
            side_x,
            y + sv_row_height - button_height,
            side_width,
            button_height,
        );
        y += sv_row_height + gap;
        controls.push((
            Control::Hue,
            Rect::saturating(pad_x, y, inner_width, hue_height),
        ));
        y += hue_height + gap;
        if parts.alpha {
            controls.push((
                Control::Alpha,
                Rect::saturating(pad_x, y, inner_width, hue_height),
            ));
        }
        y += alpha_row;
        let cancel_width = button(CANCEL_LABEL);
        let apply_width = button(APPLY_LABEL);
        let apply_x = pad_x + inner_width - apply_width;
        controls.push((
            Control::Apply,
            Rect::saturating(apply_x, y, apply_width, button_height),
        ));
        controls.push((
            Control::Cancel,
            Rect::saturating(
                apply_x - points(BUTTON_PAD_X_POINTS) * 2 - cancel_width,
                y,
                cancel_width,
                button_height,
            ),
        ));
        Self {
            width,
            height,
            controls,
            preview,
            hex_field,
            palette_button,
        }
    }

    pub fn rect_of(&self, control: Control) -> Option<Rect> {
        self.controls
            .iter()
            .find(|(candidate, _)| *candidate == control)
            .map(|(_, rect)| *rect)
    }

    pub fn control_at(&self, x: f64, y: f64) -> Option<Control> {
        self.controls
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(control, _)| *control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(scale: f64) -> Layout {
        Layout::new(Metrics {
            cell_width: 8,
            cell_height: 16,
            scale,
            pad_x: 20,
            pad_y: 16,
            gap: 16,
        })
    }

    fn every_control() -> Vec<Control> {
        let mut controls: Vec<Control> = (0..PALETTE.len()).map(Control::Swatch).collect();
        controls.extend([
            Control::Back,
            Control::Clear,
            Control::SaturationValue,
            Control::Hue,
            Control::Alpha,
            Control::Cancel,
            Control::Apply,
        ]);
        controls
    }

    #[test]
    fn every_control_has_one_rect_inside_the_panel() {
        for scale in [1.0, 2.0, 3.0] {
            let layout = layout(scale);
            let panel = Rect::saturating(0, 0, layout.width, layout.height);
            assert_eq!(layout.controls.len(), every_control().len());
            for control in every_control() {
                let rect = layout
                    .rect_of(control)
                    .unwrap_or_else(|| panel_missing(control));
                assert_eq!(
                    panel.intersection(rect),
                    Some(rect),
                    "{control:?} leaves the panel"
                );
            }
            for rect in [layout.preview, layout.hex_field] {
                assert_eq!(panel.intersection(rect), Some(rect));
            }
        }
    }

    fn panel_missing(control: Control) -> Rect {
        panic!("{control:?} has no rect")
    }

    #[test]
    fn no_two_controls_overlap() {
        let layout = layout(2.0);
        for (index, (first, a)) in layout.controls.iter().enumerate() {
            for (second, b) in &layout.controls[index + 1..] {
                assert_eq!(a.intersection(*b), None, "{first:?} overlaps {second:?}");
            }
        }
    }

    #[test]
    fn rows_stack_top_to_bottom() {
        let layout = layout(2.0);
        let rect = |control| layout.rect_of(control).unwrap();
        let last_swatch = rect(Control::Swatch(PALETTE.len() - 1));
        let none = rect(Control::Clear);
        let square = rect(Control::SaturationValue);
        let hue = rect(Control::Hue);
        let alpha = rect(Control::Alpha);
        let apply = rect(Control::Apply);
        assert!(rect(Control::Back).bottom() <= i64::from(rect(Control::Swatch(0)).y));
        assert!(
            i64::from(none.y) >= last_swatch.bottom(),
            "None overlaps the swatches"
        );
        assert!(
            none.bottom() <= i64::from(square.y),
            "None overlaps the square"
        );
        assert_eq!(none.x, rect(Control::Swatch(0)).x);
        assert_eq!(
            none.width, hue.width,
            "None spans the panel like the hue strip"
        );
        assert!(i64::from(alpha.y) >= hue.bottom());
        assert!(alpha.bottom() <= i64::from(apply.y));
        assert_eq!((alpha.x, alpha.width), (hue.x, hue.width));
        assert!(
            rect(Control::Cancel).right() <= i64::from(apply.x),
            "Cancel sits left of OK"
        );
    }

    #[test]
    fn the_palette_button_sits_under_the_hex_field_clear_of_every_control() {
        for (scale, cell_width, cell_height) in [(1.0, 8, 16), (2.0, 16, 32), (1.0, 30, 60)] {
            let layout = Layout::new(Metrics {
                cell_width,
                cell_height,
                scale,
                pad_x: 20,
                pad_y: 16,
                gap: 16,
            });
            let button = layout.palette_button;
            let panel = Rect::saturating(0, 0, layout.width, layout.height);
            assert_eq!(panel.intersection(button), Some(button));
            assert!(i64::from(button.y) >= layout.hex_field.bottom());
            assert!(
                i64::from(button.width) >= PALETTE_LABEL.chars().count() as i64 * cell_width,
                "the label fits"
            );
            for (control, rect) in &layout.controls {
                assert_eq!(button.intersection(*rect), None, "overlaps {control:?}");
            }
        }
    }

    #[test]
    fn the_hex_field_fits_every_digit() {
        let metrics = Metrics {
            cell_width: 30,
            cell_height: 16,
            scale: 1.0,
            pad_x: 0,
            pad_y: 0,
            gap: 0,
        };
        let layout = Layout::new(metrics);
        assert!(i64::from(layout.hex_field.width) >= HEX_DIGITS as i64 * metrics.cell_width);
    }

    #[test]
    fn control_at_finds_what_rect_of_places() {
        let layout = layout(2.0);
        for control in every_control() {
            let rect = layout.rect_of(control).unwrap();
            let center = (
                f64::from(rect.x) + f64::from(rect.width) / 2.0,
                f64::from(rect.y) + f64::from(rect.height) / 2.0,
            );
            assert_eq!(layout.control_at(center.0, center.1), Some(control));
        }
        assert_eq!(layout.control_at(-1.0, -1.0), None);
    }

    #[test]
    fn a_panel_without_parts_drops_their_controls_and_rows() {
        let metrics = Metrics {
            cell_width: 8,
            cell_height: 16,
            scale: 2.0,
            pad_x: 20,
            pad_y: 16,
            gap: 16,
        };
        let full = Layout::new(metrics);
        let parts = Parts {
            back: false,
            clear: false,
            alpha: false,
        };
        let bare = Layout::with_parts(metrics, parts);
        assert!(bare.height < full.height);
        for control in every_control() {
            assert_eq!(
                bare.rect_of(control).is_some(),
                parts.has(control),
                "{control:?}"
            );
        }
        let panel = Rect::saturating(0, 0, bare.width, bare.height);
        for (index, (first, a)) in bare.controls.iter().enumerate() {
            assert_eq!(
                panel.intersection(*a),
                Some(*a),
                "{first:?} leaves the panel"
            );
            for (second, b) in &bare.controls[index + 1..] {
                assert_eq!(a.intersection(*b), None, "{first:?} overlaps {second:?}");
            }
        }
        let rect = |control| bare.rect_of(control).unwrap();
        assert_eq!(
            i64::from(rect(Control::Swatch(0)).y),
            metrics.pad_y,
            "no title row"
        );
        assert!(rect(Control::Hue).bottom() <= i64::from(rect(Control::Apply).y));
    }
}
