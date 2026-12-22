//! The four panes every arrangement is made of, drawn the one way both
//! the window and the UI benchmark draw them, so the benchmark times the
//! frame the reader sees and not a copy of it.

use crate::settings::layout_spec::Pane;

use super::draw::{Canvas, Rect};
use super::font::TextRenderer;
use super::scope::SidebarFocus;
use super::widgets::body::BodyView;
use super::widgets::messages_list::MessagesList;
use super::widgets::text_input::TextInput;
use super::widgets::tree::TreeView;
use super::widgets::{UiMetrics, input_style};

pub(crate) struct FixedPanes<'a> {
    pub(crate) folders: &'a mut TreeView,
    pub(crate) tags: &'a mut TreeView,
    pub(crate) messages: &'a mut MessagesList,
    pub(crate) body: &'a mut BodyView,
    /// The `/` search line, drawn over the message list's title while open.
    pub(crate) search_input: Option<&'a TextInput>,
    /// Where the line stops short of a button in the title bar.
    pub(crate) search_end: Option<f64>,
    /// False while that button has the keyboard, which leaves the line
    /// without a cursor.
    pub(crate) search_has_keys: bool,
    pub(crate) focus: SidebarFocus,
}

impl FixedPanes<'_> {
    /// Draws one pane into `rect`. For the message pane, answers where the
    /// native HTML view belongs when the body wants one.
    pub(crate) fn draw(
        &mut self,
        pane: Pane,
        rect: Rect,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
    ) -> Option<Rect> {
        match pane {
            Pane::Folders => self.folders.draw(canvas, text, m, rect, self.focus == SidebarFocus::Folders),
            Pane::Tags => self.tags.draw(canvas, text, m, rect, self.focus == SidebarFocus::Tags),
            Pane::MessageList => {
                self.messages.draw(canvas, text, m, rect);
                if let Some(input) = self.search_input {
                    let header = Rect { h: m.header_height, ..rect };
                    let mut style = input_style();
                    if !self.search_has_keys {
                        style.cursor_bg = style.field_bg;
                        style.cursor_text = style.text;
                    }
                    canvas.fill_rect(header, style.field_bg);
                    let end = self.search_end.unwrap_or(header.right());
                    let line = Rect { w: (end - header.x).max(0.0), ..header };
                    input.draw(canvas, text, m, line, &style);
                }
            }
            Pane::Message => return self.body.draw(canvas, text, m, rect),
        }
        None
    }
}
