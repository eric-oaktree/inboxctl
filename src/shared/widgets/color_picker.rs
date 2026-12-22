//! A color picker over a `#rrggbb` token in an editor: a tag-style
//! palette, a saturation/value square, a hue strip, a hex field and
//! Cancel/OK.
//!
//! The model is the `color-picker` crate RACE shares: the HSV
//! conversions, the sixteen swatches, the Tab-between-sections keyboard,
//! where every control sits and the gradient fills. This module draws the
//! text, the knobs and the focus rings on this canvas, and speaks the
//! editor's events.
//!
//! The panel leaves out three of the crate's parts. There is no "None"
//! row: a token in the buffer spells some color, and clearing it would
//! leave text that no longer parses. There is no opacity strip, because a
//! `#rrggbb` token has no alpha. And there is no back arrow, because this
//! panel is opened by a click on the token rather than from a menu above
//! it. What is left of that vocabulary is Escape, which puts the token
//! back the way it was.

use std::ops::Range;

use ::color_picker::layout::{APPLY_LABEL, CANCEL_LABEL, Rect as PanelRect};
use ::color_picker::nav::{initial_focus, section_entry};
use ::color_picker::palette::PALETTE;
use ::color_picker::raster::{Surface, fill_hue_strip, fill_saturation_value_square};
use ::color_picker::{Accent, Control, Direction, Drag, Layout, Metrics, Parts, Rgb};
use ::color_picker::{ColorPicker as Model, hsv_to_rgb};

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::pane::{outline, Measure};
use super::style::style;
use super::UiMetrics;
use winit::keyboard::NamedKey;

/// The crate's parts this panel shows: the palette without its "None"
/// row, the square, the hue strip and the buttons.
const PARTS: Parts = Parts { back: false, clear: false, alpha: false };

// Panel padding and the space between its rows, in points.
const PAD: f64 = 8.0;
const GAP: f64 = 8.0;

/// What a press or a click asks of the editor holding the picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickerAction {
    /// Write this color back over the token and close.
    Commit(Color),
    /// Close, leaving the token as it was.
    Cancel,
    /// The panel changed under the pointer or the key; repaint.
    Changed,
    /// The panel wants nothing to do with this event.
    Pass,
}

fn to_rgb(color: Color) -> Rgb {
    Rgb::new(color.r, color.g, color.b)
}

fn to_color(color: Rgb) -> Color {
    Color::rgb(color.r, color.g, color.b)
}

/// The crate's layout, and where its top-left corner sits on the canvas.
struct Placed {
    layout: Layout,
    x: f64,
    y: f64,
}

impl Placed {
    fn frame(&self) -> Rect {
        Rect { x: self.x, y: self.y, w: self.layout.width as f64, h: self.layout.height as f64 }
    }

    /// `rect`, from the panel's own coordinates onto the canvas.
    fn on_canvas(&self, rect: PanelRect) -> Rect {
        Rect {
            x: self.x + f64::from(rect.x),
            y: self.y + f64::from(rect.y),
            w: f64::from(rect.width),
            h: f64::from(rect.height),
        }
    }

    fn rect(&self, control: Control) -> Rect {
        self.on_canvas(self.layout.rect_of(control).unwrap_or_default())
    }

    /// A canvas point in the panel's own coordinates.
    fn local(&self, x: f64, y: f64) -> (f64, f64) {
        (x - self.x, y - self.y)
    }
}

pub struct ColorPicker {
    /// The buffer line the token is on, and its byte range there. The
    /// editor owns the text; the picker only carries where to put the
    /// answer.
    pub row: usize,
    pub range: Range<usize>,
    /// Whether the token being replaced was written in capitals, so the
    /// answer is spelled the way the line already spells colors.
    pub uppercase: bool,
    model: Model,
    focus: Control,
    /// Top-left the panel would like, from the token that opened it; the
    /// frame is clamped into the pane from here every time it is drawn.
    anchor: (f64, f64),
}

impl ColorPicker {
    pub fn new(row: usize, range: Range<usize>, color: Color, anchor: (f64, f64)) -> Self {
        let model = Model::new(Some(Accent::opaque(to_rgb(color))), to_rgb(color)).with_parts(PARTS);
        ColorPicker {
            row,
            range,
            uppercase: false,
            // Opening on a swatch the palette already offers keeps the
            // current choice visible the moment the panel appears.
            focus: initial_focus(&model),
            model,
            anchor,
        }
    }

