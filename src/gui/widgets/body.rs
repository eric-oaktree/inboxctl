//! The message body pane: header lines, a separator, then the text body
//! word-wrapped to the pane. Wrapped lines are cached per (message, width)
//! so scrolling doesn't re-measure the whole text every frame.
//!
//! Messages with an HTML part render it in a native webview instead: the
//! pane draws only the headers and reports the remaining area for the
//! webview to cover (see `gui::webview`).

use std::collections::HashMap;
use std::ops::Range;

use chrono::TimeZone;

use crate::rules::display_rules::{BodyFormat, Rewrite};
use crate::rules::message_actions::{ActionButton, MessageActions, Span};
use crate::store::ShownMessage;

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::editor::Measure;
use super::file_name::elide_file_name;
use super::scrollbar::Scrollbar;
use crate::shared::widgets::wrap::{wrap_each, BreakRule};
use crate::labels::body as lb;
use super::{
    clamp_scroll, draw_pane_frame_on, draw_text_with_spans, pane_content, CharWidths, TextSpan,
    UiMetrics, style,
};

/// The label the attachment rows carry, and the name of the chip that
/// stands for all of the files at once.
const ATTACHMENTS: &str = lb::ATTACHMENTS;
const ZIPPED: &str = lb::ZIPPED;
/// Between two file names, and between the last of them and the archive.
const NAME_GAP: &str = ", ";
const ARCHIVE_GAP: &str = " · ";

/// The header labels whose rows take the second column when the pane has
/// room for one: where the message is filed and what it carries, as
/// against who sent it and what it says.
const SECONDARY_LABELS: [&str; 2] = ["Folder", "Tags"];
/// The most of the header block's width that second column takes.
const SECONDARY_SHARE: f64 = 0.4;
/// The value column the first one keeps for a split to be worth taking,
/// in characters: below this the addresses and the subject would be cut
/// short to make room for where the message is filed.
const PRIMARY_MINIMUM: f64 = 32.0;

/// What a click in the attachments row asks for: one of the files the
/// message carries, by its position in [`ShownMessage::attachments`], or
/// every one of them in a single archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saveable {
    File(usize),
    Zipped,
}

/// One clickable name in the attachments row.
struct AttachmentChip {
    label: String,
    target: Saveable,
}

impl AttachmentChip {
    /// What precedes the chip when it is not first on its row.
    fn separator(&self) -> &'static str {
        match self.target {
            Saveable::File(_) => NAME_GAP,
            Saveable::Zipped => ARCHIVE_GAP,
        }
    }
}

/// What the message's programs offered, laid out under the headers: the
/// buttons, the text they produced, and which one is running.
pub struct ActionBlock {
    /// What the message's action programs offered: the buttons drawn under
    /// the header block, and the lines they asked to show.
    offered: MessageActions,
    /// The block drawn under the buttons: what the programs sent, until a
    /// button is pressed and its command's output takes the place.
    body: Vec<Span>,
    /// The button whose command is running, drawn dimmed until it answers.
    running: Option<usize>,
    /// A block is coming for this message, so the body is held back rather
    /// than drawn and then pushed aside when it lands.
    pending: bool,
    /// Bumped whenever `action_body` is replaced. The wrap key carries it,
    /// because a pressed button changes the block under one message id,
    /// which the message-keyed body cache has no way to express.
    revision: u64,
    /// The block wrapped to the pane, the text those lines index, the color
    /// each drawn line takes, and the key they were computed for.
    wrapped: Vec<WrappedLine>,
    text: String,
    /// How each run of the block is drawn, as byte ranges into
    /// `action_text`. A run with nothing asked of it has no entry.
    runs: Vec<StyledRun>,
    wrapped_for: Option<(i64, u64, u32, u64, bool)>,
    /// Where each button was drawn, from the last layout pass.
    rects: Vec<Rect>,
    /// The button the press landed on; a release on the same one runs it.
    pressed: Option<usize>,
}

pub struct BodyView {
    pub message: Option<ShownMessage>,
    pub scroll: f64,
    pub scrollbar: Scrollbar,
    /// Address-book colors (lowercased address -> color) for the From line.
    pub address_colors: HashMap<String, Color>,
    /// Configured account display names (account id -> name), so the Folder
    /// line names the folder the way the folder tree does: under its account.
    /// Display-rule rewrite for the shown message's From/Subject lines,
    /// set by the app alongside the message.
    pub rewrite: Option<Rewrite>,
    /// Wrapped body lines and the (message id, wrap width, font size) they
    /// were computed for.
    wrapped: Vec<WrappedLine>,
    wrapped_for: Option<(i64, u64, u32)>,
    /// Byte ranges of the URLs in the body text, in order, and the message
    /// they were found in.
    links: Vec<Range<usize>>,
    links_for: Option<i64>,
    /// Selection endpoints as byte offsets into the pane's document — the
    /// header block, then the body text: the anchor set by the press and
    /// the end moved by the drag. Equal offsets mean no selection.
    selection: Option<(usize, usize)>,
    /// True while a mouse drag is extending the selection.
    selecting: bool,
    /// The link the press landed on; a release on the same link without a
    /// drag opens it.
    pressed_link: Option<usize>,
    /// HTML is the default when available; dual-format messages can switch
    /// this off with the toggle in the pane header.
    show_html: bool,
    /// Whether the config wants remote images blocked initially.
    block_images: bool,
    /// Images are still blocked for the current message; cleared by a
    /// `safe` display rule or the lb::LOAD_IMAGES button in the pane header.
    images_blocked: bool,
    /// The reader pressed lb::LOAD_IMAGES for this message, so a later
    /// rewrite must not put the button back.
    images_loaded: bool,
    /// The attachment names laid out into the value column — one entry per
    /// drawn row — and the (message, pane width, font size) the header
    /// block was laid out for.
    attachment_rows: Vec<Vec<AttachmentChip>>,
    header_layout_for: Option<(i64, u64, u32)>,
    /// How wide the second header column is, when the pane leaves room for
    /// one; `None` while every row is stacked in a single column.
    secondary_column: Option<f64>,
    /// Lines the header block takes: with two columns, the longer of them.
    header_lines: usize,
    /// The attachment name the press landed on; a release on the same one
    /// saves it.
    pressed_attachment: Option<Saveable>,
    action_block: ActionBlock,
}

impl BodyView {
    pub fn new(block_images: bool) -> Self {
        BodyView {
            message: None,
            scroll: 0.0,
            scrollbar: Scrollbar::new(),
            address_colors: HashMap::new(),
            rewrite: None,
            wrapped: Vec::new(),
            wrapped_for: None,
            links: Vec::new(),
            links_for: None,
            selection: None,
            selecting: false,
            pressed_link: None,
            show_html: false,
            block_images,
            images_blocked: false,
            images_loaded: false,
            attachment_rows: Vec::new(),
            header_layout_for: None,
            secondary_column: None,
            header_lines: 0,
            pressed_attachment: None,
            action_block: ActionBlock {
                offered: MessageActions::default(),
                body: Vec::new(),
                running: None,
                pending: false,
                revision: 0,
                wrapped: Vec::new(),
                text: String::new(),
                runs: Vec::new(),
                wrapped_for: None,
                rects: Vec::new(),
                pressed: None,
            },
        }
    }

