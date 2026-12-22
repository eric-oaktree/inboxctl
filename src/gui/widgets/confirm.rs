//! A centered modal that asks a question and takes one of a few answers.
//! The choices stack as rows like the picker's matches, so the same keys
//! walk them and a click lands on the row under the pointer.

use winit::keyboard::NamedKey;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::{style, UiMetrics};
use crate::shared::widgets::choice_list;
use crate::shared::widgets::modal::{draw_modal_frame, draw_modal_header, modal_rect};

pub struct ConfirmChoice {
    /// Text shown on the row.
    pub label: String,
    /// Opaque key handed back when the row is taken.
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    /// The selection moved; repaint.
    Changed,
    Choose(String),
    Cancel,
    Pass,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmClick {
    Choose(String),
    Inside,
    Outside,
}

pub struct Confirm {
    question: String,
    choices: Vec<ConfirmChoice>,
    selected: usize,
}

impl Confirm {
    pub fn new(question: &str, choices: Vec<ConfirmChoice>) -> Self {
        Confirm { question: question.to_string(), choices, selected: 0 }
    }

    #[cfg(test)]
    pub fn choice_labels(&self) -> Vec<&str> {
        self.choices.iter().map(|choice| choice.label.as_str()).collect()
    }

    fn move_selection(&mut self, step: i64) {
        self.selected = choice_list::stepped(self.selected, step, self.choices.len());
    }

    fn choice_key(&self, row: usize) -> Option<String> {
        self.choices.get(row).map(|choice| choice.key.clone())
    }

    /// The modal owns the keyboard while it is up: the answers are walked
    /// with the list keys, Enter takes the selected one and Escape leaves
    /// the message as it was.
    pub fn key(&mut self, press: &KeyPress) -> ConfirmAction {
        match press.named() {
            Some(NamedKey::Escape) => return ConfirmAction::Cancel,
            Some(NamedKey::Enter) => {
                return match self.choice_key(self.selected) {
                    Some(key) => ConfirmAction::Choose(key),
                    None => ConfirmAction::Pass,
                };
            }
            Some(NamedKey::ArrowDown) | Some(NamedKey::ArrowRight) => {
                self.move_selection(1);
                return ConfirmAction::Changed;
            }
            Some(NamedKey::ArrowUp) | Some(NamedKey::ArrowLeft) => {
                self.move_selection(-1);
                return ConfirmAction::Changed;
            }
            Some(NamedKey::Tab) => {
                let step = if press.shift { -1 } else { 1 };
                self.move_selection(step);
                return ConfirmAction::Changed;
            }
            _ => {}
        }
        // The modal takes no text, so j and k walk the answers the way
        // they walk the message list.
        if press.plain() && !press.shift {
            if press.key_is('j') {
                self.move_selection(1);
                return ConfirmAction::Changed;
            }
            if press.key_is('k') {
                self.move_selection(-1);
                return ConfirmAction::Changed;
            }
        }
        if press.ctrl && !press.cmd && !press.alt && !press.shift {
            if press.key_is('n') {
                self.move_selection(1);
                return ConfirmAction::Changed;
            }
            if press.key_is('p') {
                self.move_selection(-1);
                return ConfirmAction::Changed;
            }
        }
        ConfirmAction::Pass
    }

    /// The modal's rect, centered in the upper part of the window like the
    /// picker's.
    fn frame(&self, window: Rect, m: &UiMetrics) -> Rect {
        let w = super::DIALOG_WIDTH.of(window, m);
        let h = (m.header_height + self.choices.len() as f64 * m.row_height)
            .min((window.h - 2.0 * m.pad).max(m.header_height));
        modal_rect(window, w, h, m)
    }