    pub fn uppercase(mut self, uppercase: bool) -> Self {
        self.uppercase = uppercase;
        self
    }

    /// The color the panel shows. The model is never cleared here, as the
    /// panel has no "None" row; the square's color stands in regardless.
    pub fn color(&self) -> Color {
        to_color(self.model.color.map_or_else(|| hsv_to_rgb(self.model.hsv), |accent| accent.color))
    }

    /// The `#rrggbb` the token is replaced with.
    pub fn token(&self) -> String {
        let digits = Accent::opaque(to_rgb(self.color())).digits();
        match self.uppercase {
            true => format!("#{digits}"),
            false => format!("#{}", digits.to_lowercase()),
        }
    }

    pub fn dragging(&self) -> bool {
        self.model.drag.is_some()
    }

    // ---- layout -------------------------------------------------------

    fn placed(&self, area: Rect, m: &UiMetrics, text: &dyn Measure) -> Placed {
        let points = |points: f64| (points * m.scale).round() as i64;
        // The crate sizes the hex field and the buttons in cells. The
        // widest of a digit and the labels' average letter keeps every one
        // of them inside its box in a proportional face.
        let cell_width = [("0", 1), (CANCEL_LABEL, CANCEL_LABEL.len()), (APPLY_LABEL, APPLY_LABEL.len())]
            .into_iter()
            .map(|(label, count)| text.measure_str(label, m.font_size) / count as f64)
            .fold(1.0, f64::max)
            .ceil() as i64;
        let layout = Layout::with_parts(
            Metrics {
                cell_width,
                cell_height: m.line_height.ceil() as i64,
                scale: m.scale,
                pad_x: points(PAD),
                pad_y: points(PAD),
                gap: points(GAP),
            },
            PARTS,
        );
        // The panel would like to hang below the token it belongs to; a
        // token near the pane's edge pulls it back inside instead.
        let (width, height) = (layout.width as f64, layout.height as f64);
        let x = self.anchor.0.min(area.right() - width).max(area.x).round();
        let y = self.anchor.1.min(area.bottom() - height).max(area.y).round();
        Placed { layout, x, y }
    }

    fn drag_control(drag: Drag) -> Control {
        match drag {
            Drag::SaturationValue => Control::SaturationValue,
            Drag::Hue => Control::Hue,
            Drag::Alpha => Control::Alpha,
        }
    }

    // ---- mouse --------------------------------------------------------

