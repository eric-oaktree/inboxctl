//! Where the form's rows, the body and the preview stand in the composer's rectangle.

use super::*;

/// The addressing half of the form as a value that can be compared with
/// itself later: the rows and the files, without the machinery a
/// `TextInput` carries around them.
#[derive(Default, PartialEq)]
pub(super) struct FormRows {
    pub(super) to: String,
    pub(super) subject: String,
    pub(super) extra: Vec<(String, String)>,
    pub(super) attachments: Vec<String>,
}

/// The split a composer opens with, and the range a drag keeps it in:
/// neither the form nor the preview is worth reducing to a sliver.
pub const DEFAULT_SPLIT: f64 = 0.5;
pub(super) const MIN_SPLIT: f64 = 0.2;
pub(super) const MAX_SPLIT: f64 = 0.8;

/// The fraction as the composer will use it, or the default for anything
/// out of range.
pub fn sane_split(fraction: f64) -> f64 {
    if fraction.is_finite() {
        fraction.clamp(MIN_SPLIT, MAX_SPLIT)
    } else {
        DEFAULT_SPLIT
    }
}

/// The form sits inset from the window on every side, so no row's text
/// runs up against an edge and the corners keep some air. Everything the
/// composer draws or answers clicks in is placed inside this rect, which
/// is why the splitter drag reads its fraction from it too.
pub fn content_rect(window: Rect, m: &UiMetrics) -> Rect {
    Rect {
        x: window.x + m.pad,
        y: window.y + m.pad,
        w: (window.w - 2.0 * m.pad).max(0.0),
        h: (window.h - 2.0 * m.pad).max(0.0),
    }
}

/// Where each part of the compose window sits, in physical pixels, within
/// [`content_rect`]. The field rows, header rows, the "Header" row and
/// the attachments row stack at the top, the Send row sits at the foot,
/// and the body editor takes what is between — of the left half while
/// the preview is up, of the whole width otherwise.
pub struct ComposeLayout {
    /// The form's half of the composer, margin included: what is filled
    /// behind the rows and the body, so the inset reads as more of the
    /// form rather than as a band of window around it.
    pub surface: Rect,
    pub fields: [Rect; 3],
    /// The format row under Subject, and the two boxes across it; present
    /// only while the body reads as Markdown.
    pub format: Option<Rect>,
    pub format_html: Rect,
    pub format_text: Rect,
    pub extra: Vec<Rect>,
    pub add: Rect,
    /// Between the "Header" row and the body: the attached files, then
    /// the file picker at the row's far end.
    pub attachments: Rect,
    /// One box per attached file across that row, in the order the files
    /// were attached.
    pub attached: Vec<Rect>,
    pub body: Rect,
    /// The Send row and the three elements across it.
    pub send_row: Rect,
    pub send: Rect,
    pub save_draft: Rect,
    pub draft_folder: Rect,
    /// The file picker, at the far end of the attachments row.
    pub add_attachment: Rect,
    /// Bar and preview pane, present only while Markdown is detected and
    /// goes out as HTML.
    pub splitter: Option<Rect>,
    pub preview: Option<Rect>,
    /// Width of the label column inside a field row.
    pub(super) label_width: f64,
}

/// A box per attached file across the attachments row, left to right
/// after the label. Each is its name and the mark that takes it off; a
/// box is cut short at `end` rather than running past it, so a long list
/// ends where the file picker begins.
pub(super) fn attached_boxes(
    row: Rect,
    end: f64,
    label_width: f64,
    compose: &ComposeState,
    m: &UiMetrics,
    measure: &dyn Measure,
) -> Vec<Rect> {
    let mark = measure.measure_str(REMOVE_MARK, m.font_size);
    let mut x = row.x + label_width;
    let mut boxes = Vec::with_capacity(compose.attachments.len());
    for file in &compose.attachments {
        let width = measure.measure_str(file.file_name(), m.font_size) + mark + 3.0 * m.pad;
        let clipped = width.min((end - x).max(0.0));
        boxes.push(Rect { x, y: row.y, w: clipped, h: row.h });
        x += clipped + m.pad;
    }
    boxes
}

