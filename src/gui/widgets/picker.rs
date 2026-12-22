//! A centered modal that jumps to an item chosen by fuzzy-filtered name.

use winit::keyboard::NamedKey;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::text_input::{TextInput, TextInputAction};
use super::{style, UiMetrics};
use crate::shared::widgets::choice_list;
use crate::shared::widgets::modal::{draw_modal_frame, modal_rect};
use crate::labels::panes as lb;


/// Rows shown at once; the list window slides to keep the selection visible.
const MAX_VISIBLE: usize = 12;

pub struct PickerItem {
    /// Text shown and matched against.
    pub label: String,
    /// Opaque selection key handed back on submit.
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerAction {
    /// Filter text or selection changed; repaint.
    Changed,
    /// The user chose this item's key.
    Submit(String),
    Cancel,
    Pass,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerClick {
    Choose(String),
    Inside,
    Outside,
}

pub struct Picker {
    input: TextInput,
    items: Vec<PickerItem>,
    /// Indices into `items`, best match first.
    filtered: Vec<usize>,
    selected: usize,
    /// Verb on an extra row that submits the typed text itself, e.g.
    /// `add tag "ci"`. None keeps the picker choose-only.
    free_text_verb: Option<String>,
}

impl Picker {
    pub fn new(items: Vec<PickerItem>) -> Self {
        let filtered = (0..items.len()).collect();
        Picker {
            input: TextInput::new(String::new()),
            items,
            filtered,
            selected: 0,
            free_text_verb: None,
        }
    }

    pub fn with_free_text(items: Vec<PickerItem>, verb: &str) -> Self {
        Picker { free_text_verb: Some(verb.to_string()), ..Self::new(items) }
    }

    /// Every item's label, unfiltered.
    #[cfg(test)]
    pub fn item_labels(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.label.as_str()).collect()
    }

    /// The typed text as a submittable row of its own: present when free
    /// text is enabled and the text is not already an item's exact label.
    fn free_query(&self) -> Option<&str> {
        self.free_text_verb.as_ref()?;
        let query = self.input.text().trim();
        (!query.is_empty() && !self.items.iter().any(|item| item.label == query))
            .then_some(query)
    }

    /// Filtered items plus the free-text row when it applies.
    fn row_count(&self) -> usize {
        self.filtered.len() + self.free_query().is_some() as usize
    }

    fn row_label(&self, row: usize) -> String {
        match self.filtered.get(row) {
            Some(&index) => self.items[index].label.clone(),
            None => {
                let verb = self.free_text_verb.as_deref().unwrap_or_default();
                lb::free_text(verb, self.free_query().unwrap_or_default())
            }
        }
    }

    /// What choosing this row submits: an item's key, or the typed text
    /// itself on the free-text row.
    fn row_key(&self, row: usize) -> Option<String> {
        match self.filtered.get(row) {
            Some(&index) => Some(self.items[index].key.clone()),
            None => (row == self.filtered.len())
                .then(|| self.free_query())
                .flatten()
                .map(str::to_string),
        }
    }

    fn refilter(&mut self) {
        let query = self.input.text().trim().to_string();
        if query.is_empty() {
            self.filtered = (0..self.items.len()).collect();
        } else {
            let mut scored = self
                .items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    fuzzy_score(&query, &item.label).map(|score| (score, index))
                })
                .collect::<Vec<_>>();
            scored.sort();
            self.filtered = scored.into_iter().map(|(_, index)| index).collect();
        }
        self.selected = 0;
    }

    fn move_selection(&mut self, step: i64) {
        self.selected = choice_list::stepped(self.selected, step, self.row_count());
    }

    /// Rows a page moves: what the list shows, less one row kept as
    /// context across the jump.
    fn page_step(&self) -> i64 {
        (self.visible_rows() as i64 - 1).max(1)
    }

    pub fn key(&mut self, press: &KeyPress) -> PickerAction {
        match press.named() {
            Some(NamedKey::Escape) => return PickerAction::Cancel,
            Some(NamedKey::Enter) => {
                return match self.row_key(self.selected) {
                    Some(key) => PickerAction::Submit(key),
                    None => PickerAction::Pass,
                };
            }
            Some(NamedKey::ArrowDown) => {
                self.move_selection(1);
                return PickerAction::Changed;
            }
            Some(NamedKey::ArrowUp) => {
                self.move_selection(-1);
                return PickerAction::Changed;
            }
            Some(NamedKey::PageDown) => {
                self.move_selection(self.page_step());
                return PickerAction::Changed;
            }
            Some(NamedKey::PageUp) => {
                self.move_selection(-self.page_step());
                return PickerAction::Changed;
            }
            _ => {}
        }
        // List navigation wins over the input's Ctrl-P/Ctrl-N line motion,
        // which a one-line input has nothing to do with. Ctrl-K stays the
        // input's kill-to-end: Ctrl-P already moves the selection up.
        if press.ctrl && !press.cmd && !press.alt && !press.shift {
            if press.key_is('n') || press.key_is('j') {
                self.move_selection(1);
                return PickerAction::Changed;
            }
            if press.key_is('p') {
                self.move_selection(-1);
                return PickerAction::Changed;
            }
        }
        match self.input.key(press) {
            TextInputAction::Changed => {
                self.refilter();
                PickerAction::Changed
            }
            TextInputAction::Moved => PickerAction::Changed,
            // Enter/Escape are intercepted above; nothing else submits.
            TextInputAction::Submit | TextInputAction::Cancel => PickerAction::Pass,
            TextInputAction::Pass => PickerAction::Pass,
        }
    }

    fn visible_rows(&self) -> usize {
        self.row_count().clamp(1, MAX_VISIBLE)
    }

    /// The first filtered row shown, keeping the selection in view.
    fn first_visible(&self) -> usize {
        choice_list::first_visible(self.selected, self.visible_rows())
    }

    /// The modal's rect, centered in the upper part of the window.
    fn frame(&self, window: Rect, m: &UiMetrics) -> Rect {
        let w = super::DIALOG_WIDTH.of(window, m);
        let h = (m.header_height + self.visible_rows() as f64 * m.row_height)
            .min((window.h - 2.0 * m.pad).max(m.header_height));
        modal_rect(window, w, h, m)
    }

    pub fn click(&mut self, x: f64, y: f64, window: Rect, m: &UiMetrics) -> PickerClick {
        let frame = self.frame(window, m);
        if !frame.contains(x, y) {
            return PickerClick::Outside;
        }
        let content_top = frame.y + m.header_height;
        if y < content_top {
            return PickerClick::Inside;
        }
        let row = choice_list::row_under(y, content_top, m.row_height, self.first_visible());
        match self.row_key(row) {
            Some(key) => {
                self.selected = row;
                PickerClick::Choose(key)
            }
            None => PickerClick::Inside,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: Rect) {
        let frame = self.frame(window, m);
        draw_modal_frame(canvas, frame, 1.0 * m.scale, &super::modal_style());
        let header = Rect { h: m.header_height, ..frame };
        self.input.draw(canvas, text, m, header, &super::input_style());

        if self.row_count() == 0 {
            let baseline = m.baseline_in(header.bottom(), m.row_height);
            text.draw_text(
                canvas,
                lb::PICKER_NO_MATCHES,
                frame.x + m.pad,
                baseline,
                m.font_size,
                style().dim_text,
                frame,
            );
            return;
        }
        let first = self.first_visible();
        for slot in 0..self.visible_rows() {
            let row = first + slot;
            if row >= self.row_count() {
                break;
            }
            let top = header.bottom() + slot as f64 * m.row_height;
            let row_rect = Rect { x: frame.x, y: top, w: frame.w, h: m.row_height };
            let selected = row == self.selected;
            if selected {
                canvas.fill_rect(row_rect, style().selected_bg);
            }
            // The free-text row dims to read as an offer, not a match.
            let color = match (selected, self.filtered.get(row)) {
                (true, _) => style().selected_text,
                (false, Some(_)) => style().text,
                (false, None) => style().dim_text,
            };
            let baseline = m.baseline_in(top, m.row_height);
            text.draw_text(
                canvas,
                &self.row_label(row),
                frame.x + m.pad,
                baseline,
                m.font_size,
                color,
                frame,
            );
        }
    }
}