    pub fn click(
        &mut self,
        x: f64,
        y: f64,
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> PickerAction {
        let placed = self.placed(area, m, text);
        if !placed.frame().contains(x, y) {
            return PickerAction::Cancel;
        }
        let (x, y) = placed.local(x, y);
        match placed.layout.control_at(x, y) {
            Some(Control::Swatch(index)) => {
                self.focus = Control::Swatch(index);
                self.model.set_rgb(PALETTE[index]);
                PickerAction::Changed
            }
            Some(control @ (Control::SaturationValue | Control::Hue)) => {
                self.focus = control;
                self.model.drag = Some(match control {
                    Control::Hue => Drag::Hue,
                    _ => Drag::SaturationValue,
                });
                if let Some(rect) = placed.layout.rect_of(control) {
                    self.model.drag_to(x, y, rect);
                }
                PickerAction::Changed
            }
            Some(Control::Cancel) => PickerAction::Cancel,
            Some(Control::Apply) => PickerAction::Commit(self.color()),
            // A press on the panel's own background is still the panel's:
            // it must not reach the text underneath.
            _ => PickerAction::Changed,
        }
    }

    pub fn drag_to(
        &mut self,
        x: f64,
        y: f64,
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        let Some(drag) = self.model.drag else { return false };
        let placed = self.placed(area, m, text);
        let Some(rect) = placed.layout.rect_of(Self::drag_control(drag)) else { return false };
        let (x, y) = placed.local(x, y);
        self.model.drag_to(x, y, rect)
    }

    pub fn mouse_released(&mut self) {
        self.model.drag = None;
    }

    // ---- keyboard -----------------------------------------------------

    fn step_section(&mut self, forward: bool) {
        let section = self.model.parts.section_step(Some(self.focus), forward);
        self.focus = section_entry(section, &self.model);
    }

    /// Nudges the square or the hue strip, or moves focus off any other
    /// control. A step inside the swatch grid takes the color it lands on:
    /// the grid previews as it is walked, so the choice is visible before
    /// Enter settles it.
    fn arrow(&mut self, direction: Direction, coarse: bool) -> bool {
        if self.model.nudge(self.focus, direction, coarse) {
            return true;
        }
        let Some(next) = self.model.parts.focus_step(self.focus, direction) else { return false };
        if next == self.focus {
            return false;
        }
        self.focus = next;
        if let Control::Swatch(index) = next {
            self.model.set_rgb(PALETTE[index]);
        }
        true
    }

    fn type_hex(&mut self, character: char) -> bool {
        if !character.is_ascii_hexdigit() {
            return false;
        }
        self.model.type_hex(character);
        true
    }

    /// The picker owns the keyboard while it is up: Tab walks its
    /// sections, the arrows move inside the focused one, Enter takes the
    /// color and Escape leaves the token alone.
    pub fn key(&mut self, press: &KeyPress) -> PickerAction {
        let direction = match press.named() {
            Some(NamedKey::Escape) => return PickerAction::Cancel,
            Some(NamedKey::Enter) => {
                return match self.focus {
                    Control::Cancel => PickerAction::Cancel,
                    _ => PickerAction::Commit(self.color()),
                };
            }
            Some(NamedKey::Tab) => {
                self.step_section(!press.shift);
                return PickerAction::Changed;
            }
            Some(NamedKey::Backspace) => {
                self.model.backspace_hex();
                return PickerAction::Changed;
            }
            Some(NamedKey::ArrowLeft) => Some(Direction::Left),
            Some(NamedKey::ArrowRight) => Some(Direction::Right),
            Some(NamedKey::ArrowUp) => Some(Direction::Up),
            Some(NamedKey::ArrowDown) => Some(Direction::Down),
            _ => None,
        };
        if let Some(direction) = direction {
            return match self.arrow(direction, press.shift) {
                true => PickerAction::Changed,
                false => PickerAction::Pass,
            };
        }
        // A hex digit typed anywhere in the panel goes to the hex field;
        // six of them settle the color.
        if press.plain()
            && let Some(typed) = press.text
            && let Some(character) = typed.chars().next()
            && self.type_hex(character)
        {
            return PickerAction::Changed;
        }
        PickerAction::Pass
    }

    // ---- drawing ------------------------------------------------------

    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        area: Rect,
    ) {
        let placed = self.placed(area, m, &*text);
        let frame = placed.frame();
        let line = (m.scale).round().max(1.0);
        let color = self.color();
        canvas.fill_rect(frame, style().pane_bg);
        outline(canvas, frame, style().splitter, line);

        for (index, swatch) in PALETTE.iter().enumerate() {
            let rect = placed.rect(Control::Swatch(index));
            canvas.fill_rect(rect, to_color(*swatch));
            let chosen = color == to_color(*swatch);
            let focused = self.focus == Control::Swatch(index);
            let (ring, thickness) = match chosen || focused {
                true => (style().text, 2.0 * line),
                false => (style().splitter, line),
            };
            outline(canvas, rect, ring, thickness);
        }

        let square = placed.rect(Control::SaturationValue);
        let hue = placed.rect(Control::Hue);
        fill_gradients(canvas, &placed, self.model.hsv.h, area);
        let hsv = self.model.hsv;
        knob(
            canvas,
            Rect {
                x: square.x + f64::from(hsv.s) * square.w,
                y: square.y + f64::from(1.0 - hsv.v) * square.h,
                w: 0.0,
                h: 0.0,
            },
            5.0 * m.scale,
            line,
        );
        focus_ring(canvas, square, self.focus == Control::SaturationValue, line);

        let preview = placed.on_canvas(placed.layout.preview);
        canvas.fill_rect(preview, color);
        outline(canvas, preview, style().splitter, line);

        let hex = placed.on_canvas(placed.layout.hex_field);
        canvas.fill_rect(hex, style().field_bg);
        outline(canvas, hex, style().splitter, line);
        let shown = format!("#{}", self.model.hex);
        text.draw_text(
            canvas,
            &shown,
            hex.x + (hex.w - text.measure(&shown, m.font_size)) / 2.0,
            hex.y + (hex.h - m.line_height) / 2.0 + m.ascent,
            m.font_size,
            style().text,
            hex,
        );

        knob(
            canvas,
            Rect {
                x: hue.x + f64::from(hsv.h) / 360.0 * hue.w,
                y: hue.y + hue.h / 2.0,
                w: 0.0,
                h: hue.h,
            },
            4.0 * m.scale,
            line,
        );
        focus_ring(canvas, hue, self.focus == Control::Hue, line);

        for (control, label) in [(Control::Cancel, CANCEL_LABEL), (Control::Apply, APPLY_LABEL)] {
            let rect = placed.rect(control);
            let filled = control == Control::Apply;
            canvas.fill_rect(rect, if filled { style().selected_bg } else { style().field_bg });
            let focused = self.focus == control;
            outline(
                canvas,
                rect,
                if focused { style().text } else { style().splitter },
                if focused { 2.0 * line } else { line },
            );
            let color = if filled { style().selected_text } else { style().text };
            text.draw_text(
                canvas,
                label,
                rect.x + (rect.w - text.measure(label, m.font_size)) / 2.0,
                rect.y + (rect.h - m.line_height) / 2.0 + m.ascent,
                m.font_size,
                color,
                rect,
            );
        }
    }
}