/// The part of an attached file's box that takes the file off: the mark
/// at its end, with the padding around it.
pub(super) fn remove_box(file: Rect, m: &UiMetrics, measure: &dyn Measure) -> Rect {
    let width = (measure.measure_str(REMOVE_MARK, m.font_size) + 2.0 * m.pad).min(file.w);
    Rect { x: file.right() - width, w: width, ..file }
}

/// What the body reads as, and what the form shows for it: the format
/// row while it reads as Markdown, the preview while that Markdown is
/// to go out as HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rendering {
    pub markdown: bool,
    pub preview: bool,
}

impl ComposeLayout {
    pub fn new(
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
        compose: &ComposeState,
        rendering: Rendering,
    ) -> Self {
        let preview = rendering.preview;
        let outer = rect;
        let rect = content_rect(rect, m);
        // The preview separates like the main window's panes: a gap of
        // window background on each side of a thin bar.
        let bar = (SPLITTER_POINTS * m.scale).max(1.0);
        let gap = SPLITTER_GRAB_POINTS * m.scale;
        let center = (rect.w * compose.rendered.split).floor();
        let form_width = if preview { (center - gap).max(0.0) } else { rect.w };
        // Beside a preview the form ends where the gap begins; the gap and
        // the preview keep the window behind them, as panes do.
        let surface = if preview {
            Rect { w: (rect.x + form_width - outer.x).max(0.0), ..outer }
        } else {
            outer
        };
        let label_width = FIELDS
            .iter()
            .map(|(_, label)| measure.measure_str(label, m.font_size))
            .chain(
                compose
                    .extra
                    .iter()
                    .map(|header| measure.measure_str(header.name.text(), m.font_size)),
            )
            .chain(std::iter::once(measure.measure_str(ATTACHMENTS_LABEL, m.font_size)))
            .chain(rendering.markdown.then(|| measure.measure_str(FORMAT_LABEL, m.font_size)))
            .fold(0.0, f64::max)
            + 2.0 * m.pad;
        let row = |index: usize| Rect {
            x: rect.x,
            y: rect.y + index as f64 * m.header_height,
            w: form_width,
            h: m.header_height,
        };
        let fields = [row(0), row(1), row(2)];
        // The format row goes under Subject, ahead of the headers: what the
        // body goes out as is read beside the addressing.
        let format = rendering.markdown.then(|| row(3));
        let choice = |x: f64, label: &str| Rect {
            x,
            y: format.map_or(0.0, |row| row.y),
            w: measure.measure_str(label, m.font_size) + 2.0 * m.pad,
            h: format.map_or(0.0, |row| row.h),
        };
        let format_html = choice(rect.x + label_width, FORMAT_HTML);
        let format_text = choice(format_html.right() + m.pad, FORMAT_TEXT);
        let first_header = 3 + usize::from(rendering.markdown);
        let extra: Vec<Rect> =
            (0..compose.extra.len()).map(|index| row(first_header + index)).collect();
        let add = row(first_header + compose.extra.len());
        // The files the message carries sit under the addressing, ahead of
        // the body, with the picker that adds more at the row's far end.
        let attachments = row(first_header + compose.extra.len() + 1);
        let add_attachment_width =
            measure.measure_str(ADD_ATTACHMENT_LABEL, m.font_size) + 2.0 * m.pad;
        let files_start = attachments.x + label_width;
        let add_attachment = Rect {
            x: (attachments.right() - add_attachment_width).max(files_start),
            y: attachments.y,
            w: add_attachment_width.min((attachments.right() - files_start).max(0.0)),
            h: attachments.h,
        };
        let attached =
            attached_boxes(attachments, add_attachment.x, label_width, compose, m, measure);
        let body_top = attachments.bottom();
        // The Send row is the form's last line: it keeps its place at the
        // foot of the window and the body gives up the height for it.
        let send_row = Rect {
            x: rect.x,
            y: (rect.bottom() - m.header_height).max(body_top),
            w: form_width,
            h: m.header_height,
        };
        let button = |x: f64, label: &str, padding: f64| Rect {
            x,
            y: send_row.y,
            w: measure.measure_str(label, m.font_size) + 2.0 * padding,
            h: send_row.h,
        };
        // The draft action leads, the folder it names follows it, and Send
        // sits at the far end of the row with the folder stretching to meet
        // it. Send carries the widest box of the three: it is the one action
        // the window is for.
        let save_draft = button(send_row.x, SAVE_DRAFT_LABEL, m.pad);
        let send_padding = SEND_PADDING * m.pad;
        let send_label = compose.send_label();
        let send_width = measure.measure_str(send_label, m.font_size) + 2.0 * send_padding;
        let send = button(
            (send_row.right() - send_width).max(save_draft.right()),
            send_label,
            send_padding,
        );
        let draft_folder = Rect {
            x: save_draft.right(),
            y: send_row.y,
            w: (send.x - save_draft.right()).max(0.0),
            h: send_row.h,
        };
        let body = Rect {
            x: rect.x,
            y: body_top,
            w: form_width,
            h: (send_row.y - body_top).max(0.0),
        };
        let (splitter, preview) = if preview {
            let splitter =
                Rect { x: rect.x + center - bar / 2.0, y: rect.y, w: bar, h: rect.h };
            let left = center + gap;
            let pane =
                Rect { x: rect.x + left, y: rect.y, w: (rect.w - left).max(0.0), h: rect.h };
            (Some(splitter), Some(pane))
        } else {
            (None, None)
        };
        ComposeLayout {
            surface,
            fields,
            format,
            format_html,
            format_text,
            extra,
            add,
            attachments,
            attached,
            body,
            send_row,
            send,
            save_draft,
            draft_folder,
            add_attachment,
            splitter,
            preview,
            label_width,
        }
    }

