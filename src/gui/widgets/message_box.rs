//! A centered modal that says one thing and has one button under it. It
//! is not a menu: the line is a statement, not a question, and the button
//! is the only way out.

use winit::keyboard::NamedKey;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::{UiMetrics, style};
use crate::shared::widgets::modal::{draw_button, draw_modal_frame, modal_rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageBoxAction {
    /// The button was taken, by key or by click.
    Close,
    Pass,
}

pub struct MessageBox {
    message: String,
    button: String,
}

/// Where the box and its button sit.
struct Layout {
    frame: Rect,
    message: Rect,
    button: Rect,
}

impl MessageBox {
    pub fn new(message: &str, button: &str) -> Self {
        MessageBox {
            message: message.to_string(),
            button: button.to_string(),
        }
    }

    /// The box owns the keyboard while it is up. Enter and Space take the
    /// button, Escape does the same: there is nothing else to pick.
    pub fn key(&mut self, press: &KeyPress) -> MessageBoxAction {
        match press.named() {
            Some(NamedKey::Enter) | Some(NamedKey::Space) | Some(NamedKey::Escape) => {
                MessageBoxAction::Close
            }
            _ => MessageBoxAction::Pass,
        }
    }

    fn layout(&self, text: &TextRenderer, window: Rect, m: &UiMetrics) -> Layout {
        let message_width = text.measure(&self.message, m.font_size);
        let button_width =
            (text.measure(&self.button, m.font_size) + 4.0 * m.pad).max(72.0 * m.scale);
        let wanted = (message_width + 4.0 * m.pad).max(button_width + 4.0 * m.pad);
        let w = super::DIALOG_WIDTH.fit(wanted, window, m);
        let h = (m.pad * 2.0 + m.row_height + m.pad + m.row_height + m.pad * 2.0)
            .min((window.h - 2.0 * m.pad).max(m.row_height));
        let frame = modal_rect(window, w, h, m);
        let message = Rect {
            x: frame.x + m.pad,
            y: frame.y + 2.0 * m.pad,
            w: frame.w - 2.0 * m.pad,
            h: m.row_height,
        };
        let button = Rect {
            x: frame.x + (frame.w - button_width) / 2.0,
            y: message.bottom() + m.pad,
            w: button_width,
            h: m.row_height,
        };
        Layout {
            frame,
            message,
            button,
        }
    }

    /// A click on the button takes it; one anywhere else, on the box or
    /// off it, does nothing. The box goes only through its button.
    pub fn click(
        &mut self,
        text: &TextRenderer,
        x: f64,
        y: f64,
        window: Rect,
        m: &UiMetrics,
    ) -> MessageBoxAction {
        if self.layout(text, window, m).button.contains(x, y) {
            MessageBoxAction::Close
        } else {
            MessageBoxAction::Pass
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: Rect) {
        let layout = self.layout(text, window, m);
        let frame = layout.frame;
        let modal = super::modal_style();
        draw_modal_frame(canvas, frame, 1.0 * m.scale, &modal);
        let message = layout.message;
        let width = text.measure(&self.message, m.font_size);
        text.draw_text(
            canvas,
            &self.message,
            message.x + ((message.w - width) / 2.0).max(0.0),
            m.baseline_in(message.y, message.h),
            m.font_size,
            style().text,
            message,
        );
        // The one button is the focused one, and the primary one.
        draw_button(canvas, text, m, layout.button, &self.button, true, true, &modal);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::press_key as press;
    use winit::keyboard::Key;

    use super::*;

    #[test]
    fn enter_space_and_escape_take_the_button() {
        let mut modal = MessageBox::new("Done.", "OK");
        for named in [NamedKey::Enter, NamedKey::Space, NamedKey::Escape] {
            let key = Key::Named(named);
            assert_eq!(modal.key(&press(&key)), MessageBoxAction::Close);
        }
        let down = Key::Named(NamedKey::ArrowDown);
        assert_eq!(modal.key(&press(&down)), MessageBoxAction::Pass);
        let j = Key::Character("j".into());
        assert_eq!(modal.key(&press(&j)), MessageBoxAction::Pass);
    }
}