pub use crate::shared::widgets::fuzzy::fuzzy_score;

#[cfg(test)]
mod tests {
    use winit::keyboard::Key;

    use super::*;

    fn items(labels: &[&str]) -> Vec<PickerItem> {
        labels
            .iter()
            .map(|label| PickerItem { label: label.to_string(), key: format!("key:{label}") })
            .collect()
    }

    fn type_text(picker: &mut Picker, typed: &str) {
        for c in typed.chars() {
            let key = Key::Character(c.to_string().into());
            let text = c.to_string();
            picker.key(&KeyPress {
                key: &key,
                key_unmodified: None,
                text: Some(&text),
                cmd: false,
                shift: false,
                ctrl: false,
                alt: false,
            });
        }
    }

    #[test]
    fn fuzzy_match_requires_a_subsequence() {
        assert!(fuzzy_score("wrk", "Personal/Work").is_some());
        assert!(fuzzy_score("work alpha", "Personal/Work/Alpha").is_some());
        assert!(fuzzy_score("xyz", "Personal/Work").is_none());
    }

    #[test]
    fn contiguous_matches_rank_before_scattered_ones() {
        let exact = fuzzy_score("inbox", "Acme/Inbox").unwrap();
        let scattered = fuzzy_score("inbox", "Invoices/Newsbox").unwrap();
        assert!(exact < scattered);
    }

