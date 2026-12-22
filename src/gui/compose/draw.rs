//! Drawing the form, the body and the rendered preview.

use super::*;

/// Overrides the webview's paper-white page style so the preview matches
/// the chrome around it (`pane_bg` / `text` of the theme in force), and
/// gives a quote the bar the body editor draws beside its own `> ` lines.
/// The built-in style comes first in the page, so this later one wins.
pub(super) fn preview_style() -> String {
    let bg = style().pane_bg;
    let fg = style().text;
    let bar = style().doc_quote_bar;
    let quoted = style().dim_text;
    format!(
        "<style>body{{background:#{:02x}{:02x}{:02x};color:#{:02x}{:02x}{:02x}}}\
         blockquote{{margin:0;border-left:3px solid #{:02x}{:02x}{:02x};\
         padding-left:10px;color:#{:02x}{:02x}{:02x}}}</style>",
        bg.r, bg.g, bg.b, fg.r, fg.g, fg.b, bar.r, bar.g, bar.b, quoted.r, quoted.g, quoted.b
    )
}

pub(super) fn preview_page(body: &str, quote: markdown::Quote) -> String {
    format!("{}{}", preview_style(), markdown::to_html_traced(body, quote))
}

/// An action box: text that is there to be taken, filled and brightened
/// while it has the focus. The label is centered, so a box wider than its
/// label keeps the padding it was given on both sides.
pub(super) fn draw_action(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    label: &str,
    focused: bool,
) {
    if focused {
        canvas.fill_rect(rect, style().selected_bg);
    }
    let color = if focused { style().selected_text } else { style().text };
    let baseline = rect.y + (rect.h - m.line_height) / 2.0 + m.ascent;
    let width = text.measure(label, m.font_size);
    let x = rect.x + ((rect.w - width) / 2.0).max(0.0);
    text.draw_text(canvas, label, x, baseline, m.font_size, color, rect);
}

