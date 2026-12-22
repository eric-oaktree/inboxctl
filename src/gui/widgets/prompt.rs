//! A centered modal holding one line of text: a title says what the line
//! is, the line opens on a value the caller supplies, and Enter hands it
//! back. The frame is the picker's, so the two modals sit in the same
//! place and take the same keys.

use winit::keyboard::NamedKey;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::text_input::{TextInput, TextInputAction};
use super::UiMetrics;
use crate::shared::widgets::modal::{draw_modal_frame, draw_modal_header, modal_rect};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAction {
    /// The line changed; repaint.
    Changed,
    /// The user submitted this text.
    Submit(String),
    Cancel,
    Pass,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptClick {
    Inside,
    Outside,
}

pub struct Prompt {
    title: String,
    input: TextInput,
}

impl Prompt {
    pub fn new(title: &str, value: String) -> Self {
        Prompt { title: title.to_string(), input: TextInput::new(value) }
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        self.input.text()
    }

    /// The modal owns the keyboard while it is up: Enter submits the line,
    /// Escape clears a written one and leaves an empty one.
    pub fn key(&mut self, press: &KeyPress) -> PromptAction {
        if press.named() == Some(NamedKey::Enter) {
            return PromptAction::Submit(self.input.text().to_string());
        }
        match self.input.key(press) {
            TextInputAction::Changed | TextInputAction::Moved => PromptAction::Changed,
            TextInputAction::Cancel => PromptAction::Cancel,
            // Enter is answered above, so the input never reports one.
            TextInputAction::Submit | TextInputAction::Pass => PromptAction::Pass,
        }
    }

    /// The modal's rect, centered in the upper part of the window like the
    /// picker's.
    fn frame(&self, window: Rect, m: &UiMetrics) -> Rect {
        let w = super::DIALOG_WIDTH.of(window, m);
        let h = (m.header_height + m.row_height).min((window.h - 2.0 * m.pad).max(m.header_height));
        modal_rect(window, w, h, m)
    }

    /// A click on the modal keeps it up; the window around it dismisses it.
    pub fn click(&mut self, x: f64, y: f64, window: Rect, m: &UiMetrics) -> PromptClick {
        if self.frame(window, m).contains(x, y) {
            PromptClick::Inside
        } else {
            PromptClick::Outside
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: Rect) {
        let frame = self.frame(window, m);
        let modal = super::modal_style();
        draw_modal_frame(canvas, frame, 1.0 * m.scale, &modal);
        let content = draw_modal_header(canvas, text, m, frame, &self.title, m.pad, &modal);
        let line = Rect { h: m.row_height, ..content };
        self.input.draw(canvas, text, m, line, &super::input_style());
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{metrics, press};
    use winit::keyboard::Key;

    use super::*;

    #[test]
    fn the_line_opens_on_the_value_and_enter_submits_what_was_typed() {
        let mut prompt = Prompt::new("Tags", "work".to_string());
        assert_eq!(prompt.text(), "work");

        let space = Key::Character(" ".into());
        assert_eq!(prompt.key(&press(&space, Some(" "))), PromptAction::Changed);
        let minus = Key::Character("-".into());
        prompt.key(&press(&minus, Some("-")));

        let enter = Key::Named(NamedKey::Enter);
        assert_eq!(prompt.key(&press(&enter, None)), PromptAction::Submit("work -".to_string()));
    }

    #[test]
    fn escape_clears_the_line_before_it_leaves() {
        let mut prompt = Prompt::new("Tags", "work".to_string());
        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(prompt.key(&press(&escape, None)), PromptAction::Changed);
        assert_eq!(prompt.text(), "");
        assert_eq!(prompt.key(&press(&escape, None)), PromptAction::Cancel);
    }

    #[test]
    fn a_click_beside_the_modal_dismisses_it_and_one_on_it_does_not() {
        let mut prompt = Prompt::new("Tags", String::new());
        let m = metrics();
        let window = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let frame = prompt.frame(window, &m);
        assert_eq!(
            prompt.click(frame.x + 4.0, frame.y + 4.0, window, &m),
            PromptClick::Inside
        );
        assert_eq!(
            prompt.click(frame.x - 4.0, frame.y - 4.0, window, &m),
            PromptClick::Outside
        );
    }
}