/// The saturation/value square at `hue` and the hue strip, written
/// straight into the frame: every pixel is its own color.
fn fill_gradients(canvas: &mut Canvas, placed: &Placed, hue: f32, area: Rect) {
    let pixels = |rect: Rect| {
        PanelRect::saturating(
            rect.x.round() as i64,
            rect.y.round() as i64,
            rect.right().round() as i64 - rect.x.round() as i64,
            rect.bottom().round() as i64 - rect.y.round() as i64,
        )
    };
    let clip = pixels(area);
    let square = pixels(placed.rect(Control::SaturationValue));
    let strip = pixels(placed.rect(Control::Hue));
    let mut surface = Surface {
        pixels: &mut canvas.pixels,
        width: canvas.width as u32,
        height: canvas.height as u32,
    };
    fill_saturation_value_square(&mut surface, square, hue, clip);
    fill_hue_strip(&mut surface, strip, clip);
}

/// A dark ring inside a light one, so the knob reads on any color under
/// it. `at` carries the center in `x`/`y`; `h` is a full-height knob for
/// the hue strip, and zero for the square's square one.
fn knob(canvas: &mut Canvas, at: Rect, size: f64, line: f64) {
    let size = size.max(3.0).round();
    let height = if at.h > 0.0 { at.h + 2.0 * line } else { size };
    let rect = Rect {
        x: (at.x - size / 2.0).round(),
        y: (at.y - height / 2.0).round(),
        w: size,
        h: height,
    };
    outline(
        canvas,
        Rect {
            x: rect.x - line,
            y: rect.y - line,
            w: rect.w + 2.0 * line,
            h: rect.h + 2.0 * line,
        },
        Color::rgb(0xff, 0xff, 0xff),
        line,
    );
    outline(canvas, rect, Color::rgb(0x00, 0x00, 0x00), line);
}