/// One labeled input row. `name_input` is a Custom header's editable name
/// occupying the label column; a fixed label is plain text there.
#[allow(clippy::too_many_arguments)]
/// Draws the message body, first telling the editor whether the form's
/// focus is on it. The body shares the window with the header fields, so
/// its cursor has to say when the typing goes somewhere else.
pub fn draw_body(
    state: &ComposeState,
    editor: &mut EditorView,
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    layout: &ComposeLayout,
) {
    editor.set_focused(state.body_has_keys());
    editor.draw(canvas, text, m, layout.body);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_row(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    layout: &ComposeLayout,
    row: Rect,
    label: &str,
    name_input: Option<(&TextInput, Focus)>,
    value: &TextInput,
    focus: Focus,
    value_focus: Focus,
) {
    canvas.fill_rect(row, style().field_bg);
    let baseline = row.y + (row.h - m.line_height) / 2.0 + m.ascent;
    match name_input {
        Some((input, name_focus)) if focus == name_focus => {
            input.draw(canvas, text, m, layout.label_rect(row), &crate::gui::widgets::input_style());
        }
        _ => {
            let engaged = focus == value_focus
                || name_input.is_some_and(|(_, name_focus)| focus == name_focus);
            let color = if engaged { style().selected_text } else { style().header_text };
            text.draw_text(canvas, label, row.x + m.pad, baseline, m.font_size, color, row);
        }
    }
    let input_rect = layout.input_rect(row);
    if focus == value_focus {
        value.draw(canvas, text, m, input_rect, &crate::gui::widgets::input_style());
    } else {
        text.draw_text(
            canvas,
            value.text(),
            input_rect.x + m.pad,
            baseline,
            m.font_size,
            style().text,
            input_rect,
        );
    }
}

impl ComposeState {
    /// Draws the form: field rows, header rows, the "Header" row, and —
    /// while the preview is up — the splitter and preview pane frame.
    /// Returns the rect the webview occupies, if any. The picker overlay
    /// is drawn separately (after the body editor) by [`draw_overlays`].
    ///
    /// [`draw_overlays`]: ComposeState::draw_overlays
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        layout: &ComposeLayout,
    ) -> Option<Rect> {
        canvas.fill_rect(layout.surface, style().pane_bg);
        for (index, (focus, label)) in FIELDS.iter().enumerate() {
            let input = match focus {
                Focus::From => &self.from,
                Focus::To => &self.to,
                _ => &self.subject,
            };
            draw_row(
                canvas,
                text,
                m,
                layout,
                layout.fields[index],
                label,
                None,
                input,
                self.focus,
                *focus,
            );
        }
        if let Some(row) = layout.format {
            self.draw_format_row(canvas, text, m, layout, row);
        }
        for (index, header) in self.extra.iter().enumerate() {
            let name_input = header.custom.then_some(&header.name);
            draw_row(
                canvas,
                text,
                m,
                layout,
                layout.extra[index],
                header.name.text(),
                name_input.map(|input| (input, Focus::HeaderName(index))),
                &header.value,
                self.focus,
                Focus::HeaderValue(index),
            );
        }
        let add = layout.add;
        canvas.fill_rect(add, style().field_bg);
        let baseline = add.y + (add.h - m.line_height) / 2.0 + m.ascent;
        // Fainter than a field label: nothing has to be added here.
        let color = if self.focus == Focus::AddHeader {
            style().selected_text
        } else {
            style().faint_text
        };
        text.draw_text(canvas, "Header", add.x + m.pad, baseline, m.font_size, color, add);
        {
            let row = layout.attachments;
            canvas.fill_rect(row, style().field_bg);
            let baseline = row.y + (row.h - m.line_height) / 2.0 + m.ascent;
            text.draw_text(
                canvas,
                ATTACHMENTS_LABEL,
                row.x + m.pad,
                baseline,
                m.font_size,
                style().header_text,
                row,
            );
            for (index, file) in self.attachments.iter().enumerate() {
                let Some(&at) = layout.attached.get(index) else { continue };
                let focused = self.focus == Focus::Attachment(index);
                if focused {
                    canvas.fill_rect(at, style().selected_bg);
                }
                let color = if focused { style().selected_text } else { style().text };
                let room = at.w - text.measure_str(REMOVE_MARK, m.font_size) - 3.0 * m.pad;
                text.draw_text(
                    canvas,
                    &elide_file_name(file.file_name(), room, m.font_size, text),
                    at.x + m.pad,
                    baseline,
                    m.font_size,
                    color,
                    at,
                );
                // The mark reads fainter than the name: the file is what
                // the box is, and taking it off is what can be done to it.
                let mark = remove_box(at, m, text);
                let faint = if focused { style().selected_text } else { style().faint_text };
                text.draw_text(
                    canvas,
                    REMOVE_MARK,
                    mark.x + m.pad,
                    baseline,
                    m.font_size,
                    faint,
                    mark,
                );
            }
            let focused = self.focus == Focus::AddAttachment;
            draw_action(canvas, text, m, layout.add_attachment, ADD_ATTACHMENT_LABEL, focused);
        }
        self.draw_send_row(canvas, text, m, layout);
        if let Some(bar) = layout.splitter {
            canvas.fill_rect(bar, style().splitter);
        }
        let pane = layout.preview?;
        let content = draw_pane_frame(canvas, text, m, pane, "Preview");
        if self.rendered.view.is_none() {
            let baseline = content.y + m.row_height - (m.row_height - m.line_height) / 2.0;
            text.draw_text(
                canvas,
                labels::HTML_PREVIEW_NEEDS_WEBKIT,
                content.x + m.pad,
                baseline,
                m.font_size,
                style().dim_text,
                content,
            );
        }
        Some(content)
    }

    /// The row under Subject while the body reads as Markdown: its label,
    /// then the two formats as boxes. The one in force is filled the way a
    /// focused element is; the other reads as text there to be taken.
    /// With the focus on the row, the one in force brightens as well.
    pub(super) fn draw_format_row(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        layout: &ComposeLayout,
        row: Rect,
    ) {
        canvas.fill_rect(row, style().field_bg);
        let baseline = row.y + (row.h - m.line_height) / 2.0 + m.ascent;
        let focused = self.focus == Focus::Format;
        let label_color = if focused { style().selected_text } else { style().header_text };
        text.draw_text(canvas, FORMAT_LABEL, row.x + m.pad, baseline, m.font_size, label_color, row);
        for (format, label, rect) in [
            (Format::Html, FORMAT_HTML, layout.format_html),
            (Format::Text, FORMAT_TEXT, layout.format_text),
        ] {
            let chosen = self.format == format;
            if chosen {
                canvas.fill_rect(rect, if focused { style().selected_bg } else { style().pane_bg });
            }
            let color = match (chosen, focused) {
                (true, true) => style().selected_text,
                (true, false) => style().text,
                (false, _) => style().faint_text,
            };
            text.draw_text(canvas, label, rect.x + m.pad, baseline, m.font_size, color, rect);
        }
    }

    /// The form's last line: the two actions, and the folder a draft goes
    /// to beside them. The actions read as text that is there to be taken;
    /// the focused one brightens, the way a focused field's label does.
    pub(super) fn draw_send_row(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        layout: &ComposeLayout,
    ) {
        let row = layout.send_row;
        canvas.fill_rect(row, style().field_bg);
        let baseline = row.y + (row.h - m.line_height) / 2.0 + m.ascent;
        for (focus, label, rect) in [
            (Focus::SaveDraft, SAVE_DRAFT_LABEL, layout.save_draft),
            (Focus::Send, self.send_label(), layout.send),
        ] {
            draw_action(canvas, text, m, rect, label, self.focus == focus);
        }
        // The folder sits in a well of the color the panes are, which
        // stands off the row either way a theme runs — lighter than it in
        // a light theme, darker in a dark one — so it reads as something
        // to type in rather than more of the row.
        let inset = (2.0 * m.scale).round();
        let well = Rect {
            x: layout.draft_folder.x,
            y: layout.draft_folder.y + inset,
            w: layout.draft_folder.w,
            h: (layout.draft_folder.h - 2.0 * inset).max(0.0),
        };
        if self.focus == Focus::DraftFolder {
            self.draft_folder.draw_on(canvas, text, m, well, style().pane_bg, &crate::gui::widgets::input_style());
        } else {
            canvas.fill_rect(well, style().pane_bg);
            text.draw_text(
                canvas,
                self.draft_folder.text(),
                well.x + m.pad,
                baseline,
                m.font_size,
                style().text,
                well,
            );
        }
    }

    /// True where typing reaches the body: the focus is on it and no
    /// modal has taken the keyboard off the form.
    pub fn body_has_keys(&self) -> bool {
        self.focus == Focus::Body && self.picker.is_none() && self.closing.question.is_none()
    }

    /// The address suggestions and the modals — the header picker and the
    /// question a send or a close asks — drawn over everything else on the
    /// canvas.
    pub fn draw_overlays(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        layout: &ComposeLayout,
        window: Rect,
    ) {
        if let Some(list) = &self.addresses.open
            && let Some(anchor) = layout.value_rect(self.focus)
        {
            list.draw(canvas, text, m, anchor, window, &crate::gui::widgets::completion_style());
        }
        if let Some(picker) = &self.picker {
            picker.draw(canvas, text, m, window);
        }
        if let Some(modal) = &self.closing.question {
            modal.draw(canvas, text, m, window);
        }
    }

    /// Loads the preview document when the body changed and places the
    /// webview over the preview content rect; `None` hides it (plain-text
    /// body, or a modal over the window).
    ///
    /// `caret_line` is the body line the cursor sits on, and the preview is
    /// kept scrolled to it: the page is rebuilt on every keystroke and a
    /// fresh one starts at the top, which would leave a writer working at
    /// the foot of a long body watching its first paragraph.
    pub fn sync_preview(
        &mut self,
        body: &str,
        caret_line: usize,
        content: Option<Rect>,
        scale: f64,
    ) {
        if self.rendered.view.is_none() {
            return;
        }
        let Some(content) = content else {
            if let Some(view) = &mut self.rendered.view {
                view.set_visible(false);
            }
            return;
        };
        // The document is read before the view is borrowed: it is made of
        // the form's own attachments.
        let html = self.preview_document(body);
        let view = self.rendered.view.as_mut().expect("checked above");
        if html != self.rendered.html {
            self.rendered.revision += 1;
            self.rendered.html = html;
            view.replace(self.rendered.revision, &self.rendered.html, Blocking::NONE);
        }
        view.set_frame(content, scale);
        view.set_visible(true);
        view.follow_line(caret_line);
    }

    /// Takes the preview off the window. It floats above the canvas, so a
    /// composer that stops being drawn has to take it down itself.
    pub fn hide_preview(&mut self) {
        if let Some(view) = &mut self.rendered.view {
            view.set_visible(false);
        }
    }

    /// Asks WebKit for a picture of the preview, and hands over the one
    /// it gave. A recording is the canvas and this view floats above it,
    /// so without the picture a take that writes Markdown records an
    /// empty half. See `App::refresh_recording_stills`.
    #[cfg(demo)]
    pub fn capture_preview_still(&self, window: &std::sync::Arc<winit::window::Window>) {
        if let Some(view) = &self.rendered.view {
            view.capture_still(window);
        }
    }
}