    /// True when the press landed on the scrollbar (and was handled).
    pub fn scrollbar_pressed(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> bool {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.press(&mut self.scroll, x, y, view, height, m.scale)
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.drag(&mut self.scroll, y, view, height, m.scale);
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    /// Opens a message with its images blocked; the app applies the
    /// message's rewrite — and with it any `safe` rule — right after.
    pub fn set_message(&mut self, message: Option<ShownMessage>) {
        self.show_html = message.as_ref().is_some_and(|m| m.body_html.is_some());
        self.images_blocked = self.block_images && self.show_html;
        self.images_loaded = false;
        // The app sets the new message's rewrite after this call.
        self.rewrite = None;
        self.message = message;
        self.scroll = 0.0;
        self.wrapped_for = None;
        self.header_layout_for = None;
        self.selection = None;
        self.selecting = false;
        self.pressed_link = None;
        // The block is not cleared here. It and the body arrive from two
        // different workers for the same message, so whichever landed
        // second would otherwise wipe the first. The window decides what
        // the block holds, in `ask_for_actions`.
    }

    /// Applies the rewrite's `show text`/`show html` preference to the
    /// shown message. Called when the message is set (after its rewrite)
    /// and when a rules edit changes the preference; a version the message
    /// lacks is ignored, and the pane toggle still switches afterwards.
    pub fn apply_shown_format(&mut self) {
        let Some(message) = &self.message else { return };
        match self.rewrite.as_ref().and_then(|rewrite| rewrite.show) {
            Some(BodyFormat::Text) if message.body_text.is_some() => {
                self.show_html = false;
            }
            Some(BodyFormat::Html) if message.body_html.is_some() => {
                self.show_html = true;
            }
            _ => {}
        }
    }

    /// Applies the rewrite's `safe` action to the shown message: a match
    /// loads its images without the button. Called when the message is set
    /// (after its rewrite) and when a rules edit changes the verdict; a
    /// message the reader already unblocked by hand stays unblocked.
    pub fn apply_safe_images(&mut self) {
        if self.images_loaded {
            return;
        }
        let safe = self.rewrite.as_ref().is_some_and(|rewrite| rewrite.safe);
        let has_html = self.message.as_ref().is_some_and(|m| m.body_html.is_some());
        self.images_blocked = self.block_images && has_html && !safe;
    }

    fn has_format_toggle(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|m| m.body_text.is_some() && m.body_html.is_some())
    }

    fn format_toggle_rect(rect: Rect, m: &UiMetrics) -> Rect {
        let inset = (4.0 * m.scale).round();
        let width = (88.0 * m.scale).round().min((rect.w - m.pad * 2.0).max(0.0));
        Rect {
            x: rect.right() - m.pad - width,
            y: rect.y + inset,
            w: width,
            h: (m.header_height - inset * 2.0).max(0.0),
        }
    }

    fn has_load_images_button(&self) -> bool {
        self.images_blocked && self.html_active()
    }

    fn load_images_rect(&self, rect: Rect, m: &UiMetrics) -> Rect {
        let inset = (4.0 * m.scale).round();
        let width = (96.0 * m.scale).round().min((rect.w - m.pad * 2.0).max(0.0));
        let right = if self.has_format_toggle() {
            Self::format_toggle_rect(rect, m).x - m.pad
        } else {
            rect.right() - m.pad
        };
        Rect {
            x: right - width,
            y: rect.y + inset,
            w: width,
            h: (m.header_height - inset * 2.0).max(0.0),
        }
    }

    /// Unblocks images for the current message when the pane-header button
    /// was pressed.
    pub fn load_images_pressed(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> bool {
        if !self.has_load_images_button() || !self.load_images_rect(rect, m).contains(x, y) {
            return false;
        }
        self.images_blocked = false;
        self.images_loaded = true;
        true
    }

    /// Applies a configuration change without disturbing the shown message:
    /// turning blocking off releases the current message too, but turning it
    /// on does not re-block images the reader already allowed.
    pub fn set_block_images(&mut self, block: bool) {
        self.block_images = block;
        if !block {
            self.images_blocked = false;
            self.images_loaded = true;
        }
    }

    /// Whether the webview should still block the current message's images.
    pub fn images_blocked(&self) -> bool {
        self.images_blocked
    }

    /// Switches between the plain and HTML alternatives when the pane-header
    /// toggle was pressed.
    pub fn format_toggle_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
    ) -> bool {
        if !self.has_format_toggle() || !Self::format_toggle_rect(rect, m).contains(x, y) {
            return false;
        }
        self.toggle_format()
    }

    /// Switches between the plain and HTML alternatives. A message with
    /// one part only is left as it is, and `false` says so.
    pub fn toggle_format(&mut self) -> bool {
        if !self.has_format_toggle() {
            return false;
        }
        self.show_html = !self.show_html;
        self.scroll = 0.0;
        self.selection = None;
        self.selecting = false;
        true
    }

    /// Whether the current message renders through the webview.
    pub fn html_active(&self) -> bool {
        self.show_html && self.message.as_ref().is_some_and(|m| m.body_html.is_some())
    }

    fn draw_format_toggle(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        pane: Rect,
    ) {
        if !self.has_format_toggle() {
            return;
        }
        let toggle = Self::format_toggle_rect(pane, m);
        let half = toggle.w / 2.0;
        let text_rect = Rect { w: half, ..toggle };
        let html_rect = Rect { x: toggle.x + half, ..text_rect };
        canvas.fill_rect(toggle, style().body_bg());
        canvas.fill_rect(if self.show_html { html_rect } else { text_rect }, style().selected_bg);
        let baseline = toggle.y + (toggle.h - m.line_height) / 2.0 + m.ascent;
        for (label, segment, selected) in
            [("text", text_rect, !self.show_html), ("html", html_rect, self.show_html)]
        {
            let width = text.measure(label, m.font_size);
            text.draw_text(
                canvas,
                label,
                segment.x + (segment.w - width) / 2.0,
                baseline,
                m.font_size,
                if selected { style().selected_text } else { style().dim_text },
                segment,
            );
        }
    }

    /// Draws the button row and answers with the y the separator goes on.
    fn draw_buttons(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        content: Rect,
        top: f64,
    ) -> f64 {
        for (index, button) in self.action_block.rects.iter().enumerate() {
            if button.y + m.line_height < content.y || button.y > content.bottom() {
                continue;
            }
            let running = self.action_block.running == Some(index);
            let background = match running {
                true => style().splitter,
                false => style().selected_bg,
            };
            canvas.fill_rect(*button, background);
            let Some(offered) = self.action_block.offered.buttons.get(index) else { continue };
            let label = Self::button_label(index, offered);
            let width = text.measure(&label, m.font_size);
            text.draw_text(
                canvas,
                &label,
                button.x + (button.w - width) / 2.0,
                button.y + (button.h - m.line_height) / 2.0 + m.ascent,
                m.font_size,
                style().selected_text,
                *button,
            );
        }
        top + self.button_rows() as f64 * m.line_height
    }

    /// Draws the block where the body would be. `base` is its first byte in
    /// the document, so a selection dragged through it highlights.
    #[allow(clippy::too_many_arguments)]
    fn draw_block(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        content: Rect,
        top: f64,
        base: usize,
        selection: &Option<Range<usize>>,
    ) {
        let selection = selection
            .clone()
            .filter(|selection| selection.end > base)
            .map(|selection| selection.start.saturating_sub(base)..selection.end - base);
        let x = content.x + m.pad;
        let mut y = top;
        for line in &self.action_block.wrapped {
            if y > content.bottom() {
                break;
            }
            if y + m.line_height >= content.y {
                let run = line.text(&self.action_block.text);
                if let Some(selection) = &selection
                    && let Some((start_x, width)) = selection_span(
                        run, x, line.start, selection, true, &*text, m.font_size,
                    )
                {
                    let band = y.max(content.y);
                    canvas.fill_rect(
                        Rect {
                            x: start_x,
                            y: band,
                            w: width.min((content.right() - m.pad - start_x).max(0.0)),
                            h: ((y + m.line_height).min(content.bottom()) - band).max(0.0),
                        },
                        style().selected_bg,
                    );
                }
                self.draw_block_line(canvas, text, m, content, line, x, y);
            }
            y += m.line_height;
        }
    }

    /// Draws one wrapped line of the block, in the pieces its runs cut it
    /// into. A line the program sent as a bare string is one piece.
    #[allow(clippy::too_many_arguments)]
    fn draw_block_line(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        content: Rect,
        line: &WrappedLine,
        x: f64,
        y: f64,
    ) {
        let plain = match self.action_block.running.is_some() {
            // While a command runs, the block says so, and saying it in the
            // ordinary color would read as the answer.
            true => style().dim_text,
            false => style().text,
        };
        let baseline = y + m.ascent;
        let mut pen = x;
        let mut at = line.start;
        while at < line.end {
            // The run covering `at`, and how far its styling reaches.
            let run = self.action_block.runs.iter().find(|run| run.range.contains(&at));
            let until = match run {
                Some(run) => run.range.end.min(line.end),
                None => self
                    .action_block.runs
                    .iter()
                    .map(|run| run.range.start)
                    .filter(|start| *start > at)
                    .min()
                    .unwrap_or(line.end)
                    .min(line.end),
            };
            let piece = &self.action_block.text[at..until];
            let bold = run.is_some_and(|run| run.bold);
            if let Some(background) = run.and_then(|run| run.background) {
                let width = text.measure_weighted(piece, m.font_size, bold);
                let band = y.max(content.y);
                canvas.fill_rect(
                    Rect {
                        x: pen,
                        y: band,
                        w: width.min((content.right() - m.pad - pen).max(0.0)),
                        h: ((y + m.line_height).min(content.bottom()) - band).max(0.0),
                    },
                    background,
                );
            }
            let color = run.and_then(|run| run.color).unwrap_or(plain);
            // The renderer answers where it left the pen. Measuring a second
            // time and adding that instead lets the runs of one line drift
            // apart, because a shaped run is not the sum of its pieces.
            pen = text.draw_text_weighted(
                canvas, piece, pen, baseline, m.font_size, color, content, bold,
            );
            at = until;
        }
    }

    fn draw_load_images_button(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        pane: Rect,
    ) {
        if !self.has_load_images_button() {
            return;
        }
        let button = self.load_images_rect(pane, m);
        canvas.fill_rect(button, style().selected_bg);
        let label = lb::LOAD_IMAGES;
        let width = text.measure(label, m.font_size);
        text.draw_text(
            canvas,
            label,
            button.x + (button.w - width) / 2.0,
            button.y + (button.h - m.line_height) / 2.0 + m.ascent,
            m.font_size,
            style().selected_text,
            button,
        );
    }

    /// Where the message is stored: its server folder under the account it
    /// was synchronized from, spelled the way the folder tree spells it.
    /// `None` for a message with no server folder of its own.
    fn folder_line(&self, message: &ShownMessage) -> Option<String> {
        let path = message.imap_folder.as_deref().filter(|path| !path.is_empty())?;
        Some(match message.account.trim() {
            "" => path.to_string(),
            account => format!("{account}/{path}"),
        })
    }

    /// The header lines the message itself dictates, before the files it
    /// carries are laid out under them.
    fn message_lines(&self, message: &ShownMessage) -> Vec<(String, String)> {
        let mut lines = Vec::new();
        let from = match &message.from_name {
            Some(name) => format!("{name} <{}>", message.from_addr),
            None => message.from_addr.clone(),
        };
        lines.push(("From".to_string(), from));
        if !message.to_addrs.is_empty() {
            lines.push(("To".to_string(), message.to_addrs.clone()));
        }
        if !message.cc_addrs.is_empty() {
            lines.push(("Cc".to_string(), message.cc_addrs.clone()));
        }
        let date = chrono::Local
            .timestamp_opt(message.date, 0)
            .single()
            .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        lines.push(("Date".to_string(), date));
        lines.push(("Subject".to_string(), message.subject.clone()));
        if let Some(folder) = self.folder_line(message) {
            lines.push((lb::HEADER_FOLDER.to_string(), folder));
        }
        if !message.tags.is_empty() {
            lines.push((lb::HEADER_TAGS.to_string(), message.tags.join(", ")));
        }
        lines
    }

    /// True for a header row the reader consults rather than reads: where
    /// the message is filed and what it carries. An empty label continues
    /// the row above it, which is only ever an attachments row.
    fn is_secondary(label: &str) -> bool {
        SECONDARY_LABELS.contains(&label) || label == ATTACHMENTS || label.is_empty()
    }

    /// Where a column's values start, as a distance from its left edge: the
    /// widest label drawn in it, plus a gap.
    fn label_column<'a>(
        labels: impl Iterator<Item = &'a str>,
        text: &dyn Measure,
        m: &UiMetrics,
    ) -> f64 {
        labels.map(|label| text.measure_str(label, m.font_size)).fold(0.0f64, f64::max) + m.pad
    }

    /// The attached names as one unbroken row — the width the column that
    /// holds them would like to have.
    fn attachment_line_width(message: &ShownMessage, text: &dyn Measure, m: &UiMetrics) -> f64 {
        if message.attachments.is_empty() {
            return 0.0;
        }
        let mut line = String::new();
        for file in &message.attachments {
            if !line.is_empty() {
                line.push_str(NAME_GAP);
            }
            line.push_str(&file.file_name);
        }
        line.push_str(ARCHIVE_GAP);
        line.push_str(ZIPPED);
        text.measure_str(&line, m.font_size)
    }

    /// Lays the header block out for `content`: whether the rows saying
    /// where the message is filed take a column of their own on the right,
    /// how many lines the block takes, and the attached file names spread
    /// across the value column they end up with — as many names to a row as
    /// fit, and `Zipped` — every file at once — after the last of them.
    ///
    /// Held for the (message, pane width, font size) it was laid out for,
    /// since every draw and every hit test reads it and only those three
    /// move it.
    fn ensure_headers_for_pane(&mut self, content: Rect, text: &dyn Measure, m: &UiMetrics) {
        let Some(message) = &self.message else {
            self.attachment_rows.clear();
            self.header_layout_for = None;
            self.secondary_column = None;
            self.header_lines = 0;
            return;
        };
        let key = (message.id, content.w.max(0.0) as u64, m.font_size.to_bits());
        if self.header_layout_for == Some(key) {
            return;
        }
        self.header_layout_for = Some(key);
        self.attachment_rows.clear();

        let lines = self.message_lines(message);
        let carried = !message.attachments.is_empty();
        let available = (content.w - m.pad * 2.0).max(m.font_size as f64);
        let side = |secondary: bool| {
            lines.iter().filter(move |(label, _)| Self::is_secondary(label) == secondary)
        };
        let labels = |secondary: bool| {
            Self::label_column(
                side(secondary)
                    .map(|(label, _)| label.as_str())
                    .chain((carried && secondary).then_some(ATTACHMENTS)),
                text,
                m,
            )
        };
        // The second column asks for the widest thing it would draw and is
        // given at most its share of the block; the split is taken only
        // while what is left still reads as the message's own headers.
        let widest = side(true)
            .map(|(_, value)| text.measure_str(value, m.font_size))
            .fold(Self::attachment_line_width(message, text, m), f64::max);
        let column = (labels(true) + widest).min(available * SECONDARY_SHARE);
        let kept = available - column - column_gap(m);
        self.secondary_column = (side(true).next().is_some() || carried)
            .then_some(column)
            .filter(|_| {
                kept >= labels(false) + PRIMARY_MINIMUM * text.measure_str("n", m.font_size)
            });
        let read = side(false).count();
        let filed = side(true).count();
        let value_column = match self.secondary_column {
            Some(column) => column - labels(true),
            None => available - labels(false).max(labels(true)),
        }
        .max(m.font_size as f64);

        if carried {
            let chips = message
                .attachments
                .iter()
                .enumerate()
                .map(|(index, file)| AttachmentChip {
                    label: elide_file_name(&file.file_name, value_column, m.font_size, text)
                        .into_owned(),
                    target: Saveable::File(index),
                })
                .chain(std::iter::once(AttachmentChip {
                    label: ZIPPED.to_string(),
                    target: Saveable::Zipped,
                }));
            let mut row: Vec<AttachmentChip> = Vec::new();
            let mut width = 0.0;
            for chip in chips {
                let label = text.measure_str(&chip.label, m.font_size);
                let gap = text.measure_str(chip.separator(), m.font_size);
                // A name too wide for the column was cut to fit it, so it
                // takes a row of its own.
                if !row.is_empty() && width + gap + label > value_column {
                    self.attachment_rows.push(std::mem::take(&mut row));
                    width = label;
                } else if row.is_empty() {
                    width = label;
                } else {
                    width += gap + label;
                }
                row.push(chip);
            }
            if !row.is_empty() {
                self.attachment_rows.push(row);
            }
        }

        let filed = filed + self.attachment_rows.len();
        self.header_lines = match self.secondary_column {
            Some(_) => read.max(filed),
            None => read + filed,
        };
    }

    /// One laid-out row as it is drawn — the names run together with their
    /// separators — and where each name sits inside it.
    fn attachment_row_text(row: &[AttachmentChip]) -> (String, Vec<(Range<usize>, Saveable)>) {
        let mut value = String::new();
        let mut chips = Vec::new();
        for chip in row {
            if !value.is_empty() {
                value.push_str(chip.separator());
            }
            let start = value.len();
            value.push_str(&chip.label);
            chips.push((start..value.len(), chip.target));
        }
        (value, chips)
    }

    /// The header lines as they are drawn. Display rules restyle the
    /// message list, not this pane: every line carries the value the
    /// message itself has, so a selection copies the header behind it.
    fn shown_headers(&self) -> Vec<HeaderRow> {
        let Some(message) = &self.message else { return Vec::new() };
        let mut rows: Vec<HeaderRow> = self
            .message_lines(message)
            .into_iter()
            .map(|(label, value)| HeaderRow {
                from: label == "From",
                secondary: Self::is_secondary(&label),
                label,
                value,
                spans: Vec::new(),
                chips: Vec::new(),
            })
            .collect();
        // The files the message carries: the first row takes the label,
        // the rows the names spilled onto continue under it.
        for (line, row) in self.attachment_rows.iter().enumerate() {
            let (value, chips) = Self::attachment_row_text(row);
            let spans = chips
                .iter()
                .map(|(range, _)| TextSpan {
                    start: range.start,
                    end: range.end,
                    color: Some(style().link),
                    background: None,
                })
                .collect();
            rows.push(HeaderRow {
                label: if line == 0 { ATTACHMENTS.to_string() } else { String::new() },
                value,
                secondary: true,
                from: false,
                spans,
                chips,
            });
        }
        rows
    }

    // ------------------------------------------------------- actions

    /// What the message's programs offered, replacing whatever the last
    /// message's did.
    pub fn set_actions(&mut self, actions: MessageActions) {
        self.action_block.pending = false;
        self.action_block.body = Vec::new();
        for note in &actions.notes {
            self.action_block.body.push(Span::failed(note));
            self.action_block.body.push(Span::Plain("\n".to_string()));
        }
        self.action_block.body.extend(actions.body.iter().cloned());
        self.action_block.offered = actions;
        self.action_block.running = None;
        self.bump_actions();
    }

    /// Drops the buttons and the block, for a message with no actions and
    /// for the moment before a new message's programs have answered.
    pub fn clear_actions(&mut self) {
        self.action_block.pending = false;
        self.action_block.offered = MessageActions::default();
        self.action_block.body.clear();
        self.action_block.running = None;
        self.bump_actions();
    }