    /// The part of a field row the input's text occupies.
    pub(super) fn input_rect(&self, row: Rect) -> Rect {
        Rect {
            x: row.x + self.label_width,
            w: (row.w - self.label_width).max(0.0),
            ..row
        }
    }

    /// The label column of a row (a Custom header's name input).
    pub(super) fn label_rect(&self, row: Rect) -> Rect {
        Rect { w: self.label_width.min(row.w), ..row }
    }

    /// Where a field's text sits, for an overlay that hangs off it.
    /// None for the rows that are not a value input.
    pub fn value_rect(&self, focus: Focus) -> Option<Rect> {
        let row = match focus {
            Focus::From => self.fields[0],
            Focus::To => self.fields[1],
            Focus::Subject => self.fields[2],
            Focus::HeaderValue(index) => *self.extra.get(index)?,
            // The draft folder is a whole element of the Send row, with no
            // label column beside it.
            Focus::DraftFolder => return Some(self.draft_folder),
            Focus::HeaderName(_)
            | Focus::Format
            | Focus::AddHeader
            | Focus::Body
            | Focus::Attachment(_)
            | Focus::Send
            | Focus::SaveDraft
            | Focus::AddAttachment => return None,
        };
        Some(self.input_rect(row))
    }

    /// True where a press takes hold of the splitter: the bar itself and
    /// the strip of window background on either side of it, the same grab
    /// the main window's panes give.
    pub fn on_splitter(&self, x: f64, y: f64, m: &UiMetrics) -> bool {
        let Some(bar) = self.splitter else { return false };
        let grab = SPLITTER_GRAB_POINTS * m.scale;
        x >= bar.x - grab && x < bar.right() + grab && y >= bar.y && y < bar.bottom()
    }