    #[test]
    fn typing_filters_and_enter_submits_the_best_match() {
        let mut picker = Picker::new(items(&["Acme/Archive", "Acme/Inbox", "Acme/Sent"]));
        type_text(&mut picker, "inb");
        let enter = Key::Named(NamedKey::Enter);
        let action = picker.key(&KeyPress {
            key: &enter,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        });
        assert_eq!(action, PickerAction::Submit("key:Acme/Inbox".into()));
    }

    #[test]
    fn the_page_keys_move_the_selection_by_a_page() {
        let labels = (0..30).map(|n| n.to_string()).collect::<Vec<_>>();
        let mut picker =
            Picker::new(items(&labels.iter().map(String::as_str).collect::<Vec<_>>()));
        let down = Key::Named(NamedKey::PageDown);
        let press = KeyPress {
            key: &down,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        };

        // Twelve rows on screen, eleven of them a page.
        picker.key(&press);
        assert_eq!(picker.selected, 11);
        let up = Key::Named(NamedKey::PageUp);
        let back = KeyPress { key: &up, ..press };
        picker.key(&back);
        assert_eq!(picker.selected, 0);
        // A page back at the top stays there.
        picker.key(&back);
        assert_eq!(picker.selected, 0);
    }

    #[test]
    fn ctrl_n_and_p_move_the_selection_within_bounds() {
        let mut picker = Picker::new(items(&["A", "B"]));
        let n = Key::Character("n".into());
        let press = KeyPress {
            key: &n,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: true,
            alt: false,
        };
        picker.key(&press);
        picker.key(&press);
        assert_eq!(picker.selected, 1);
        let p = Key::Character("p".into());
        picker.key(&KeyPress { key: &p, ..press });
        assert_eq!(picker.selected, 0);
    }

    #[test]
    fn ctrl_k_kills_to_the_end_of_the_filter_text() {
        let mut picker = Picker::new(items(&["Acme/Inbox", "Acme/Sent"]));
        type_text(&mut picker, "inbox");
        let a = Key::Character("a".into());
        let ctrl = KeyPress {
            key: &a,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: true,
            alt: false,
        };
        // Ctrl-A to the start, then Ctrl-K clears the line rather than
        // stepping the selection.
        picker.key(&ctrl);
        let k = Key::Character("k".into());
        picker.key(&KeyPress { key: &k, ..ctrl });
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.input.text(), "");
        assert_eq!(picker.filtered.len(), 2);
    }

    #[test]
    fn no_match_shows_empty_and_enter_keeps_the_picker_open() {
        let mut picker = Picker::new(items(&["Acme/Inbox"]));
        type_text(&mut picker, "zzz");
        assert!(picker.filtered.is_empty());
        let enter = Key::Named(NamedKey::Enter);
        let action = picker.key(&KeyPress {
            key: &enter,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        });
        assert_eq!(action, PickerAction::Pass);
    }

    fn enter(picker: &mut Picker) -> PickerAction {
        let enter = Key::Named(NamedKey::Enter);
        picker.key(&KeyPress {
            key: &enter,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        })
    }

    #[test]
    fn free_text_row_submits_the_typed_text_when_nothing_matches() {
        let mut picker = Picker::with_free_text(items(&["work", "store"]), "add tag");
        type_text(&mut picker, "urgent");
        assert_eq!(picker.row_count(), 1);
        assert_eq!(picker.row_label(0), "add tag \"urgent\"");
        assert_eq!(enter(&mut picker), PickerAction::Submit("urgent".into()));
    }

    #[test]
    fn free_text_row_follows_the_matches_and_is_reachable() {
        let mut picker = Picker::with_free_text(items(&["work", "store"]), "add tag");
        type_text(&mut picker, "wo");
        // Best match first; the typed text is one extra row below.
        assert_eq!(picker.row_count(), 2);
        assert_eq!(enter(&mut picker), PickerAction::Submit("key:work".into()));

        let mut picker = Picker::with_free_text(items(&["work", "store"]), "add tag");
        type_text(&mut picker, "wo");
        picker.move_selection(1);
        assert_eq!(enter(&mut picker), PickerAction::Submit("wo".into()));
    }

    #[test]
    fn free_text_row_hides_on_empty_input_and_exact_labels() {
        let mut picker = Picker::with_free_text(items(&["work"]), "add tag");
        assert_eq!(picker.row_count(), 1);
        type_text(&mut picker, "work");
        // "work" already exists; only the item row is offered.
        assert_eq!(picker.row_count(), 1);
        assert_eq!(enter(&mut picker), PickerAction::Submit("key:work".into()));
    }

    #[test]
    fn choose_only_picker_offers_no_free_text_row() {
        let mut picker = Picker::new(items(&["work"]));
        type_text(&mut picker, "urgent");
        assert_eq!(picker.row_count(), 0);
        assert_eq!(enter(&mut picker), PickerAction::Pass);
    }
}
