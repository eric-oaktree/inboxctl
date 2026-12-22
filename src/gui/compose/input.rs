//! Keys and clicks, and what the window has to do about them afterwards.

use super::*;

/// What a press or a click did in the composer, for whatever holds it —
/// a window of its own, or the message pane — to carry out once the form
/// is no longer borrowed.
#[derive(Default)]
pub struct Handled {
    /// The form changed and the frame is owed a redraw.
    pub redraw: bool,
    /// The writer took one of the Send row's actions, or answered the
    /// question a send or a close asked.
    pub finished: Option<ComposeAction>,
    /// An address taken from the suggestion list, to be credited to it.
    pub picked: Option<String>,
    /// The press landed on the body's scrollbar thumb and began a drag.
    pub scroll_drag: bool,
    /// The press was taken for a drag or a selection of the composer's
    /// own, so nothing else may arm a selection on it.
    pub grabbed: bool,
    /// The writer changed what the body goes out as; the choice is what
    /// the next composer opens on, so the caller writes it down.
    pub format_changed: bool,
    /// The writer chose another identity; it is what the next composer
    /// opens on, whether or not this message is ever sent.
    pub identity_chosen: Option<Identity>,
}

/// Key routing inside a composer: Tab/Shift-Tab move between the form's
/// elements, everything else goes to the focused one. `rect` is what the
/// composer is drawn in.
pub fn key(
    compose: &mut ComposeState,
    editor: &mut EditorView,
    press: &KeyPress,
    rect: Rect,
    m: &UiMetrics,
    text: &dyn Measure,
) -> Handled {
    let mut out = Handled::default();
    let layout = layout_in(compose, editor, rect, m, text);
    // Read while the editor is still free of the composer's borrow: a
    // step off the body's first or last line belongs to the form.
    let body_at_top = editor.cursor_at_first_row(layout.body, m, text);
    let body_at_bottom = editor.cursor_at_last_row(layout.body, m, text);
    // A message on the wire is past editing; the form is showing what
    // went out, and takes nothing until the server has answered.
    if compose.sending() {
        return out;
    }
    // A question owns the keyboard until it is answered.
    if compose.closing.question.is_some() {
        out.finished = compose.confirm_key(press);
        out.redraw = true;
        return out;
    }
    // The picker owns the keyboard while it is up.
    if let Some(picker) = &mut compose.picker {
        match picker.key(press) {
            PickerAction::Submit(choice) => compose.add_header(&choice),
            PickerAction::Cancel => compose.picker = None,
            PickerAction::Changed | PickerAction::Pass => {}
        }
        out.redraw = true;
        return out;
    }
    // Address suggestions take the keys that walk and accept them before
    // the form reads those keys as its own.
    let outcome = compose.completion_key(press);
    if outcome.handled() {
        out.identity_chosen = take_identity_signature(compose, editor);
        out.redraw = true;
        out.picked = outcome.taken();
        return out;
    }
    if compose.focus == Focus::Body && editor.command_pending() {
        out.redraw = editor.key(press, layout.body, m, text) == KeyFlow::Handled;
        return out;
    }
    if press.named() == Some(NamedKey::Tab) && !press.cmd && !press.ctrl && !press.alt {
        if press.shift {
            compose.focus_previous();
        } else {
            compose.focus_next();
        }
        out.redraw = true;
        return out;
    }
    if (compose.focus != Focus::Body || editor.map.action(press).is_some())
        && compose.line_step(press, body_at_top, body_at_bottom) {
        out.redraw = true;
        return out;
    }
    let focus = compose.focus;
    if focus == Focus::AddHeader {
        if press.plain() && press.named() == Some(NamedKey::Enter) {
            compose.open_picker();
            out.redraw = true;
        }
        return out;
    }
    // The format row: Enter or Space flips it, the horizontal arrows pick
    // the box on that side.
    if focus == Focus::Format {
        if let Some(format) = format_key(press, compose.format) {
            out.format_changed = format != compose.format;
            compose.format = format;
            out.redraw = out.format_changed;
        }
        return out;
    }
    // The Send row's two actions: Enter takes the focused one.
    if matches!(focus, Focus::Send | Focus::SaveDraft) {
        if press.plain() && press.named() == Some(NamedKey::Enter) {
            out.finished = compose.activate();
            out.redraw = true;
        }
        return out;
    }
    if focus == Focus::AddAttachment {
        if press.plain() && press.named() == Some(NamedKey::Enter) {
            out.redraw = compose.pick_attachments();
        }
        return out;
    }
    // A file on the attachments row: Enter takes it off, and so do the
    // two keys that delete what is under the cursor everywhere else.
    if let Focus::Attachment(index) = focus {
        if press.plain()
            && matches!(
                press.named(),
                Some(NamedKey::Enter | NamedKey::Backspace | NamedKey::Delete)
            )
        {
            out.redraw = compose.remove_attachment(index);
        }
        return out;
    }
    // Backspace in an empty header input removes the row (a Custom value
    // hands the press to its name first).
    if press.plain()
        && press.named() == Some(NamedKey::Backspace)
        && compose.backspace_in_empty_header()
    {
        out.redraw = true;
        return out;
    }
    if let Some(input) = compose.input_mut(focus) {
        // The field answers the clipboard keys, and carries its own
        // history: Cmd-Z takes back an edit to the field it was typed in.
        let action = input.key(press);
        let offering = compose.addresses.open.is_some();
        if action == TextInputAction::Submit {
            compose.focus_next();
        } else if action == TextInputAction::Changed || offering {
            // What the field now reads decides what it offers, and, under
            // From, which identity the message goes out as. Only an edit
            // opens the list. A press that merely walks the cursor, such
            // as the Ctrl-P that arrives on From and finds no row above
            // it, leaves a closed list closed and moves an open one along
            // with the cursor.
            compose.refresh_completion();
        }
        out.identity_chosen = take_identity_signature(compose, editor);
        out.redraw = true;
        return out;
    }
    // Only the body is left.
    if press.cmd && !press.shift && press.key_is('a') {
        out.redraw = editor.select_all();
        return out;
    }
    // A picture on the clipboard is attached rather than typed: the file
    // goes with the message and the body takes the Markdown naming it, so
    // where it sits in the text is where it is read.
    if matches!(editor.map.clip_action(press), Some(ClipAction::Paste))
        && let Some((extension, bytes)) = crate::gui::clipboard::read_image()
    {
        let named = compose.attach_pasted(&extension, bytes);
        editor.paste(&named, layout.body, m, text);
        out.redraw = true;
        return out;
    }
    let revision = editor.revision();
    out.redraw = editor.key(press, layout.body, m, text) == KeyFlow::Handled;
    // An edit that completes a link to a file is where the file is
    // attached, whichever key completed it.
    if editor.revision() != revision {
        compose.attach_linked_files(editor);
    }
    out
}