    /// Marks a button's command as running, so the block says so while the
    /// reader waits.
    pub fn set_action_running(&mut self, index: usize) {
        self.action_block.running = Some(index);
        self.action_block.body = vec![Span::Plain(lb::running(
            self.action_block.offered.buttons.get(index).map_or("", |button| button.label.as_str()),
        ))];
        self.bump_actions();
    }

    /// Puts a pressed command's output in the block.
    pub fn set_action_output(&mut self, lines: Vec<Span>) {
        self.action_block.running = None;
        self.action_block.body = lines;
        self.bump_actions();
    }

    /// Says a block is on its way, so the pane holds the body back until
    /// it lands. Without this the body is drawn, then replaced a moment
    /// later, which reads as a flicker.
    pub fn expect_actions(&mut self) {
        self.action_block.offered = MessageActions::default();
        self.action_block.body.clear();
        self.action_block.running = None;
        self.action_block.pending = true;
        self.bump_actions();
    }

    /// Whether the block stands in for the message body.
    ///
    /// A program that answers with a block has rendered the message its own
    /// way, so drawing the original underneath it would show the mail
    /// twice.
    fn body_replaced(&self) -> bool {
        self.action_block.pending || !self.action_block.body.is_empty()
    }

    /// The button whose command is running, if one is.
    pub fn action_running(&self) -> Option<usize> {
        self.action_block.running
    }

    /// The buttons this message offers.
    pub fn buttons(&self) -> &[ActionButton] {
        &self.action_block.offered.buttons
    }

    fn bump_actions(&mut self) {
        self.action_block.revision = self.action_block.revision.wrapping_add(1);
        self.action_block.wrapped_for = None;
        self.action_block.rects.clear();
        self.action_block.pressed = None;
    }

    /// A button's label as it is drawn: numbered while the number reaches
    /// it, so the keyboard route is visible without opening the help.
    fn button_label(index: usize, button: &ActionButton) -> String {
        match index < 9 {
            true => format!("{} {}", index + 1, button.label),
            false => button.label.clone(),
        }
    }

    /// Lays the buttons out across the content width, wrapping to another
    /// row when the next one would cross the edge. Fills `action_rects`.
    fn ensure_action_layout(&mut self, content: Rect, text: &dyn Measure, m: &UiMetrics, top: f64) {
        self.action_block.rects.clear();
        if self.action_block.offered.buttons.is_empty() {
            return;
        }
        let left = content.x + m.pad;
        let edge = (content.right() - m.pad).max(left);
        let height = m.line_height;
        let (mut x, mut y) = (left, top);
        for (index, button) in self.action_block.offered.buttons.iter().enumerate() {
            let label = Self::button_label(index, button);
            let width = (text.measure_str(&label, m.font_size) + m.pad * 2.0).min(edge - left);
            if x > left && x + width > edge {
                x = left;
                y += height;
            }
            self.action_block.rects.push(Rect { x, y, w: width, h: height });
            x += width + m.pad;
        }
    }

    /// How many rows the buttons take at this width. Read from the rects,
    /// so the count and the drawing cannot disagree.
    fn button_rows(&self) -> usize {
        let mut rows = 0;
        let mut last: Option<f64> = None;
        for rect in &self.action_block.rects {
            if last != Some(rect.y) {
                rows += 1;
                last = Some(rect.y);
            }
        }
        rows
    }

    /// The air between the last header row and the button row. Without it
    /// the buttons sit against the subject and read as another header.
    /// Zero when the message offers no buttons.
    fn action_gap(&self, m: &UiMetrics) -> f64 {
        match self.action_block.offered.buttons.is_empty() {
            true => 0.0,
            false => m.pad,
        }
    }