    /// What a click at the point should focus.
    pub fn focus_at(&self, x: f64, y: f64, compose: &ComposeState) -> Option<Focus> {
        for (index, (focus, _)) in FIELDS.iter().enumerate() {
            if self.fields[index].contains(x, y) {
                return Some(*focus);
            }
        }
        if self.format.is_some_and(|row| row.contains(x, y)) {
            return Some(Focus::Format);
        }
        for (index, row) in self.extra.iter().enumerate() {
            if row.contains(x, y) {
                let in_label = compose.extra[index].custom && x < row.x + self.label_width;
                return Some(if in_label {
                    Focus::HeaderName(index)
                } else {
                    Focus::HeaderValue(index)
                });
            }
        }
        if self.add.contains(x, y) {
            return Some(Focus::AddHeader);
        }
        // A file on the attachments row is taken by clicking it, and so is
        // the picker at its end; the rest of the row is inert, and a click
        // on it does not fall through to the body below either.
        if self.attachments.contains(x, y) {
            if self.add_attachment.contains(x, y) {
                return Some(Focus::AddAttachment);
            }
            let at = self.attached.iter().position(|file| file.contains(x, y));
            return at.map(Focus::Attachment);
        }
        if self.body.contains(x, y) {
            return Some(Focus::Body);
        }
        if self.send.contains(x, y) {
            return Some(Focus::Send);
        }
        if self.save_draft.contains(x, y) {
            return Some(Focus::SaveDraft);
        }
        if self.draft_folder.contains(x, y) {
            return Some(Focus::DraftFolder);
        }
        None
    }

    /// The format a click on the format row picks: the box under it,
    /// or none between and beside them.
    pub fn format_at(&self, x: f64, y: f64) -> Option<Format> {
        self.format?;
        if self.format_html.contains(x, y) {
            Some(Format::Html)
        } else if self.format_text.contains(x, y) {
            Some(Format::Text)
        } else {
            None
        }
    }

    /// True where a click at the point is on the mark that takes the file
    /// off rather than on the rest of its box.
    pub fn removes_attachment(
        &self,
        index: usize,
        x: f64,
        y: f64,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        self.attached
            .get(index)
            .is_some_and(|file| remove_box(*file, m, measure).contains(x, y))
    }
}

/// The composer's layout for the rect it is drawn in.
pub fn layout_in(
    compose: &ComposeState,
    editor: &EditorView,
    rect: Rect,
    m: &UiMetrics,
    measure: &dyn Measure,
) -> ComposeLayout {
    let rendering = compose.rendering(&editor.text());
    ComposeLayout::new(rect, m, measure, compose, rendering)
}

impl ComposeState {
    /// Opens the composer at a remembered split.
    pub fn set_split(&mut self, fraction: f64) {
        self.rendered.split = sane_split(fraction);
    }

    pub fn split(&self) -> f64 {
        self.rendered.split
    }

    pub fn begin_split_drag(&mut self) {
        self.rendered.dragging = true;
    }

    pub fn dragging_split(&self) -> bool {
        self.rendered.dragging
    }

    /// Moves the splitter so its bar follows the pointer. The fraction is
    /// read from the inset the form is laid out in, not the whole window,
    /// so the bar sits under the pointer rather than a margin away from
    /// it. False once the drag has run into either end and the split is
    /// already there.
    pub fn drag_split_to(&mut self, x: f64, window: Rect, m: &UiMetrics) -> bool {
        let window = content_rect(window, m);
        if !self.rendered.dragging || window.w <= 0.0 {
            return false;
        }
        let split = sane_split((x - window.x) / window.w);
        let moved = split != self.rendered.split;
        self.rendered.split = split;
        moved
    }

    /// Ends a splitter drag; true when there was one to end, which is what
    /// the caller writes the split out on.
    pub fn end_split_drag(&mut self) -> bool {
        std::mem::take(&mut self.rendered.dragging)
    }

    /// The rows as they stand, for comparing against the ones the form
    /// opened with.
    pub(super) fn form_rows(&self) -> FormRows {
        FormRows {
            to: self.to.text().to_string(),
            subject: self.subject.text().to_string(),
            extra: self
                .extra
                .iter()
                .map(|header| (header.name.text().to_string(), header.value.text().to_string()))
                .collect(),
            attachments: self
                .attachments
                .iter()
                .map(|file| file.file.file_name.clone())
                .collect(),
        }
    }
}