/// Rings the square or the hue strip while the keyboard is aimed at it.
/// Neither has a hover fill of its own, so without this Tab would move
/// focus somewhere invisible.
fn focus_ring(canvas: &mut Canvas, rect: Rect, focused: bool, line: f64) {
    if !focused {
        return;
    }
    let width = 2.0 * line;
    outline(
        canvas,
        Rect {
            x: rect.x - width,
            y: rect.y - width,
            w: rect.w + 2.0 * width,
            h: rect.h + 2.0 * width,
        },
        style().text,
        width,
    );
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{metrics, Mono};
    use super::*;

    fn picker() -> ColorPicker {
        ColorPicker::new(0, 0..7, Color::rgb(0x33, 0x66, 0x99), (0.0, 0.0))
    }

    fn area() -> Rect {
        Rect { x: 0.0, y: 0.0, w: 800.0, h: 600.0 }
    }

    fn center(picker: &ColorPicker, control: Control) -> (f64, f64) {
        let rect = picker.placed(area(), &metrics(), &Mono).rect(control);
        (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    #[test]
    fn the_token_keeps_the_spelling_the_line_used() {
        let mut picker = picker();
        assert_eq!(picker.token(), "#336699");
        picker.uppercase = true;
        assert_eq!(picker.token(), "#336699");
        picker.model.set_rgb(Rgb::new(0xab, 0xcd, 0xef));
        assert_eq!(picker.token(), "#ABCDEF");
        picker.uppercase = false;
        assert_eq!(picker.token(), "#abcdef");
    }

    #[test]
    fn six_typed_digits_settle_the_color() {
        let mut picker = picker();
        for character in "ff8000".chars() {
            assert!(picker.type_hex(character));
        }
        assert_eq!(picker.color(), Color::rgb(0xff, 0x80, 0x00));
        // A seventh digit restarts the field: a token has no opacity.
        picker.type_hex('a');
        assert_eq!(picker.model.hex, "A");
        assert_eq!(picker.token(), "#ff8000");
        assert!(!picker.type_hex('g'));
    }

    #[test]
    fn opening_on_a_palette_color_focuses_its_swatch() {
        let on_swatch = ColorPicker::new(0, 0..7, to_color(PALETTE[5]), (0.0, 0.0));
        assert_eq!(on_swatch.focus, Control::Swatch(5));
        // A color the palette does not offer opens on the square instead.
        assert_eq!(picker().focus, Control::SaturationValue);
    }

    #[test]
    fn tab_walks_only_the_controls_the_panel_shows() {
        let mut picker = picker();
        picker.focus = Control::Swatch(0);
        for expected in [Control::SaturationValue, Control::Hue, Control::Apply, Control::Swatch(0)] {
            picker.step_section(true);
            assert_eq!(picker.focus, expected);
        }
        // Shift-Tab comes back the other way.
        picker.step_section(false);
        assert_eq!(picker.focus, Control::Apply);
    }

    #[test]
    fn walking_the_palette_takes_the_color_it_lands_on() {
        let mut picker = picker();
        picker.focus = Control::Swatch(0);
        assert!(picker.arrow(Direction::Right, false));
        assert_eq!(picker.color(), to_color(PALETTE[1]));
        // Up from the top row wraps to the bottom one: there is no "None"
        // row to land on.
        picker.focus = Control::Swatch(0);
        assert!(picker.arrow(Direction::Up, false));
        assert!(matches!(picker.focus, Control::Swatch(index) if index > 0));
        // Up and down stay on the button row.
        picker.focus = Control::Apply;
        assert!(!picker.arrow(Direction::Up, false));
        assert!(picker.arrow(Direction::Left, false));
        assert_eq!(picker.focus, Control::Cancel);
    }

    #[test]
    fn clicks_reach_the_control_under_the_pointer() {
        let (m, area) = (metrics(), area());
        let mut picker = picker();
        let (x, y) = center(&picker, Control::Swatch(3));
        assert_eq!(picker.click(x, y, area, &m, &Mono), PickerAction::Changed);
        assert_eq!(picker.color(), to_color(PALETTE[3]));

        let (x, y) = center(&picker, Control::Apply);
        assert_eq!(picker.click(x, y, area, &m, &Mono), PickerAction::Commit(to_color(PALETTE[3])));
        let (x, y) = center(&picker, Control::Cancel);
        assert_eq!(picker.click(x, y, area, &m, &Mono), PickerAction::Cancel);

        // Outside the frame closes the panel.
        let frame = picker.placed(area, &m, &Mono).frame();
        assert_eq!(picker.click(frame.right() + 5.0, 5.0, area, &m, &Mono), PickerAction::Cancel);
    }

    #[test]
    fn dragging_the_square_follows_the_pointer_until_release() {
        let (m, area) = (metrics(), area());
        let mut picker = picker();
        let (x, y) = center(&picker, Control::SaturationValue);
        picker.click(x, y, area, &m, &Mono);
        assert!(picker.dragging());
        let square = picker.placed(area, &m, &Mono).rect(Control::SaturationValue);
        // Past the top-left corner pins to white.
        assert!(picker.drag_to(square.x - 50.0, square.y - 50.0, area, &m, &Mono));
        assert_eq!(picker.color(), Color::rgb(0xff, 0xff, 0xff));
        picker.mouse_released();
        assert!(!picker.drag_to(x, y, area, &m, &Mono));
    }

    #[test]
    fn the_panel_stays_inside_the_pane() {
        let m = metrics();
        let area = Rect { x: 10.0, y: 20.0, w: 400.0, h: 400.0 };
        let picker = ColorPicker::new(0, 0..7, Color::rgb(1, 2, 3), (390.0, 410.0));
        let frame = picker.placed(area, &m, &Mono).frame();
        assert!(frame.x >= area.x && frame.right() <= area.right());
        assert!(frame.y >= area.y && frame.bottom() <= area.bottom());
    }
}