    /// The block's text, one line per entry. This is what the document
    /// carries and what `action_wrapped` indexes; button labels are
    /// controls and stay out of both.
    fn build_action_text(&self) -> String {
        let mut text: String = self.action_block.body.iter().map(Span::text).collect();
        // The lines the reader sees are the newlines in the stream, so the
        // cap counts those rather than the runs.
        if let Some(limit) = self.action_limit()
            && let Some(last) = limit.checked_sub(1)
            && let Some((at, _)) = text.match_indices('\n').nth(last)
        {
            text.truncate(at);
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text
    }

    /// How many block lines the view has room for. The webview owns the
    /// scroll in the HTML view, which leaves the block no way to scroll
    /// into view, so a long one would push the message off the pane.
    fn action_limit(&self) -> Option<usize> {
        self.html_active().then_some(HTML_ACTION_LINES)
    }

    /// Wraps the block to the pane. Keyed by the revision as well as the
    /// message, because a pressed button replaces the block without the
    /// message changing.
    fn ensure_action_wrapped(&mut self, text: &dyn Measure, m: &UiMetrics, wrap_width: f64) {
        let id = self.message.as_ref().map_or(0, |message| message.id);
        let key =
            (id, wrap_width as u64, m.font_size.to_bits(), self.action_block.revision, self.html_active());
        if self.action_block.wrapped_for == Some(key) {
            return;
        }
        self.action_block.wrapped.clear();
        self.action_block.runs.clear();
        self.action_block.text = self.build_action_text();
        // The runs are byte ranges into the whole block, so wrapping moves
        // none of them: a run split across two drawn lines is drawn twice,
        // each time for the part that line holds.
        let limit = self.action_block.text.len();
        let mut at = 0;
        for span in &self.action_block.body {
            if at >= limit {
                break;
            }
            let end = (at + span.text().len()).min(limit);
            if !span.is_plain() {
                self.action_block.runs.push(StyledRun {
                    range: at..end,
                    color: span.color().map(|(r, g, b)| Color::rgb(r, g, b)),
                    background: span.background().map(|(r, g, b)| Color::rgb(r, g, b)),
                    bold: span.bold(),
                });
            }
            at = end;
        }
        let source = std::mem::take(&mut self.action_block.text);
        let mut widths = CharWidths::new(text, m.font_size);
        for line in source.lines() {
            let start = line.as_ptr() as usize - source.as_ptr() as usize;
            wrap_line(line, start, wrap_width, &mut widths, &mut self.action_block.wrapped);
        }
        self.action_block.text = source;
        self.action_block.wrapped_for = Some(key);
    }

    fn header_text(headers: &[HeaderRow]) -> String {
        let mut text = String::new();
        for row in headers {
            if !row.label.is_empty() {
                text.push_str(&row.label);
                text.push_str(": ");
            }
            text.push_str(&row.value);
            text.push('\n');
        }
        text.push('\n');
        text
    }

    /// Byte offset a header row's line starts at in the document.
    fn header_row_start(headers: &[HeaderRow], row: usize) -> usize {
        headers[..row].iter().map(HeaderRow::line_len).sum()
    }

    /// The whole pane as one string: the header block, then whatever is
    /// drawn under the rule. Selection offsets index it.
    ///
    /// What is not drawn is not selectable, so a pane showing a block
    /// copies the block and not the body it stands in for.
    fn document(&self) -> Option<String> {
        let mut document = Self::header_text(&self.shown_headers());
        match self.body_replaced() {
            true => document.push_str(&self.action_block.text),
            false => document.push_str(self.body_str()?),
        }
        Some(document)
    }

    /// Where the header rows are drawn: one column of everything, or the
    /// message's own headers on the left and where it is filed on the
    /// right, when `ensure_headers_for_pane` found room for a second one.
    fn header_layout(
        &self,
        headers: &[HeaderRow],
        content: Rect,
        text: &dyn Measure,
        m: &UiMetrics,
    ) -> HeaderLayout {
        let left = content.x + m.pad;
        let edge = (content.right() - m.pad).max(left);
        let labels = |side: Option<bool>| {
            Self::label_column(
                headers
                    .iter()
                    .filter(|row| side.is_none_or(|side| row.secondary == side))
                    .map(|row| row.label.as_str()),
                text,
                m,
            )
        };
        let Some(width) = self.secondary_column else {
            return HeaderLayout {
                columns: vec![HeaderColumn { x: left, label_width: labels(None), right: edge }],
                places: (0..headers.len()).map(|line| (0, line)).collect(),
                lines: headers.len(),
            };
        };
        let second = (edge - width).max(left);
        let columns = vec![
            HeaderColumn {
                x: left,
                label_width: labels(Some(false)),
                right: (second - column_gap(m)).max(left),
            },
            HeaderColumn { x: second, label_width: labels(Some(true)), right: edge },
        ];
        let (mut read, mut filed) = (0, 0);
        let places = headers
            .iter()
            .map(|row| {
                let line = if row.secondary { &mut filed } else { &mut read };
                *line += 1;
                (usize::from(row.secondary), *line - 1)
            })
            .collect();
        HeaderLayout { columns, places, lines: read.max(filed) }
    }

    /// The document offset a point in a header row falls on.
    fn header_offset_at(
        &self,
        headers: &[HeaderRow],
        layout: &HeaderLayout,
        row: usize,
        x: f64,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> usize {
        let header = &headers[row];
        let (column, _) = layout.place(row);
        let left = column.x;
        let values = column.x + column.label_width;
        let start = Self::header_row_start(headers, row);
        if header.label.is_empty() {
            return start + offset_in_run(&header.value, values, x, text, m.font_size);
        }
        let label_end = left + text.measure_str(&header.label, m.font_size);
        if x < label_end {
            return start + offset_in_run(&header.label, left, x, text, m.font_size);
        }
        let value_start = start + header.label.len() + 2;
        if x < values {
            // The `": "` is never drawn: the gap between the columns
            // stands in for it, and its midpoint splits the two offsets.
            return if x < (label_end + values) / 2.0 { value_start - 2 } else { value_start };
        }
        value_start + offset_in_run(&header.value, values, x, text, m.font_size)
    }

    /// The string the wrapped lines and link offsets index.
    fn body_str(&self) -> Option<&str> {
        let message = self.message.as_ref()?;
        Some(message.body_text.as_deref().unwrap_or(lb::NO_TEXT_BODY))
    }

    fn ensure_wrapped(&mut self, text: &dyn Measure, m: &UiMetrics, wrap_width: f64) {
        let Some(message) = &self.message else {
            self.wrapped.clear();
            self.links.clear();
            self.wrapped_for = None;
            self.links_for = None;
            return;
        };
        let key = (message.id, wrap_width as u64, m.font_size.to_bits());
        if self.wrapped_for == Some(key) {
            return;
        }
        self.wrapped.clear();
        let body = message.body_text.as_deref().unwrap_or(lb::NO_TEXT_BODY);
        // The links are offsets into the body, so a narrower pane or a
        // larger font does not move them: they survive every re-wrap but
        // the one that brought a new message in. Finding them is its own
        // pass over the whole text, which is what a dragged window edge
        // would otherwise pay for on every frame.
        if self.links_for != Some(message.id) {
            self.links = find_links(body);
            self.links_for = Some(message.id);
        }
        // Measuring per character rather than per word: a long body has
        // thousands of distinct words, and measuring each one shapes a
        // layout the renderer then caches — enough of them to evict every
        // layout the rest of the window draws from, so the whole message
        // switch stalls and the frames after it re-shape from scratch.
        let mut widths = CharWidths::new(text, m.font_size);
        for line in body.lines() {
            let start = line.as_ptr() as usize - body.as_ptr() as usize;
            wrap_line(line, start, wrap_width, &mut widths, &mut self.wrapped);
        }
        self.wrapped_for = Some(key);
    }

    /// Total content height, used to clamp scrolling. Only valid after
    /// `ensure_wrapped`.
    fn content_height(&self, m: &UiMetrics) -> f64 {
        if self.message.is_none() {
            return 0.0;
        }
        // headers + buttons and block + separator gap + body lines, and
        // no body lines at all when the block stands in for them.
        let lines = match self.body_replaced() {
            true => self.action_block.wrapped.len(),
            false => self.wrapped.len(),
        };
        (self.header_lines as f64 + self.button_rows() as f64 + 1.0 + lines as f64)
            * m.line_height
            + self.action_gap(m)
            + m.pad * 2.0
    }

    /// Top edge of the first wrapped body line, given the current scroll.
    fn body_top(&self, content: Rect, m: &UiMetrics) -> f64 {
        let headers = if self.message.is_some() { self.header_lines } else { 0 };
        content.y + m.pad - self.scroll
            + (headers as f64 + self.button_rows() as f64 + 1.0) * m.line_height
            + self.action_gap(m)
    }

    /// Re-wraps for the pane the mouse handlers were given, so their hit
    /// tests see the same lines the last draw did (or will).
    fn ensure_wrapped_for_pane(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let content = pane_content(rect, m);
        self.ensure_headers_for_pane(content, text, m);
        let wrap_width = (content.w - m.pad * 2.0).max(m.font_size as f64);
        // The mouse handlers and the draw have to agree on where the
        // buttons are, so both come through here.
        let top = content.y
            + m.pad
            - self.scroll
            + self.header_lines as f64 * m.line_height
            + self.action_gap(m);
        self.ensure_action_layout(content, text, m, top);
        self.ensure_action_wrapped(text, m, wrap_width);
        self.ensure_wrapped(text, m, wrap_width);
    }

    /// The document offset nearest to a point: a header row, the blank
    /// line the separator sits on, or a wrapped body line. None when there
    /// is no message.
    fn position_at(&self, x: f64, y: f64, content: Rect, m: &UiMetrics, text: &dyn Measure) -> Option<usize> {
        self.message.as_ref()?;
        let headers = self.shown_headers();
        let layout = self.header_layout(&headers, content, text, m);
        let line = (y - (content.y + m.pad - self.scroll)) / m.line_height;
        if line < 0.0 {
            return Some(0);
        }
        let line = line.floor() as usize;
        if line < layout.lines {
            // A column with no row on this line — the shorter of the two —
            // leaves the point to the column that has one.
            let column = layout.column_at(x);
            let row = layout.row_at(column, line).or_else(|| layout.row_at(1 - column, line))?;
            return Some(self.header_offset_at(&headers, &layout, row, x, m, text));
        }
        // Where the block starts: the header rows, without the blank line
        // `header_text` ends on, which the block now sits above.
        let base = Self::header_text(&headers).len();
        let buttons = self.button_rows();
        // Everything under the headers is pushed down by the air above the
        // buttons, so the rows are counted from below that gap.
        let line = (((y - (content.y + m.pad - self.scroll) - self.action_gap(m))
            / m.line_height)
            .floor()
            .max(layout.lines as f64)) as usize;
        // The button rows carry no text of their own, so a point on one
        // belongs to the end of the headers.
        if line < layout.lines + buttons {
            return Some(base - 1);
        }
        // The separator's own row is the document's blank line.
        if line == layout.lines + buttons {
            return Some(base - 1);
        }
        let row = line - layout.lines - buttons - 1;
        let (lines, source) = match self.body_replaced() {
            true => (&self.action_block.wrapped, self.action_block.text.as_str()),
            false => (&self.wrapped, self.body_str()?),
        };
        if lines.is_empty() {
            return Some(base);
        }
        let wrapped = &lines[row.min(lines.len() - 1)];
        Some(
            base + wrapped.start
                + offset_in_run(wrapped.text(source), content.x + m.pad, x, text, m.font_size),
        )
    }

    /// The link under a point, hitting only its actual glyphs: a point past
    /// the end of a line or between lines is a miss.
    fn link_at(&self, x: f64, y: f64, content: Rect, m: &UiMetrics, text: &dyn Measure) -> Option<usize> {
        if !content.contains(x, y) {
            return None;
        }
        let top = self.body_top(content, m);
        if y < top {
            return None;
        }
        let index = ((y - top) / m.line_height).floor() as usize;
        let line = self.wrapped.get(index)?;
        let body = self.body_str()?;
        let mut pen = content.x + m.pad;
        for (offset, character) in line.text(body).char_indices() {
            let advance = advance(text, character, m.font_size);
            if x < pen + advance {
                let at = line.start + offset;
                return self.links.iter().position(|link| link.contains(&at));
            }
            pen += advance;
        }
        None
    }

    /// The button under a point, if a button is drawn there.
    fn button_at(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<usize> {
        if !pane_content(rect, m).contains(x, y) {
            return None;
        }
        self.ensure_wrapped_for_pane(rect, m, text);
        self.action_block.rects.iter().position(|button| button.contains(x, y))
    }

    /// Records a press on a button. A release on the same one runs it.
    pub fn button_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        self.action_block.pressed = self.button_at(x, y, rect, m, text);
        self.action_block.pressed.is_some()
    }

    /// The button a release completes: the same one the press landed on,
    /// so a press that slid off it runs nothing.
    pub fn button_released(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<usize> {
        let pressed = self.action_block.pressed.take()?;
        (self.button_at(x, y, rect, m, text) == Some(pressed)).then_some(pressed)
    }

    /// The attachment name under a point, in the header block. Reads the
    /// same layout the draw does, so it hits the names as drawn — in the
    /// HTML view too, where the headers are all the pane draws itself.
    fn attachment_at(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<Saveable> {
        self.message.as_ref()?;
        let content = pane_content(rect, m);
        if !content.contains(x, y) {
            return None;
        }
        self.ensure_headers_for_pane(content, text, m);
        let headers = self.shown_headers();
        let layout = self.header_layout(&headers, content, text, m);
        let line = (y - (content.y + m.pad - self.scroll)) / m.line_height;
        if line < 0.0 {
            return None;
        }
        let row = layout.row_at(layout.column_at(x), line.floor() as usize)?;
        let header = &headers[row];
        if header.chips.is_empty() {
            return None;
        }
        let (column, _) = layout.place(row);
        let value_x = column.x + column.label_width;
        header
            .chips
            .iter()
            .find(|(range, _)| {
                let start = value_x + text.measure_str(&header.value[..range.start], m.font_size);
                let width = text.measure_str(&header.value[range.clone()], m.font_size);
                x >= start && x < start + width
            })
            .map(|(_, target)| *target)
    }

    /// True when the press landed on an attachment name, which the release
    /// that follows saves. A press taken here starts no selection.
    pub fn attachment_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        self.pressed_attachment = self.attachment_at(x, y, rect, m, text);
        self.pressed_attachment.is_some()
    }

    /// What the click asks to be saved: the name the press and the release
    /// both landed on.
    pub fn attachment_released(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<Saveable> {
        let pressed = self.pressed_attachment.take()?;
        (self.attachment_at(x, y, rect, m, text) == Some(pressed)).then_some(pressed)
    }

    /// The selection as an ordered byte range, None when empty.
    fn selection_range(&self) -> Option<Range<usize>> {
        let (anchor, cursor) = self.selection?;
        (anchor != cursor).then(|| anchor.min(cursor)..anchor.max(cursor))
    }

    /// Selects the whole open message — headers and body. False when there
    /// is no message, or it has no text to select.
    pub fn select_all(&mut self) -> bool {
        let Some(end) = self.document().map(|document| document.len()).filter(|len| *len > 0)
        else {
            return false;
        };
        self.selection = Some((0, end));
        true
    }

    /// The selected text, with platform line endings normalized.
    pub fn selection_text(&self) -> Option<String> {
        let range = self.selection_range()?;
        let text = self.document()?.get(range)?.to_string();
        Some(text.replace("\r\n", "\n"))
    }

    /// True while a drag is extending the selection.
    pub fn selecting(&self) -> bool {
        self.selecting
    }

    /// Anchors a selection (and remembers a pressed link) at the point.
    /// True when the press landed in the pane's text area.
    pub fn text_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        if self.html_active() {
            return false;
        }
        let content = pane_content(rect, m);
        if !content.contains(x, y) {
            return false;
        }
        self.ensure_wrapped_for_pane(rect, m, text);
        self.pressed_link = self.link_at(x, y, content, m, text);
        let Some(position) = self.position_at(x, y, content, m, text) else {
            self.selection = None;
            return false;
        };
        self.selection = Some((position, position));
        self.selecting = true;
        true
    }

    /// Extends the selection to the pointer during a drag. True when the
    /// selection changed (and a redraw is needed).
    pub fn text_dragged(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        if !self.selecting {
            return false;
        }
        let content = pane_content(rect, m);
        let Some((anchor, cursor)) = self.selection else { return false };
        let Some(position) = self.position_at(x, y, content, m, text) else { return false };
        if position == cursor {
            return false;
        }
        self.selection = Some((anchor, position));
        true
    }

    /// Ends a selection drag. A plain click (no drag) on a link returns its
    /// URL for the app to open.
    pub fn text_released(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<String> {
        let pressed = self.pressed_link.take();
        if !std::mem::take(&mut self.selecting) {
            return None;
        }
        if self.selection_range().is_some() {
            return None;
        }
        let content = pane_content(rect, m);
        let link = self.link_at(x, y, content, m, text)?;
        if pressed != Some(link) {
            return None;
        }
        let target = self.body_str()?.get(self.links.get(link)?.clone())?;
        Some(if target[..4].eq_ignore_ascii_case("www.") {
            format!("https://{target}")
        } else {
            target.to_string()
        })
    }

    /// Whether the point rests on a link (`Some(true)`) or selectable body
    /// text (`Some(false)`), for the pointer/I-beam cursor.
    pub fn hover(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> Option<bool> {
        self.message.as_ref()?;
        let content = pane_content(rect, m);
        if !content.contains(x, y) {
            return None;
        }
        if self.attachment_at(x, y, rect, m, text).is_some() {
            return Some(true);
        }
        if self.html_active() {
            return None;
        }
        self.ensure_wrapped_for_pane(rect, m, text);
        Some(self.link_at(x, y, content, m, text).is_some())
    }

    /// Draws the pane. In HTML mode only the headers are drawn and the
    /// returned rect is the area (physical pixels) the webview must cover.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) -> Option<Rect> {
        let content = draw_pane_frame_on(canvas, text, m, rect, "Message", style().body_bg());
        self.draw_format_toggle(canvas, text, m, rect);
        self.draw_load_images_button(canvas, text, m, rect);
        self.ensure_headers_for_pane(content, &*text, m);
        let Some(message) = &self.message else {
            let baseline = content.y + m.row_height / 2.0 + m.ascent / 2.0;
            text.draw_text(
                canvas,
                lb::NO_MESSAGE_SELECTED,
                content.x + m.pad,
                baseline,
                m.font_size,
                style().dim_text,
                content,
            );
            return None;
        };
        let html = self.html_active();
        let address_color = self
            .address_colors
            .get(&message.from_addr.to_ascii_lowercase())
            .copied();
        let headers = self.shown_headers();
        if html {
            // The webview scrolls the body itself; headers stay pinned.
            self.scroll = 0.0;
        } else {
            let wrap_width = (content.w - m.pad * 2.0).max(m.font_size as f64);
            self.ensure_wrapped(&*text, m, wrap_width);
            self.scroll = clamp_scroll(self.scroll, self.content_height(m), content.h);
        }

        let selection = self.selection_range();
        let layout = self.header_layout(&headers, content, &*text, m);
        let top = content.y + m.pad - self.scroll;
        let mut offset = 0;
        for (index, header) in headers.iter().enumerate() {
            let (column, line) = layout.place(index);
            let x = column.x;
            let value_x = column.x + column.label_width;
            let y = top + line as f64 * m.line_height;
            let baseline = y + m.ascent;
            if y + m.line_height >= content.y && y <= content.bottom() {
                let value_color = if header.from {
                    address_color.unwrap_or(style().text)
                } else {
                    style().text
                };
                let top_edge = y.max(content.y);
                let row = Rect {
                    x,
                    y: top_edge,
                    w: (column.right - x).max(0.0),
                    h: ((y + m.line_height).min(content.bottom()) - top_edge).max(0.0),
                };
                let band = Rect { x: value_x, w: (row.right() - value_x).max(0.0), ..row };
                if let Some(selection) = &selection {
                    let value_offset = offset + header.value_offset();
                    let runs = [
                        (&header.label, x, offset, false),
                        (&header.value, value_x, value_offset, true),
                    ];
                    for (run, run_x, run_offset, trailing) in runs {
                        let Some((start_x, width)) = selection_span(
                            run, run_x, run_offset, selection, trailing, &*text, m.font_size,
                        ) else {
                            continue;
                        };
                        canvas.fill_rect(
                            Rect { x: start_x, w: width.min((row.right() - start_x).max(0.0)), ..row },
                            style().selected_bg,
                        );
                    }
                    // The undrawn `": "` is the gap between the columns.
                    if !header.label.is_empty()
                        && selection.start < value_offset
                        && selection.end > value_offset - 2
                    {
                        let gap = x + text.measure(&header.label, m.font_size);
                        canvas.fill_rect(
                            Rect { x: gap, w: (value_x - gap).max(0.0), ..row },
                            style().selected_bg,
                        );
                    }
                }
                text.draw_text(
                    canvas,
                    &header.label,
                    x,
                    baseline,
                    m.font_size,
                    style().dim_text,
                    content,
                );
                draw_text_with_spans(
                    canvas, text, m, &header.value, &header.spans, None, value_x, baseline,
                    value_color, band, content, false,
                );
                if !header.chips.is_empty() {
                    underline_chips(canvas, text, m, header, value_x, baseline, band, content);
                }
            }
            offset += header.line_len();
        }
        let x = content.x + m.pad;
        let mut y = top + layout.lines as f64 * m.line_height + self.action_gap(m);
        // The buttons sit with the headers, above the rule. The block goes
        // below it, where the body would be, because it stands in for the
        // body rather than crowding in above it.
        self.ensure_action_layout(content, &*text, m, y);
        let wrap_width = (content.w - m.pad * 2.0).max(m.font_size as f64);
        self.ensure_action_wrapped(&*text, m, wrap_width);
        y = self.draw_buttons(canvas, text, m, content, y);
        // The blank line the separator is drawn across: a selection running
        // through it shows the one cell an empty line gets.
        if let Some(selection) = &selection
            && selection.start <= offset
            && selection.end > offset
            && y + m.line_height >= content.y
            && y <= content.bottom()
        {
            let top = y.max(content.y);
            canvas.fill_rect(
                Rect {
                    x,
                    y: top,
                    w: text.measure(" ", m.font_size),
                    h: ((y + m.line_height).min(content.bottom()) - top).max(0.0),
                },
                style().selected_bg,
            );
        }
        let separator_y = y + m.line_height / 2.0;
        if separator_y >= content.y && separator_y <= content.bottom() {
            canvas.fill_rect(
                Rect { x, y: separator_y, w: content.w - m.pad * 2.0, h: 1.0 * m.scale },
                style().splitter,
            );
        }
        y += m.line_height;
        // The block has taken the body's place, so it is drawn where the
        // body would have been and the body is not drawn at all.
        if self.body_replaced() {
            self.draw_block(canvas, text, m, content, y, offset + 1, &selection);
            return None;
        }
        if html {
            let top = y.clamp(content.y, content.bottom());
            return Some(Rect {
                x: content.x,
                y: top,
                w: content.w,
                h: (content.bottom() - top).max(0.0),
            });
        }
        // The wrapped lines carry body offsets, so the selection is read in
        // the body's own space: the header block ends one byte past the
        // blank line the loop above left `offset` on.
        let base = offset + 1;
        let selection = selection
            .filter(|selection| selection.end > base)
            .map(|selection| selection.start.saturating_sub(base)..selection.end - base);
        let body = self.body_str().unwrap_or_default();
        for line in &self.wrapped {
            if y > content.bottom() {
                break;
            }
            if y + m.line_height >= content.y {
                let text_of_line = line.text(body);
                let line_end = line.end;
                if let Some(selection) = &selection
                    && let Some((start_x, width)) = selection_span(
                        text_of_line, x, line.start, selection, true, &*text, m.font_size,
                    )
                {
                    let top = y.max(content.y);
                    canvas.fill_rect(
                        Rect {
                            x: start_x,
                            y: top,
                            w: width.min((content.right() - m.pad - start_x).max(0.0)),
                            h: ((y + m.line_height).min(content.bottom()) - top).max(0.0),
                        },
                        style().selected_bg,
                    );
                }
                let spans: Vec<TextSpan> = self
                    .links
                    .iter()
                    .filter_map(|link| {
                        let from = link.start.max(line.start);
                        let to = link.end.min(line_end);
                        (from < to).then_some(TextSpan {
                            start: from - line.start,
                            end: to - line.start,
                            color: Some(style().link),
                            background: None,
                        })
                    })
                    .collect();
                let baseline = y + m.ascent;
                for span in &spans {
                    let (from, to) = (span.start, span.end);
                    let underline_y = baseline + 2.0 * m.scale;
                    if underline_y < content.y || underline_y > content.bottom() {
                        continue;
                    }
                    let start_x = x + text.measure(&text_of_line[..from], m.font_size);
                    let width = text.measure(&text_of_line[from..to], m.font_size);
                    canvas.fill_rect(
                        Rect {
                            x: start_x,
                            y: underline_y,
                            w: width.min((content.right() - m.pad - start_x).max(0.0)),
                            h: m.scale.max(1.0),
                        },
                        style().link,
                    );
                }
                let top = y.max(content.y);
                let band = Rect {
                    x,
                    y: top,
                    w: (content.right() - m.pad - x).max(0.0),
                    h: ((y + m.line_height).min(content.bottom()) - top).max(0.0),
                };
                draw_text_with_spans(
                    canvas, text, m, text_of_line, &spans, None, x, baseline, style().text, band,
                    content, false,
                );
            }
            y += m.line_height;
        }
        self.scrollbar.draw(canvas, content, self.scroll, self.content_height(m), m.scale);
        None
    }

    pub fn scroll_by(&mut self, delta: f64, rect: Rect, m: &UiMetrics) {
        if self.html_active() {
            return;
        }
        let view = pane_content(rect, m).h;
        self.scroll = clamp_scroll(self.scroll - delta, self.content_height(m), view);
    }
}

/// Underlines the attachment names in a drawn header row, the way the
/// links in the body are underlined: a click on one takes the file. Its
/// own function, and never inlined, so the header loop every message pays
/// for stays the size it was.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn underline_chips(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    header: &HeaderRow,
    value_x: f64,
    baseline: f64,
    band: Rect,
    content: Rect,
) {
    let underline_y = baseline + 2.0 * m.scale;
    if underline_y < content.y || underline_y > content.bottom() {
        return;
    }
    for (range, _) in &header.chips {
        let start_x = value_x + text.measure(&header.value[..range.start], m.font_size);
        let width = text.measure(&header.value[range.clone()], m.font_size);
        canvas.fill_rect(
            Rect {
                x: start_x,
                y: underline_y,
                w: width.min((band.right() - start_x).max(0.0)),
                h: m.scale.max(1.0),
            },
            style().link,
        );
    }
}

/// Between the header block's two columns.
fn column_gap(m: &UiMetrics) -> f64 {
    m.pad * 3.0
}

/// One column of the header block: where its labels start, the width they
/// reserve before the values, and where the column ends.
struct HeaderColumn {
    x: f64,
    label_width: f64,
    right: f64,
}

/// The header block's geometry: its columns, and the column and line each
/// row of `shown_headers` is drawn on.
struct HeaderLayout {
    columns: Vec<HeaderColumn>,
    places: Vec<(usize, usize)>,
    /// Lines the block takes: with two columns, the longer of them.
    lines: usize,
}

impl HeaderLayout {
    /// The column a row is drawn in, and the line it takes there.
    fn place(&self, row: usize) -> (&HeaderColumn, usize) {
        let (column, line) = self.places[row];
        (&self.columns[column], line)
    }

    /// The row drawn on `line` of `column`, if a row is.
    fn row_at(&self, column: usize, line: usize) -> Option<usize> {
        self.places.iter().position(|place| *place == (column, line))
    }

    /// The column a point belongs to: the gap between them splits at its
    /// middle, so a point inside it lands on the column it is nearer.
    fn column_at(&self, x: f64) -> usize {
        match self.columns.get(1) {
            Some(second) if x >= (self.columns[0].right + second.x) / 2.0 => 1,
            _ => 0,
        }
    }
}

/// One character's advance, measured the same way whole runs are.
fn advance(text: &dyn Measure, character: char, size: f32) -> f64 {
    text.measure_str(character.encode_utf8(&mut [0; 4]), size)
}

/// One header line ready to draw: its label, the value the message has,
/// and the spans drawn in an ink of their own.
struct HeaderRow {
    label: String,
    value: String,
    /// True for a row the second column takes when there is one: where the
    /// message is filed, and the files it carries.
    secondary: bool,
    /// True for the From line, the one row the sender's own color paints.
    from: bool,
    spans: Vec<TextSpan>,
    /// The attachment names in this row's value, and what a click on each
    /// one saves. Empty for every row but the attachments'.
    chips: Vec<(Range<usize>, Saveable)>,
}

impl HeaderRow {
    /// The bytes the row takes in the document: `Label: value` and the
    /// line break after it.
    fn line_len(&self) -> usize {
        self.value_offset() + self.value.len() + 1
    }

    /// Where the row's value starts within its line. A row continuing the
    /// one above carries no label, and so no `": "` either.
    fn value_offset(&self) -> usize {
        if self.label.is_empty() { 0 } else { self.label.len() + 2 }
    }
}

/// The byte offset in a run of text drawn from `run_x` that is nearest to
/// `x`. Character midpoints decide, so the right half of a glyph lands
/// after it.
fn offset_in_run(run: &str, run_x: f64, x: f64, text: &dyn Measure, size: f32) -> usize {
    let mut pen = run_x;
    for (offset, character) in run.char_indices() {
        let advance = advance(text, character, size);
        if x < pen + advance / 2.0 {
            return offset;
        }
        pen += advance;
    }
    run.len()
}

/// Where the selection highlight sits inside one drawn run — its left edge
/// and width — or None when the run is outside the selection. The run
/// starts at byte `run_start` of the text the selection indexes; `trailing`
/// adds one cell for a selection running past the run's end, so a selected
/// line break stays visible.
fn selection_span(
    run: &str,
    run_x: f64,
    run_start: usize,
    selection: &Range<usize>,
    trailing: bool,
    text: &dyn Measure,
    size: f32,
) -> Option<(f64, f64)> {
    let run_end = run_start + run.len();
    if selection.start > run_end || selection.end < run_start {
        return None;
    }
    let from = selection.start.max(run_start) - run_start;
    let to = selection.end.min(run_end) - run_start;
    let mut width = text.measure_str(&run[from..to], size);
    if trailing && selection.end > run_end {
        width += text.measure_str(" ", size);
    }
    (width > 0.0).then(|| (run_x + text.measure_str(&run[..from], size), width))
}

/// One wrapped display line, as the byte range of the body text it shows.
/// A range rather than a copy: the offsets are what selection and link
/// hit-testing map through anyway, and a 632 KB message wraps to thousands
/// of lines that would otherwise each be an allocation.
/// One styled run of the action block, as a byte range into
/// `BodyView::action_text`.
#[derive(Debug, Clone, PartialEq)]
struct StyledRun {
    range: Range<usize>,
    color: Option<Color>,
    background: Option<Color>,
    bold: bool,
}

struct WrappedLine {
    start: usize,
    end: usize,
}

impl WrappedLine {
    /// The line's own text, cut from the body it was wrapped from.
    fn text<'a>(&self, body: &'a str) -> &'a str {
        &body[self.start..self.end]
    }
}

/// Block lines the HTML view draws before it stops. The webview scrolls
/// the body itself and the block cannot scroll with it, so the block is
/// kept short enough to leave the message visible.
const HTML_ACTION_LINES: usize = 8;

/// Greedy word wrap of one source line: breaks after the last whitespace
/// that fits, and mid-word when a word is wider than the pane on its own,
/// so nothing escapes the clip. `line_start` is the line's byte offset in
/// the body text.
fn wrap_line(
    line: &str,
    line_start: usize,
    width: f64,
    widths: &mut CharWidths,
    out: &mut Vec<WrappedLine>,
) {
    // The trailing whitespace a break lands on is dropped rather than drawn
    // into the margin, so the row ends where its last visible character does.
    wrap_each(line, width, widths, BreakRule::Whitespace, |row| {
        let start = line_start + row.start;
        out.push(WrappedLine { start, end: start + line[row].trim_end().len() });
    });
}

/// Byte ranges of the URLs in the body text, in order: whitespace-bounded
/// tokens that read as `http(s)://…` or `www.…` after shedding wrapping
/// punctuation.
pub(super) fn find_links(body: &str) -> Vec<Range<usize>> {
    let mut links = Vec::new();
    for token in body.split_whitespace() {
        let offset = token.as_ptr() as usize - body.as_ptr() as usize;
        let stripped = token.trim_start_matches(['(', '<', '[', '{', '"', '\'']);
        let lead = token.len() - stripped.len();
        let link = stripped.trim_end_matches([
            '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'',
        ]);
        let target = ["https://", "http://", "www."]
            .iter()
            .find(|scheme| {
                link.len() > scheme.len()
                    && link.is_char_boundary(scheme.len())
                    && link[..scheme.len()].eq_ignore_ascii_case(scheme)
            })
            .is_some();
        if target {
            links.push(offset + lead..offset + lead + link.len());
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::Mono;
    use std::cell::Cell;

    use super::*;

    fn message(plain: Option<&str>, html: Option<&str>) -> ShownMessage {
        ShownMessage {
            id: 1,
            account: "Work".to_string(),
            imap_folder: None,
            date: 0,
            from_name: None,
            from_addr: String::new(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            subject: String::new(),
            tags: Vec::new(),
            body_text: plain.map(str::to_string),
            body_html: html.map(str::to_string),
            reply_to: None,
            message_id: None,
            in_reply_to: None,
            references: None,
            draft: false,
            attachments: Vec::new(),
        }
    }

    fn metrics() -> UiMetrics {
        UiMetrics {
            font_size: 14.0,
            line_height: 16.0,
            ascent: 12.0,
            // The fixture's face has no line gap, so its ink fills the line box.
            ink_height: 16.0,
            scale: 1.0,
            row_height: 22.0,
            header_height: 32.0,
            pad: 8.0,
        }
    }

    /// Fixed-width measurement: every character is 8 px wide.
    /// [`Mono`] with a call counter, to keep the wrap measuring characters
    /// rather than words.
    #[derive(Default)]
    struct Counted {
        calls: Cell<usize>,
    }

    impl Measure for Counted {
        fn measure_str(&self, text: &str, size: f32) -> f64 {
            self.calls.set(self.calls.get() + 1);
            Mono.measure_str(text, size)
        }
    }

    fn wrapped_text(view: &BodyView) -> Vec<&str> {
        let body = view.body_str().unwrap_or_default();
        view.wrapped.iter().map(|line| line.text(body)).collect()
    }

    /// The default 400x400 pane: content starts at y=32, the body text
    /// (From/Date/Subject headers + separator) at y=104, x=8.
    const PANE: Rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 400.0 };

    fn text_point(col: usize, line: usize) -> (f64, f64) {
        (8.0 + col as f64 * 8.0 + 1.0, 104.0 + line as f64 * 16.0 + 8.0)
    }

    /// A header row's text: `label_width` is the widest label ("Subject",
    /// 7 characters) plus the pad, so the values start at x=72.
    fn header_point(col: usize, row: usize, value: bool) -> (f64, f64) {
        let x = if value { 72.0 } else { 8.0 };
        (x + col as f64 * 8.0 + 1.0, 40.0 + row as f64 * 16.0 + 8.0)
    }

    fn addressed(subject: &str, body: &str) -> ShownMessage {
        let mut message = message(Some(body), None);
        message.from_addr = "ann@example.com".into();
        message.subject = subject.into();
        message
    }

    #[test]
    fn a_header_value_is_selectable_text() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(addressed("Hello", "body line")));
        // The From value, dragged end to end.
        let (x, y) = header_point(0, 0, true);
        assert!(body.text_pressed(x, y, PANE, &m, &Mono));
        let (x, y) = header_point(15, 0, true);
        assert!(body.text_dragged(x, y, PANE, &m, &Mono));
        assert_eq!(body.selection_text().as_deref(), Some("ann@example.com"));

        // From the label of the Subject row through its value.
        let (x, y) = header_point(0, 2, false);
        body.text_pressed(x, y, PANE, &m, &Mono);
        let (x, y) = header_point(5, 2, true);
        body.text_dragged(x, y, PANE, &m, &Mono);
        assert_eq!(body.selection_text().as_deref(), Some("Subject: Hello"));
    }

    #[test]
    fn a_selection_runs_from_the_headers_into_the_body() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(addressed("Hello", "body line")));
        let (x, y) = header_point(0, 0, false);
        body.text_pressed(x, y, PANE, &m, &Mono);
        let (x, y) = text_point(4, 0);
        body.text_dragged(x, y, PANE, &m, &Mono);
        let selected = body.selection_text().unwrap();
        assert!(selected.starts_with("From: ann@example.com\n"), "{selected:?}");
        assert!(selected.ends_with("Subject: Hello\n\nbody"), "{selected:?}");
    }


    // ------------------------------------------------------- actions

    fn offering(labels: &[&str], block: &[&str]) -> MessageActions {
        MessageActions {
            buttons: labels
                .iter()
                .map(|label| ActionButton {
                    label: label.to_string(),
                    command: format!("run {label}"),
                })
                .collect(),
            body: block.iter().flat_map(|line| [Span::Plain(line.to_string()), Span::Plain("\n".to_string())]).collect(),
            notes: Vec::new(),
            codes: Vec::new(),
        }
    }

    /// A pane with a message and the given actions, laid out ready for the
    /// mouse handlers to be asked.
    fn with_actions(actions: MessageActions) -> (BodyView, UiMetrics) {
        let m = metrics();
        let mut body = showing(addressed("Subject", "body text"), PANE, &m);
        body.set_actions(actions);
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        (body, m)
    }

    #[test]
    fn a_button_is_numbered_while_a_digit_still_reaches_it() {
        let many: Vec<String> = (0..11).map(|index| format!("b{index}")).collect();
        let labels: Vec<&str> = many.iter().map(String::as_str).collect();
        let actions = offering(&labels, &[]);
        assert_eq!(BodyView::button_label(0, &actions.buttons[0]), "1 b0");
        assert_eq!(BodyView::button_label(8, &actions.buttons[8]), "9 b8");
        // The tenth has no digit left, so it is drawn as its bare label.
        assert_eq!(BodyView::button_label(9, &actions.buttons[9]), "b9");
    }

    #[test]
    fn buttons_stay_inside_the_pane_and_never_overlap() {
        let (body, m) = with_actions(offering(&["Retry", "Open run", "Logs", "Cancel"], &[]));
        let content = pane_content(PANE, &m);
        assert_eq!(body.action_block.rects.len(), 4);
        for rect in &body.action_block.rects {
            assert!(rect.x >= content.x, "{rect:?}");
            assert!(rect.right() <= content.right() + 0.01, "{rect:?} escapes {content:?}");
        }
        for (index, rect) in body.action_block.rects.iter().enumerate() {
            for (other, second) in body.action_block.rects.iter().enumerate() {
                if index >= other {
                    continue;
                }
                let apart = rect.right() <= second.x
                    || second.right() <= rect.x
                    || rect.y != second.y;
                assert!(apart, "{rect:?} overlaps {second:?}");
            }
        }
    }

    #[test]
    fn more_buttons_than_one_row_holds_continue_on_the_next() {
        let (narrow, _) = {
            let m = metrics();
            let pane = Rect { w: 180.0, ..PANE };
            let mut body = showing(addressed("Subject", "body"), pane, &m);
            body.set_actions(offering(&["Retry", "Open run", "Logs", "Cancel"], &[]));
            body.ensure_wrapped_for_pane(pane, &m, &Mono);
            (body, m)
        };
        assert!(narrow.button_rows() > 1, "a narrow pane wraps the buttons");
        let (wide, _) = with_actions(offering(&["Retry"], &[]));
        assert_eq!(wide.button_rows(), 1);
    }

    #[test]
    fn a_press_and_release_on_one_button_names_it() {
        let (mut body, m) = with_actions(offering(&["Retry", "Open run"], &[]));
        let second = body.action_block.rects[1];
        let (x, y) = (second.x + second.w / 2.0, second.y + second.h / 2.0);

        assert!(body.button_pressed(x, y, PANE, &m, &Mono));
        assert_eq!(body.button_released(x, y, PANE, &m, &Mono), Some(1));
    }

    #[test]
    fn a_press_that_slid_off_its_button_runs_nothing() {
        let (mut body, m) = with_actions(offering(&["Retry", "Open run"], &[]));
        let first = body.action_block.rects[0];
        let second = body.action_block.rects[1];
        assert!(body.button_pressed(first.x + 2.0, first.y + 2.0, PANE, &m, &Mono));
        let released = body.button_released(
            second.x + second.w / 2.0,
            second.y + second.h / 2.0,
            PANE,
            &m,
            &Mono,
        );
        assert_eq!(released, None, "the release has to land where the press did");
    }

    #[test]
    fn a_press_on_the_body_is_not_a_press_on_a_button() {
        let (mut body, m) = with_actions(offering(&["Retry"], &[]));
        let (x, y) = text_point(0, 0);
        assert!(!body.button_pressed(x, y + 200.0, PANE, &m, &Mono));
    }

    #[test]
    fn the_buttons_push_the_rule_down_and_nothing_else_does() {
        let m = metrics();
        let content = pane_content(PANE, &m);
        let bare = showing(addressed("Subject", "body text"), PANE, &m);
        let bare_top = bare.body_top(content, &m);

        // The block sits where the body would, so only the buttons move
        // the rule; a block on its own moves nothing.
        let (buttons, _) = with_actions(offering(&["Retry"], &["one", "two"]));
        let moved = buttons.body_top(content, &m) - bare_top;
        let gap = buttons.action_gap(&m);
        assert!(gap > 0.0, "the buttons keep clear of the headers");
        assert_eq!(moved, buttons.button_rows() as f64 * m.line_height + gap);
        assert_eq!(buttons.button_rows(), 1);

        let (block, _) = with_actions(offering(&[], &["one", "two"]));
        assert_eq!(block.body_top(content, &m), bare_top, "a block alone moves nothing");
    }

    #[test]
    fn the_buttons_keep_their_distance_from_the_subject() {
        let (body, m) = with_actions(offering(&["Retry", "Logs"], &[]));
        let content = pane_content(PANE, &m);
        let headers_end = content.y + m.pad + body.header_lines as f64 * m.line_height;
        let first = body.action_block.rects[0];
        assert!(first.y > headers_end, "{first:?} sits against the header block");
        assert_eq!(first.y - headers_end, body.action_gap(&m));
        // What the mouse is told and what is drawn come from the same
        // rects, so a press still lands on the moved button.
        let mut body = body;
        let (x, y) = (first.x + first.w / 2.0, first.y + first.h / 2.0);
        assert!(body.button_pressed(x, y, PANE, &m, &Mono));
        assert_eq!(body.button_released(x, y, PANE, &m, &Mono), Some(0));
    }

    #[test]
    fn a_message_with_no_actions_is_laid_out_as_before() {
        let m = metrics();
        let content = pane_content(PANE, &m);
        let (body, _) = with_actions(MessageActions::default());
        let mut bare = showing(addressed("Subject", "body text"), PANE, &m);
        bare.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_eq!(body.button_rows(), 0);
        assert!(body.action_block.rects.is_empty());
        assert_eq!(body.body_top(content, &m), bare.body_top(content, &m));
        assert_eq!(body.content_height(&m), bare.content_height(&m));
    }

    #[test]
    fn the_block_is_as_tall_as_its_own_lines_not_the_bodys() {
        let m = metrics();
        let mut bare = showing(addressed("Subject", "body text"), PANE, &m);
        bare.ensure_wrapped_for_pane(PANE, &m, &Mono);
        let (block, _) = with_actions(offering(&[], &["one", "two", "three"]));
        let rows = |view: &BodyView| {
            (view.content_height(&m) - m.pad * 2.0) / m.line_height
        };
        // headers + the rule + three block lines, and no body lines.
        assert_eq!(rows(&block), bare.header_lines as f64 + 1.0 + 3.0);
    }

    #[test]
    fn a_pressed_command_rewraps_the_block_under_the_same_message() {
        let (mut body, m) = with_actions(offering(&["Retry"], &["waiting"]));
        let first = body.action_block.wrapped.len();
        assert_eq!(body.action_block.text.trim(), "waiting");

        body.set_action_output(vec![
            Span::Plain("rerun queued\n".to_string()),
            Span::Plain("and a second line".to_string()),
        ]);
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_ne!(body.action_block.wrapped.len(), first, "the block re-wrapped");
        assert!(body.action_block.text.contains("rerun queued"));
        assert!(!body.action_block.text.contains("waiting"), "the old block is gone");
    }

    #[test]
    fn a_plain_line_has_no_runs_and_a_colored_one_does() {
        let m = metrics();
        let mut body = showing(addressed("Subject", "body"), PANE, &m);
        body.set_actions(MessageActions {
            buttons: Vec::new(),
            body: vec![
                Span::Plain("plain\n".to_string()),
                Span::failed("broken"),
            ],
            notes: Vec::new(),
            codes: Vec::new(),
        });
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_eq!(body.action_block.runs.len(), 1, "only the failed line asks for anything");
        let run = &body.action_block.runs[0];
        assert!(run.color.is_some());
        // The run covers the second line, past the first and its newline.
        assert_eq!(&body.action_block.text[run.range.clone()], "broken");
    }

    #[test]
    fn each_span_of_a_line_keeps_its_own_run() {
        use crate::rules::message_actions::{Span, Styled};
        let m = metrics();
        let mut body = showing(addressed("Subject", "body"), PANE, &m);
        let colored = |text: &str, color: &str| {
            Span::Styled(Styled {
                text: text.to_string(),
                color: Some(color.to_string()),
                ..Styled::default()
            })
        };
        body.set_actions(MessageActions {
            buttons: Vec::new(),
            body: vec![
                colored("hello", "red"),
                Span::Plain(" ".to_string()),
                colored("world", "blue"),
            ],
            notes: Vec::new(),
            codes: Vec::new(),
        });
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);

        assert_eq!(body.action_block.text.trim_end(), "hello world", "the runs join into one line");
        assert_eq!(body.action_block.wrapped.len(), 1, "and they are drawn as one line");
        // The space between them asked for nothing, so it has no run.
        assert_eq!(body.action_block.runs.len(), 2);
        assert_eq!(&body.action_block.text[body.action_block.runs[0].range.clone()], "hello");
        assert_eq!(&body.action_block.text[body.action_block.runs[1].range.clone()], "world");
        assert_ne!(body.action_block.runs[0].color, body.action_block.runs[1].color);
    }

    #[test]
    fn a_note_from_a_program_is_shown_above_what_it_offered() {
        let m = metrics();
        let mut body = showing(addressed("Subject", "body"), PANE, &m);
        body.set_actions(MessageActions {
            buttons: Vec::new(),
            body: vec![Span::Plain("offered".to_string())],
            notes: vec!["action `ci`: no such program".to_string()],
            codes: Vec::new(),
        });
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_eq!(body.action_block.body[0].text(), "action `ci`: no such program");
        assert!(body.action_block.body[0].color().is_some(), "a note reads as a failure");
        // The note ends its line, so what the program offered starts a new
        // one rather than running on from the complaint.
        assert!(body.action_block.text.starts_with("action `ci`: no such program\noffered"));
    }

    #[test]
    fn the_block_is_selectable_text_and_the_labels_are_not() {
        let m = metrics();
        let content = pane_content(PANE, &m);
        let (mut body, _) = with_actions(offering(&["Retry"], &["rerun queued"]));

        body.select_all();
        let all = body.selection_text().expect("a selection");
        assert!(all.contains("rerun queued"), "the block is part of the document");
        assert!(!all.contains("1 Retry"), "a button label is a control, not text");

        // A point on the block's first row lands inside the block's text.
        // It sits below the rule, where the body's first line would be.
        let block_y = body.body_top(content, &m) + 1.0;
        let at = body.position_at(content.x + m.pad + 1.0, block_y, content, &m, &Mono);
        let document = body.document().expect("a document");
        let offset = at.expect("an offset");
        assert!(document[offset..].starts_with("rerun queued"), "landed at {offset} in {document:?}");
    }

    #[test]
    fn a_block_stands_in_for_the_body_rather_than_sitting_above_it() {
        // A program that answers with a block has rendered the message its
        // own way; drawing the original underneath would show it twice.
        let (mut body, m) = with_actions(offering(&["Retry"], &["a note"]));
        assert!(body.body_replaced());

        body.select_all();
        let all = body.selection_text().expect("a selection");
        assert!(all.contains("Subject"), "the headers are still there");
        assert!(all.contains("a note"), "and the block");
        assert!(!all.contains("body text"), "the body it replaced is not copied");

        // The rows the body would have taken are not counted either.
        let _content = pane_content(PANE, &m);
        let bare = showing(addressed("Subject", "body text"), PANE, &m);
        assert!(
            body.content_height(&m) < bare.content_height(&m) + 40.0 * m.line_height,
            "the block replaces the body instead of adding to it"
        );
    }

    #[test]
    fn a_message_with_no_block_keeps_its_body() {
        let (mut body, _) = with_actions(MessageActions::default());
        assert!(!body.body_replaced());
        body.select_all();
        let all = body.selection_text().expect("a selection");
        assert!(all.contains("body text"), "nothing replaced it");
    }

    #[test]
    fn a_pending_block_holds_the_body_back_so_it_is_not_drawn_then_replaced() {
        let m = metrics();
        let mut body = showing(addressed("Subject", "body text"), PANE, &m);
        assert!(!body.body_replaced(), "no block is coming yet");

        body.expect_actions();
        assert!(body.body_replaced(), "the body waits for the block");
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        let all = body.document().expect("a document");
        assert!(!all.contains("body text"), "nothing is drawn while it waits");

        // The answer turning out empty gives the body straight back.
        body.clear_actions();
        assert!(!body.body_replaced());
        assert!(body.document().expect("a document").contains("body text"));
    }

    #[test]
    fn the_html_view_stops_the_block_before_it_pushes_the_message_away() {
        let m = metrics();
        let mut message = addressed("Subject", "body text");
        message.body_html = Some("<p>body</p>".to_string());
        let mut body = showing(message, PANE, &m);
        assert!(body.html_active(), "an HTML message opens in the HTML view");

        let many: Vec<Span> = (0..40)
            .map(|index| Span::Plain(format!("line {index}\n")))
            .collect();
        body.set_actions(MessageActions { buttons: Vec::new(), body: many, notes: Vec::new(), codes: Vec::new() });
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_eq!(body.action_block.wrapped.len(), HTML_ACTION_LINES);

        // The text view has a scrollbar, so it shows the whole block.
        body.show_html = false;
        body.ensure_wrapped_for_pane(PANE, &m, &Mono);
        assert_eq!(body.action_block.wrapped.len(), 40);
    }

    #[test]
    fn the_format_toggle_switches_a_two_part_message_and_leaves_a_one_part_one() {
        let m = metrics();
        let mut both = addressed("Subject", "body text");
        both.body_html = Some("<p>body</p>".to_string());
        let mut body = showing(both, PANE, &m);
        assert!(body.html_active());
        assert!(body.toggle_format());
        assert!(!body.html_active());
        assert!(body.toggle_format());
        assert!(body.html_active());

        let mut body = showing(addressed("Subject", "text only"), PANE, &m);
        assert!(!body.toggle_format());
        assert!(!body.html_active());

        let mut html_only = addressed("Subject", "");
        html_only.body_text = None;
        html_only.body_html = Some("<p>body</p>".to_string());
        let mut body = showing(html_only, PANE, &m);
        assert!(!body.toggle_format());
        assert!(body.html_active());
    }

    #[test]
    fn select_all_takes_the_headers_and_the_body() {
        let mut body = BodyView::new(false);
        body.set_message(Some(addressed("Hello", "body line")));
        assert!(body.select_all());
        let selected = body.selection_text().unwrap();
        assert!(selected.starts_with("From: ann@example.com\n"), "{selected:?}");
        assert!(selected.ends_with("Subject: Hello\n\nbody line"), "{selected:?}");
    }

    #[test]
    fn a_selected_header_copies_the_message_past_the_display_rules() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(addressed("Hello", "body line")));
        let mut rewrite = Rewrite::default();
        rewrite.msg.prefix = "[ad] ".into();
        body.rewrite = Some(rewrite);
        let (x, y) = header_point(0, 2, true);
        body.text_pressed(x, y, PANE, &m, &Mono);
        let (x, y) = header_point(5, 2, true);
        body.text_dragged(x, y, PANE, &m, &Mono);
        assert_eq!(body.selection_text().as_deref(), Some("Hello"));
    }

    #[test]
    fn drag_selects_body_text_across_lines() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("hello world\nsecond line"), None)));
        let (x, y) = text_point(6, 0);
        assert!(body.text_pressed(x, y, PANE, &m, &Mono));
        assert!(body.selecting());
        let (x, y) = text_point(6, 1);
        assert!(body.text_dragged(x, y, PANE, &m, &Mono));
        assert_eq!(body.selection_text().as_deref(), Some("world\nsecond"));
        assert_eq!(body.text_released(x, y, PANE, &m, &Mono), None);
        assert!(!body.selecting());
        // The selection stays for Cmd-C; the next press replaces it.
        assert_eq!(body.selection_text().as_deref(), Some("world\nsecond"));
        let (x, y) = text_point(0, 0);
        assert!(body.text_pressed(x, y, PANE, &m, &Mono));
        assert_eq!(body.selection_text(), None);
    }

    #[test]
    fn selection_copies_with_unix_line_endings() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("ab\r\ncd"), None)));
        let (x, y) = text_point(0, 0);
        body.text_pressed(x, y, PANE, &m, &Mono);
        let (x, y) = text_point(2, 1);
        body.text_dragged(x, y, PANE, &m, &Mono);
        assert_eq!(body.selection_text().as_deref(), Some("ab\ncd"));
    }

    #[test]
    fn a_click_on_a_link_opens_it_and_a_drag_only_selects() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("visit https://example.com/x. now"), None)));
        let (x, y) = text_point(8, 0);
        assert!(body.text_pressed(x, y, PANE, &m, &Mono));
        assert_eq!(
            body.text_released(x, y, PANE, &m, &Mono).as_deref(),
            Some("https://example.com/x"),
        );

        // Dragging across the link selects instead of opening.
        let (x, y) = text_point(8, 0);
        body.text_pressed(x, y, PANE, &m, &Mono);
        let (to_x, to_y) = text_point(12, 0);
        body.text_dragged(to_x, to_y, PANE, &m, &Mono);
        assert_eq!(body.text_released(to_x, to_y, PANE, &m, &Mono), None);
        assert_eq!(body.selection_text().as_deref(), Some("tps:"));

        // A click beside the link opens nothing.
        let (x, y) = text_point(1, 0);
        body.text_pressed(x, y, PANE, &m, &Mono);
        assert_eq!(body.text_released(x, y, PANE, &m, &Mono), None);
    }

    #[test]
    fn bare_www_links_open_over_https() {
        let m = metrics();
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("go (www.foo.bar) now"), None)));
        let (x, y) = text_point(4, 0);
        body.text_pressed(x, y, PANE, &m, &Mono);
        assert_eq!(
            body.text_released(x, y, PANE, &m, &Mono).as_deref(),
            Some("https://www.foo.bar"),
        );
    }

    #[test]
    fn find_links_takes_whole_urls_without_wrapping_punctuation() {
        let body = "see <https://a.example/path?q=1>, http:// nothing,\nxhttps://no and www.";
        let links: Vec<&str> =
            find_links(body).into_iter().map(|range| &body[range]).collect();
        assert_eq!(links, ["https://a.example/path?q=1"]);
    }

    #[test]
    fn wrapped_lines_remember_their_body_offsets() {
        let body = "aaa bbb  ccc";
        let mut out = Vec::new();
        // 5 chars per line: each word wraps, trailing spaces trimmed.
        wrap_line(body, 0, 40.0, &mut CharWidths::new(&Mono, 14.0), &mut out);
        let lines: Vec<(&str, usize)> =
            out.iter().map(|line| (line.text(body), line.start)).collect();
        assert_eq!(lines, [("aaa", 0), ("bbb", 4), ("ccc", 9)]);
    }

    #[test]
    fn a_long_body_is_measured_by_character_not_by_word() {
        // Every word distinct, as a real body's numbers, ids and urls are:
        // measuring per word would shape each one — and, on the renderer,
        // fill the layout cache with thousands of entries the rest of the
        // window is then evicted from.
        let body: String = (0..5_000).map(|i| format!("word{i} ")).collect();
        let mut view = BodyView::new(false);
        view.set_message(Some(message(Some(&body), None)));
        let text = Counted::default();
        view.ensure_wrapped(&text, &metrics(), 400.0);

        assert!(!view.wrapped.is_empty());
        assert!(
            text.calls.get() <= 64,
            "wrapping measured {} times — once per word, not per character",
            text.calls.get(),
        );
    }

    #[test]
    fn wrapped_lines_keep_words_whole_and_stay_inside_the_pane() {
        let mut view = BodyView::new(false);
        view.set_message(Some(message(
            Some("the quick brown fox jumps over the lazy dog"),
            None,
        )));
        view.ensure_wrapped(&Mono, &metrics(), 160.0); // 20 characters
        assert_eq!(wrapped_text(&view), ["the quick brown fox", "jumps over the lazy", "dog"]);
    }

    #[test]
    fn a_word_wider_than_the_pane_is_broken_rather_than_left_to_escape() {
        let mut view = BodyView::new(false);
        view.set_message(Some(message(Some("hi aaaaaaaaaaaaaaaaaaaaaaaa"), None)));
        view.ensure_wrapped(&Mono, &metrics(), 80.0); // 10 characters
        assert_eq!(wrapped_text(&view), ["hi", "aaaaaaaaaa", "aaaaaaaaaa", "aaaa"]);
    }

    #[test]
    fn tags_are_an_optional_header_line() {
        let view = BodyView::new(false);
        let mut tagged = message(Some("plain"), None);
        tagged.tags = vec!["billing".into(), "receipts/2026".into()];
        assert!(view.message_lines(&tagged).contains(&(
            "Tags".into(),
            "billing, receipts/2026".into(),
        )));

        assert!(!view
            .message_lines(&message(Some("plain"), None))
            .iter()
            .any(|(label, _)| label == "Tags"));
    }

    #[test]
    fn the_folder_line_names_the_folder_under_its_account() {
        let view = BodyView::new(false);
        let mut filed = message(Some("plain"), None);
        filed.imap_folder = Some("Clients/Acme".to_string());
        assert!(view
            .message_lines(&filed)
            .contains(&("Folder".into(), "Work/Clients/Acme".into())));

        // A message no account claims still gets its folder.
        filed.account = String::new();
        assert!(view
            .message_lines(&filed)
            .contains(&("Folder".into(), "Clients/Acme".into())));
    }

    #[test]
    fn a_message_with_no_server_folder_has_no_folder_line() {
        let view = BodyView::new(false);
        let mut local = message(Some("plain"), None);
        local.imap_folder = Some(String::new());
        for message in [message(Some("plain"), None), local] {
            assert!(!view
                .message_lines(&message)
                .iter()
                .any(|(label, _)| label == "Folder"));
        }
    }

    #[test]
    fn format_toggle_only_switches_dual_format_messages() {
        let pane = Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 };
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("plain"), Some("<p>html</p>"))));
        assert!(body.html_active());
        assert!(body.format_toggle_pressed(150.0, 10.0, pane, &metrics()));
        assert!(!body.html_active());

        body.set_message(Some(message(Some("plain"), None)));
        assert!(!body.format_toggle_pressed(150.0, 10.0, pane, &metrics()));
    }

    #[test]
    fn a_show_rewrite_picks_the_opening_format_the_message_has() {
        let rewrite = |format| {
            let mut rewrite = Rewrite::default();
            rewrite.show = Some(format);
            Some(rewrite)
        };
        let mut body = BodyView::new(false);
        body.set_message(Some(message(Some("plain"), Some("<p>html</p>"))));
        body.rewrite = rewrite(BodyFormat::Text);
        body.apply_shown_format();
        assert!(!body.html_active());
        body.rewrite = rewrite(BodyFormat::Html);
        body.apply_shown_format();
        assert!(body.html_active());

        // A version the message lacks is ignored; no rewrite changes nothing.
        body.set_message(Some(message(None, Some("<p>html</p>"))));
        body.rewrite = rewrite(BodyFormat::Text);
        body.apply_shown_format();
        assert!(body.html_active());
        body.set_message(Some(message(Some("plain"), Some("<p>html</p>"))));
        body.apply_shown_format();
        assert!(body.html_active());
    }

    #[test]
    fn load_images_button_unblocks_html_messages() {
        let pane = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        let m = metrics();
        let mut body = BodyView::new(true);
        body.set_message(Some(message(None, Some("<p>html</p>"))));
        assert!(body.images_blocked());

        let button = body.load_images_rect(pane, &m);
        let (x, y) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        assert!(body.load_images_pressed(x, y, pane, &m));
        assert!(!body.images_blocked());
        // Already unblocked: further presses land in the header instead.
        assert!(!body.load_images_pressed(x, y, pane, &m));

        // A new message starts blocked again.
        body.set_message(Some(message(None, Some("<p>other</p>"))));
        assert!(body.images_blocked());
    }

    #[test]
    fn images_are_never_blocked_for_text_messages_or_unblocking_configs() {
        let mut body = BodyView::new(true);
        body.set_message(Some(message(Some("plain"), None)));
        assert!(!body.images_blocked());

        let mut body = BodyView::new(false);
        body.set_message(Some(message(None, Some("<p>html</p>"))));
        assert!(!body.images_blocked());
    }

    #[test]
    fn a_safe_rewrite_skips_the_button_without_freeing_the_next_message() {
        let safe = || {
            let mut rewrite = Rewrite::default();
            rewrite.safe = true;
            Some(rewrite)
        };
        let mut body = BodyView::new(true);
        body.set_message(Some(message(None, Some("<p>html</p>"))));
        // Blocked until the rewrite lands, then released by the rule.
        assert!(body.images_blocked());
        body.rewrite = safe();
        body.apply_safe_images();
        assert!(!body.images_blocked());

        // The next message starts blocked again, and an unmatched one stays
        // blocked when its rewrite arrives.
        body.set_message(Some(message(None, Some("<p>other</p>"))));
        assert!(body.images_blocked());
        body.rewrite = Some(Rewrite::default());
        body.apply_safe_images();
        assert!(body.images_blocked());
    }

    #[test]
    fn a_message_opened_as_text_is_still_blocked_when_switched_to_html() {
        let mut body = BodyView::new(true);
        body.set_message(Some(message(Some("plain"), Some("<p>html</p>"))));
        let mut rewrite = Rewrite::default();
        rewrite.show = Some(BodyFormat::Text);
        body.rewrite = Some(rewrite);
        body.apply_shown_format();
        body.apply_safe_images();
        assert!(!body.html_active());
        // Nothing to load while the text is up, so no button either.
        assert!(!body.has_load_images_button());

        assert!(body.toggle_format());
        assert!(body.html_active());
        assert!(body.images_blocked());
        assert!(body.has_load_images_button());
    }

    #[test]
    fn a_rewrite_landing_while_the_text_is_up_keeps_images_blocked() {
        let mut body = BodyView::new(true);
        body.set_message(Some(message(Some("plain"), Some("<p>html</p>"))));
        assert!(body.toggle_format());
        body.rewrite = Some(Rewrite::default());
        body.apply_safe_images();
        assert!(body.toggle_format());
        assert!(body.images_blocked());
    }

    #[test]
    fn a_rewrite_never_re_blocks_images_the_reader_loaded_by_hand() {
        let pane = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        let m = metrics();
        let mut body = BodyView::new(true);
        body.set_message(Some(message(None, Some("<p>html</p>"))));
        let button = body.load_images_rect(pane, &m);
        assert!(body.load_images_pressed(
            button.x + button.w / 2.0,
            button.y + button.h / 2.0,
            pane,
            &m,
        ));

        // A rules edit landing afterwards must not put the button back.
        body.rewrite = Some(Rewrite::default());
        body.apply_safe_images();
        assert!(!body.images_blocked());
    }

    /// A message carrying `names`, whose header block is From, Date and
    /// Subject — three rows — before the files are listed under them.
    fn with_files(names: &[&str]) -> ShownMessage {
        let mut message = addressed("Subject", "body");
        message.attachments = names
            .iter()
            .map(|name| crate::store::AttachedFile {
                file_name: (*name).to_string(),
                mime_type: "application/pdf".to_string(),
                size_bytes: 1,
            })
            .collect();
        message
    }

    /// A view showing `message`, with the attachment names laid out for
    /// `pane` — what the draw does before anything reads the header block.
    fn showing(message: ShownMessage, pane: Rect, m: &UiMetrics) -> BodyView {
        let mut body = BodyView::new(false);
        body.set_message(Some(message));
        body.ensure_headers_for_pane(pane_content(pane, m), &Mono, m);
        body
    }

    /// The first attachment row sits under From, Date and Subject; its
    /// values start past the widest label (lb::ATTACHMENTS) and the pad.
    const FILES_ROW_Y: f64 = 96.0;
    const FILES_VALUE_X: f64 = 104.0;

    #[test]
    fn the_files_a_message_carries_are_listed_under_its_headers() {
        let m = metrics();
        let body = showing(with_files(&["invoice.pdf", "chart.png"]), PANE, &m);

        let headers = body.shown_headers();
        let row = headers.last().expect("a row for the files");
        assert!(row.value.contains("invoice.pdf"), "{}", row.value);
        assert!(row.value.contains("chart.png"), "{}", row.value);
        assert_eq!(
            row.chips.iter().map(|(_, target)| *target).collect::<Vec<_>>(),
            [Saveable::File(0), Saveable::File(1), Saveable::Zipped],
            "each file, then all of them at once"
        );
    }

    #[test]
    fn a_message_carrying_nothing_lists_nothing() {
        let m = metrics();
        let body = showing(addressed("Subject", "body"), PANE, &m);

        assert!(body.attachment_rows.is_empty());
        assert!(body.shown_headers().iter().all(|row| row.chips.is_empty()));
    }

    #[test]
    fn the_listed_names_are_selectable_text_like_every_other_header() {
        let m = metrics();
        let body = showing(with_files(&["invoice.pdf"]), PANE, &m);

        let document = body.document().expect("a document");
        assert!(document.contains("invoice.pdf"), "{document}");
    }

    #[test]
    fn a_click_on_a_name_asks_for_that_file_and_the_last_one_for_all_of_them() {
        let m = metrics();
        let mut body = showing(with_files(&["invoice.pdf", "chart.png"]), PANE, &m);

        // "invoice.pdf" starts the row, "chart.png" follows a comma, and
        // the archive follows both.
        let first = FILES_VALUE_X + 8.0;
        let second = FILES_VALUE_X + 11.0 * 8.0 + 2.0 * 8.0 + 8.0;
        let archive = second + 9.0 * 8.0 + 3.0 * 8.0 + 8.0;
        assert_eq!(
            body.attachment_at(first, FILES_ROW_Y, PANE, &m, &Mono),
            Some(Saveable::File(0))
        );
        assert_eq!(
            body.attachment_at(second, FILES_ROW_Y, PANE, &m, &Mono),
            Some(Saveable::File(1))
        );
        assert_eq!(
            body.attachment_at(archive, FILES_ROW_Y, PANE, &m, &Mono),
            Some(Saveable::Zipped)
        );
        // The gap between two names is neither of them.
        let gap = FILES_VALUE_X + 11.0 * 8.0 + 8.0;
        assert_eq!(body.attachment_at(gap, FILES_ROW_Y, PANE, &m, &Mono), None);
    }

    #[test]
    fn a_click_saves_only_the_name_the_press_and_the_release_agree_on() {
        let m = metrics();
        let mut body = showing(with_files(&["invoice.pdf", "chart.png"]), PANE, &m);
        let first = FILES_VALUE_X + 8.0;
        let second = FILES_VALUE_X + 11.0 * 8.0 + 2.0 * 8.0 + 8.0;

        assert!(body.attachment_pressed(first, FILES_ROW_Y, PANE, &m, &Mono));
        assert_eq!(body.attachment_released(second, FILES_ROW_Y, PANE, &m, &Mono), None);

        assert!(body.attachment_pressed(first, FILES_ROW_Y, PANE, &m, &Mono));
        assert_eq!(
            body.attachment_released(first, FILES_ROW_Y, PANE, &m, &Mono),
            Some(Saveable::File(0))
        );
    }

    #[test]
    fn a_press_on_the_body_text_is_not_a_press_on_a_name() {
        let m = metrics();
        let mut body = showing(with_files(&["invoice.pdf"]), PANE, &m);
        let (x, y) = text_point(0, 5);

        assert!(!body.attachment_pressed(x, y, PANE, &m, &Mono));
        assert_eq!(body.attachment_released(x, y, PANE, &m, &Mono), None);
    }

    #[test]
    fn a_name_too_long_for_the_column_is_cut_but_keeps_its_extension() {
        let m = metrics();
        // 88 px of column: eleven characters.
        let narrow = Rect { w: 200.0, ..PANE };
        let mut body = showing(with_files(&["a-very-long-quarterly-report.pdf"]), narrow, &m);

        let chip = &body.attachment_rows[0][0];
        assert!(chip.label.ends_with("....pdf"), "{}", chip.label);
        assert!(Mono.measure_str(&chip.label, m.font_size) <= 88.0, "{}", chip.label);
        assert_eq!(
            body.attachment_at(FILES_VALUE_X + 8.0, FILES_ROW_Y, narrow, &m, &Mono),
            Some(Saveable::File(0)),
            "the cut name still saves its file"
        );
    }

    #[test]
    fn names_too_many_for_the_column_continue_on_further_rows() {
        let m = metrics();
        // 88 px of column: one 11-character name to a row.
        let narrow = Rect { w: 200.0, ..PANE };
        let body = showing(with_files(&["invoice.pdf", "picture.png", "letter.txt"]), narrow, &m);

        assert!(body.attachment_rows.len() > 1, "the names did not spill");
        let listed: Vec<&str> = body
            .attachment_rows
            .iter()
            .flatten()
            .filter(|chip| matches!(chip.target, Saveable::File(_)))
            .map(|chip| chip.label.as_str())
            .collect();
        assert_eq!(listed, ["invoice.pdf", "picture.png", "letter.txt"], "each name once, in order");

        let message = body.message.as_ref().expect("a message");
        assert_eq!(
            body.header_lines,
            body.message_lines(message).len() + body.attachment_rows.len(),
            "every spilled row takes a line of the header block"
        );
    }

    #[test]
    fn a_name_that_spilled_is_still_clickable_where_it_landed() {
        let m = metrics();
        let narrow = Rect { w: 200.0, ..PANE };
        let mut body = showing(with_files(&["invoice.pdf", "picture.png"]), narrow, &m);

        // The second name is alone on the row under the first.
        let x = FILES_VALUE_X + 8.0;
        assert_eq!(
            body.attachment_at(x, FILES_ROW_Y, narrow, &m, &Mono),
            Some(Saveable::File(0))
        );
        assert_eq!(
            body.attachment_at(x, FILES_ROW_Y + m.line_height, narrow, &m, &Mono),
            Some(Saveable::File(1))
        );
    }

    #[test]
    fn the_body_text_starts_below_the_rows_the_names_took() {
        let m = metrics();
        let narrow = Rect { w: 200.0, ..PANE };
        let bare = showing(addressed("Subject", "body"), narrow, &m);
        let carrying = showing(with_files(&["invoice.pdf", "picture.png"]), narrow, &m);

        let content = pane_content(narrow, &m);
        let moved = carrying.body_top(content, &m) - bare.body_top(content, &m);
        assert_eq!(
            moved,
            carrying.attachment_rows.len() as f64 * m.line_height,
            "the text moves down by the rows the names took"
        );
    }

    /// A message filed somewhere, tagged, and carrying a file: everything
    /// the second column takes.
    fn filed(names: &[&str]) -> ShownMessage {
        let mut message = with_files(names);
        message.imap_folder = Some("Personal/INBOX".into());
        message.tags = vec!["travel".into()];
        message
    }

    /// Wide enough for two columns: 1200 px of pane leaves the second one
    /// 304 px (the widest label, lb::ATTACHMENTS, and the names beside it)
    /// against the right edge, and the message's own headers the rest.
    const WIDE: Rect = Rect { w: 1200.0, ..PANE };
    const SECOND_COLUMN_X: f64 = 1200.0 - 8.0 - 304.0;

    #[test]
    fn a_wide_pane_files_the_message_beside_its_headers_rather_than_under_them() {
        let m = metrics();
        let body = showing(filed(&["bilet-KR-1407.pdf"]), WIDE, &m);

        let headers = body.shown_headers();
        let layout = body.header_layout(&headers, pane_content(WIDE, &m), &Mono, &m);
        let placed: Vec<(&str, (usize, usize))> = headers
            .iter()
            .zip(&layout.places)
            .map(|(row, place)| (row.label.as_str(), *place))
            .collect();
        assert_eq!(
            placed,
            [
                ("From", (0, 0)),
                ("Date", (0, 1)),
                ("Subject", (0, 2)),
                ("Folder", (1, 0)),
                ("Tags", (1, 1)),
                (lb::ATTACHMENTS, (1, 2)),
            ],
            "where the message is filed sits beside what it says",
        );
        assert_eq!(layout.columns[1].x, SECOND_COLUMN_X, "the second column ends at the pane's edge");
        assert_eq!(body.header_lines, 3, "the block is as tall as its longer column");
    }

    #[test]
    fn a_pane_too_narrow_to_split_keeps_one_column() {
        let m = metrics();
        let body = showing(filed(&["bilet-KR-1407.pdf"]), PANE, &m);

        assert_eq!(body.secondary_column, None);
        assert_eq!(
            body.header_lines,
            body.shown_headers().len(),
            "every row takes a line of its own",
        );
    }

    /// Where the second column's values start, and the middle of the line
    /// numbered `line` in it.
    fn second_column(body: &BodyView, line: usize, m: &UiMetrics) -> (f64, f64) {
        let headers = body.shown_headers();
        let layout = body.header_layout(&headers, pane_content(WIDE, m), &Mono, m);
        let column = &layout.columns[1];
        (
            column.x + column.label_width,
            pane_content(WIDE, m).y + m.pad + line as f64 * m.line_height + m.line_height / 2.0,
        )
    }

    #[test]
    fn a_name_in_the_second_column_is_clickable_where_it_landed() {
        let m = metrics();
        let mut body = showing(filed(&["bilet-KR-1407.pdf"]), WIDE, &m);

        // The names start past the widest label of their own column, on its
        // third line — under Folder and Tags.
        let (values, y) = second_column(&body, 2, &m);
        assert_eq!(
            body.attachment_at(values + 8.0, y, WIDE, &m, &Mono),
            Some(Saveable::File(0))
        );
        let archive = values + 17.0 * 8.0 + 3.0 * 8.0 + 8.0;
        assert_eq!(body.attachment_at(archive, y, WIDE, &m, &Mono), Some(Saveable::Zipped));
        // The line the Subject takes in the other column carries no names.
        assert_eq!(body.attachment_at(8.0, y, WIDE, &m, &Mono), None);
    }

    #[test]
    fn the_second_column_is_selectable_text_like_the_first() {
        let m = metrics();
        let mut body = showing(filed(&[]), WIDE, &m);
        // The Tags value, on the second line of the column, dragged end to
        // end.
        let (values, y) = second_column(&body, 1, &m);

        assert!(body.text_pressed(values + 1.0, y, WIDE, &m, &Mono));
        assert!(body.text_dragged(values + 6.0 * 8.0 - 1.0, y, WIDE, &m, &Mono));
        assert_eq!(body.selection_text().as_deref(), Some("travel"));
    }
}