    pub fn click(&mut self, x: f64, y: f64, window: Rect, m: &UiMetrics) -> ConfirmClick {
        let frame = self.frame(window, m);
        if !frame.contains(x, y) {
            return ConfirmClick::Outside;
        }
        let content_top = frame.y + m.header_height;
        if y < content_top {
            return ConfirmClick::Inside;
        }
        let row = choice_list::row_under(y, content_top, m.row_height, 0);
        match self.choice_key(row) {
            Some(key) => {
                self.selected = row;
                ConfirmClick::Choose(key)
            }
            None => ConfirmClick::Inside,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: Rect) {
        let frame = self.frame(window, m);
        let modal = super::modal_style();
        draw_modal_frame(canvas, frame, 1.0 * m.scale, &modal);
        // The question sits on the modal's title bar, so it is drawn in
        // what that bar's text is drawn in.
        let content = draw_modal_header(canvas, text, m, frame, &self.question, m.pad, &modal);
        for (row, choice) in self.choices.iter().enumerate() {
            let top = content.y + row as f64 * m.row_height;
            let row_rect = Rect { x: frame.x, y: top, w: frame.w, h: m.row_height };
            let selected = row == self.selected;
            if selected {
                canvas.fill_rect(row_rect, style().selected_bg);
            }
            let color = if selected { style().selected_text } else { style().text };
            let baseline = m.baseline_in(top, m.row_height);
            text.draw_text(
                canvas,
                &choice.label,
                frame.x + m.pad,
                baseline,
                m.font_size,
                color,
                frame,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{metrics, press_with_ctrl as press};
    use winit::keyboard::Key;

    use super::*;

    fn confirm() -> Confirm {
        Confirm::new(
            "Send this message?",
            vec![
                ConfirmChoice { label: "Send".into(), key: "send".into() },
                ConfirmChoice { label: "Cancel".into(), key: "cancel".into() },
            ],
        )
    }

    #[test]
    fn enter_takes_the_selected_answer_and_escape_takes_none() {
        let mut modal = confirm();
        let enter = Key::Named(NamedKey::Enter);
        assert_eq!(modal.key(&press(&enter, false)), ConfirmAction::Choose("send".into()));

        let down = Key::Named(NamedKey::ArrowDown);
        assert_eq!(modal.key(&press(&down, false)), ConfirmAction::Changed);
        assert_eq!(modal.key(&press(&enter, false)), ConfirmAction::Choose("cancel".into()));

        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(modal.key(&press(&escape, false)), ConfirmAction::Cancel);
    }

    #[test]
    fn the_selection_walks_with_the_list_keys_and_stops_at_the_ends() {
        let mut modal = confirm();
        let n = Key::Character("n".into());
        let p = Key::Character("p".into());
        modal.key(&press(&n, true));
        modal.key(&press(&n, true));
        assert_eq!(modal.selected, modal.choices.len() - 1);
        modal.key(&press(&p, true));
        modal.key(&press(&p, true));
        assert_eq!(modal.selected, 0);
    }

    #[test]
    fn j_and_k_walk_the_answers_like_the_arrows() {
        let mut modal = confirm();
        let j = Key::Character("j".into());
        let k = Key::Character("k".into());
        assert_eq!(modal.key(&press(&j, false)), ConfirmAction::Changed);
        assert_eq!(modal.selected, 1);
        assert_eq!(modal.key(&press(&k, false)), ConfirmAction::Changed);
        assert_eq!(modal.selected, 0);
        // With Control held they are not list keys.
        assert_eq!(modal.key(&press(&j, true)), ConfirmAction::Pass);
        assert_eq!(modal.selected, 0);
    }

    #[test]
    fn a_click_takes_the_answer_under_it_and_misses_land_outside() {
        let mut modal = confirm();
        let m = metrics();
        let window = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let frame = modal.frame(window, &m);
        let second = frame.y + m.header_height + m.row_height + 1.0;
        assert_eq!(
            modal.click(frame.x + 4.0, second, window, &m),
            ConfirmClick::Choose("cancel".into())
        );
        // The question itself is not an answer, and the window around the
        // modal dismisses it.
        assert_eq!(
            modal.click(frame.x + 4.0, frame.y + 1.0, window, &m),
            ConfirmClick::Inside
        );
        assert_eq!(modal.click(frame.x - 4.0, frame.y - 4.0, window, &m), ConfirmClick::Outside);
    }
}