/// What a plain press on the format row asks for, or None where the key
/// is not one of the row's.
pub(super) fn format_key(press: &KeyPress, current: Format) -> Option<Format> {
    if !press.plain() {
        return None;
    }
    match press.named() {
        Some(NamedKey::Enter | NamedKey::Space) => Some(current.flipped()),
        _ if press.key_is(' ') => Some(current.flipped()),
        Some(NamedKey::ArrowLeft) => Some(Format::Html),
        Some(NamedKey::ArrowRight) => Some(Format::Text),
        _ => None,
    }
}

/// A left press inside the composer: the modals first, then the
/// suggestion list, the splitter, and last the element under the pointer.
pub fn press(
    compose: &mut ComposeState,
    editor: &mut EditorView,
    x: f64,
    y: f64,
    rect: Rect,
    m: &UiMetrics,
    text: &dyn Measure,
) -> Handled {
    let mut out = Handled::default();
    let layout = layout_in(compose, editor, rect, m, text);
    // A message on the wire is past editing; nothing in the form answers
    // a click until the server has answered.
    if compose.sending() {
        return out;
    }
    // A modal takes every click first: the question a send or a close
    // asks, then the header picker. Only under both of them does the
    // suggestion list see one.
    let taken = if compose.closing.question.is_some() || compose.picker.is_some() {
        CompletionOutcome::Ignored
    } else {
        compose.completion_click(x, y, &layout, rect, m)
    };
    if compose.closing.question.is_some() {
        out.finished = compose.confirm_click(x, y, rect, m);
        out.redraw = true;
    } else if let Some(picker) = &mut compose.picker {
        match picker.click(x, y, rect, m) {
            PickerClick::Choose(choice) => compose.add_header(&choice),
            PickerClick::Outside => compose.picker = None,
            PickerClick::Inside => {}
        }
        out.redraw = true;
    } else if taken.handled() {
        // A suggestion under the pointer wins over the row it covers.
        out.identity_chosen = take_identity_signature(compose, editor);
        out.redraw = true;
        out.picked = taken.taken();
    } else if layout.on_splitter(x, y, m) {
        compose.begin_split_drag();
    } else if let Some(focus) = layout.focus_at(x, y, compose) {
        compose.set_focus(focus);
        match focus {
            Focus::AddHeader => compose.open_picker(),
            // A box on the format row picks its format; the label beside
            // them only focuses the row.
            Focus::Format => {
                if let Some(format) = layout.format_at(x, y) {
                    out.format_changed = format != compose.format;
                    compose.format = format;
                }
            }
            // The Send row's actions do what Enter on them does.
            Focus::Send | Focus::SaveDraft => out.finished = compose.activate(),
            Focus::AddAttachment => {
                compose.pick_attachments();
            }
            // The mark at the end of a file's box takes the file off; the
            // name beside it only focuses the file.
            Focus::Attachment(index) => {
                if layout.removes_attachment(index, x, y, m, text) {
                    compose.remove_attachment(index);
                }
            }
            Focus::Body => {
                if editor.scrollbar_pressed(x, y, layout.body, m, text) {
                    out.scroll_drag = true;
                } else {
                    editor.click(x, y, layout.body, m, text);
                }
            }
            _ => {}
        }
        out.redraw = true;
    }
    out.grabbed = out.scroll_drag || editor.selecting() || compose.dragging_split();
    out
}
