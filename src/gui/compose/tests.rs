use super::super::widgets::fixtures::metrics;
use winit::keyboard::Key;
use super::*;
use crate::content::email::{EmailAddress, IdentityOptions};

struct Mono;
impl Measure for Mono {
    fn measure_str(&self, text: &str, _size: f32) -> f64 {
        text.chars().count() as f64 * 8.0
    }
}

/// A composer with no address book and no identities behind it; the
/// tests for either bring their own.
fn composer() -> ComposeState {
    ComposeState::new(
        String::new(),
        DEFAULT_DRAFTS_FOLDER.to_string(),
        Vec::new(),
        Vec::new(),
        None,
    )
}

#[test]
fn a_quote_shows_as_a_bar_and_not_as_an_indent() {
    let page = preview_page("> Can we move it?", markdown::Quote::Markdown);
    assert!(page.contains("<blockquote>"));
    assert!(page.contains("border-left:3px solid #"));
    // The bar replaces the indent rather than adding to it.
    assert!(page.contains("blockquote{margin:0;"));
}

fn composer_with_book() -> ComposeState {
    let book = ["Ada Lovelace <ada@example.com>", "bob@shop.example"]
        .iter()
        .map(|label| Candidate::unused(label))
        .collect();
    ComposeState::new(
        String::new(),
        DEFAULT_DRAFTS_FOLDER.to_string(),
        book,
        Vec::new(),
        None,
    )
}

/// An identity named `name` sending as `address`, carrying whatever
/// the caller hands it.
fn identity(
    name: &str,
    address: &str,
    signature: Option<&str>,
    options: IdentityOptions,
) -> Identity {
    Identity {
        name: name.to_string(),
        from: Mailbox::parse(address),
        signature: signature.map(str::to_string),
        signature_no_separator: false,
        reply_all_include_self: false,
        options,
        reply_line: None,
        signature_position: SignaturePosition::default(),
        reply_position: Default::default(),
        prefer_compose: PreferCompose::default(),
    }
}

fn composer_on(identities: Vec<Identity>) -> ComposeState {
    ComposeState::new(
        mailbox_string(&identities[0].from),
        DEFAULT_DRAFTS_FOLDER.to_string(),
        Vec::new(),
        identities,
        None,
    )
}

/// The two identities the From tests complete against: a work address
/// with everything attached, and a bare alias with nothing.
fn identities() -> Vec<Identity> {
    vec![
        identity(
            "work",
            "Jane Doe <jane@example.com>",
            Some("Jane Doe\nAcme Corp"),
            IdentityOptions {
                reply_to: Some(Mailbox::parse("team@example.com")),
                bcc: vec![Mailbox::parse("archive@example.com")],
                organization: Some("Acme Corp".to_string()),
            },
        ),
        identity("lists", "jane+lists@example.com", None, IdentityOptions::default()),
    ]
}

/// A composer opened on the first of those identities, the way the
/// window opens one.
fn composer_with_identities() -> ComposeState {
    ComposeState::new(
        "Jane Doe <jane@example.com>".to_string(),
        DEFAULT_DRAFTS_FOLDER.to_string(),
        Vec::new(),
        identities(),
        None,
    )
}

/// The extra header rows as `name: value` pairs.
fn rows(compose: &ComposeState) -> Vec<(String, String)> {
    compose
        .extra
        .iter()
        .map(|row| (row.name.text().to_string(), row.value.text().to_string()))
        .collect()
}

/// A press of `key` with no modifier held.
fn plain_press(key: &winit::keyboard::Key) -> KeyPress<'_> {
    KeyPress {
        key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: false,
        alt: false,
    }
}

/// A row of the suggestion list: the label as shown, and the bare
/// address inside its angle brackets.
fn offer(label: &str) -> Offer {
    let addr = match label.split_once('<') {
        Some((_, rest)) => rest.trim_end_matches('>'),
        None => label,
    };
    Offer {
        label: label.to_string(),
        text: label.to_string(),
        addr: addr.to_string(),
    }
}

/// Types into the focused field and reads what it then offers.
fn type_into(compose: &mut ComposeState, typed: &str) {
    let focus = compose.focus;
    compose.input_mut(focus).unwrap().insert(typed);
    compose.refresh_completion();
}

fn layout_for(compose: &ComposeState, preview: bool) -> ComposeLayout {
    let rendering = Rendering { markdown: preview, preview };
    ComposeLayout::new(window_rect(), &metrics(), &Mono, compose, rendering)
}

/// The window the layout tests measure against.
fn window_rect() -> Rect {
    Rect { x: 0.0, y: 0.0, w: 801.0, h: 600.0 }
}

#[test]
fn markdown_splits_the_window_and_plain_text_does_not() {
    let m = metrics();
    let compose = composer();
    let content = content_rect(window_rect(), &m);
    let split = layout_for(&compose, true);
    // The two halves are halves of the inset the form lives in, and
    // each gives up a 4-point gap of window background around the
    // centered 1-point bar.
    let center = (content.w / 2.0).floor();
    assert_eq!(split.fields[0].w, center - 4.0);
    assert_eq!(split.splitter.unwrap().x, content.x + center - 0.5);
    assert_eq!(split.preview.unwrap().x, content.x + center + 4.0);
    assert_eq!(split.preview.unwrap().right(), content.right());

    let full = layout_for(&compose, false);
    assert_eq!(full.fields[0].w, content.w);
    assert_eq!(full.body.w, content.w);
    assert!(full.splitter.is_none() && full.preview.is_none());
}

#[test]
fn the_forms_surface_reaches_the_edges_it_is_given() {
    let compose = composer();
    // No band of window is left around the form.
    assert_eq!(layout_for(&compose, false).surface, window_rect());

    // Beside a preview it stops where the form does, and the gap, the bar
    // and the preview keep the window behind them.
    let split = layout_for(&compose, true);
    assert_eq!(split.surface.x, window_rect().x);
    assert_eq!(split.surface.y, window_rect().y);
    assert_eq!(split.surface.h, window_rect().h);
    assert_eq!(split.surface.right(), split.fields[0].right());
    assert!(split.surface.right() < split.splitter.unwrap().x);
}

#[test]
fn a_message_on_its_way_somewhere_is_in_flight_until_it_fails() {
    let mut compose = composer();
    assert!(!compose.in_flight());
    compose.begin_save();
    assert!(compose.in_flight());
    compose.save_failed("disk full");
    assert!(!compose.in_flight());
    compose.begin_send();
    assert!(compose.in_flight());
}

#[test]
fn the_format_row_sits_under_subject_only_while_markdown_is_detected() {
    let m = metrics();
    let mut compose = composer();
    compose.add_header("Cc");
    let plain = layout_for(&compose, false);
    assert!(plain.format.is_none());
    assert_eq!(plain.extra[0].y, plain.fields[2].bottom());

    let text_only = Rendering { markdown: true, preview: false };
    let shown = ComposeLayout::new(window_rect(), &m, &Mono, &compose, text_only);
    let row = shown.format.expect("the row is there while Markdown is detected");
    assert_eq!(row.y, shown.fields[2].bottom());
    assert_eq!(shown.extra[0].y, row.bottom());
    assert_eq!(shown.add.y, shown.extra[0].bottom());
    // Text goes out alone: no preview, but the row stays to change that.
    assert!(shown.preview.is_none() && shown.splitter.is_none());
    // The boxes are on the row, past the label column, HTML first.
    assert!(shown.format_html.x >= row.x + shown.label_width);
    assert!(shown.format_text.x > shown.format_html.right());
    assert_eq!(shown.format_html.y, row.y);
    assert_eq!(shown.format_at(shown.format_html.x + 1.0, row.y + 1.0), Some(Format::Html));
    assert_eq!(shown.format_at(shown.format_text.x + 1.0, row.y + 1.0), Some(Format::Text));
    assert_eq!(shown.format_at(row.x + 1.0, row.y + 1.0), None);
    assert_eq!(shown.focus_at(row.x + 1.0, row.y + 1.0, &compose), Some(Focus::Format));
    assert_eq!(plain.format_at(shown.format_html.x + 1.0, row.y + 1.0), None);
}

#[test]
fn the_preview_follows_the_format_and_the_row_joins_the_tab_order() {
    let mut compose = composer();
    let markdown = "# Agenda\n\n- soup\n";
    assert_eq!(compose.rendering("plain prose"), Rendering { markdown: false, preview: false });
    assert_eq!(compose.rendering(markdown), Rendering { markdown: true, preview: true });
    compose.set_format(Format::Text);
    assert_eq!(compose.rendering(markdown), Rendering { markdown: true, preview: false });
    assert_eq!(compose.letter(markdown).format, Format::Text);

    // With the row shown, Tab goes Subject, Format, then the headers.
    compose.set_focus(Focus::Subject);
    compose.focus_next();
    assert_eq!(compose.focus, Focus::Format);
    compose.focus_next();
    assert_eq!(compose.focus, Focus::AddHeader);
    compose.focus_previous();
    assert_eq!(compose.focus, Focus::Format);
    // Without it, Subject goes straight on.
    compose.rendering("plain prose");
    compose.set_focus(Focus::Subject);
    compose.focus_next();
    assert_eq!(compose.focus, Focus::AddHeader);
}

#[test]
fn keys_on_the_format_row_flip_it_and_report_the_change() {
    use winit::keyboard::{Key, NamedKey};
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "# Agenda\n\n- soup\n").frameless();
    compose.set_focus(Focus::Format);
    let enter = Key::Named(NamedKey::Enter);
    let handled =
        key(&mut compose, &mut editor, &plain_press(&enter), window_rect(), &metrics(), &Mono);
    assert!(handled.format_changed && handled.redraw);
    assert_eq!(compose.format(), Format::Text);
    // The arrows pick a side; the side already in force is no change.
    let right = Key::Named(NamedKey::ArrowRight);
    let handled =
        key(&mut compose, &mut editor, &plain_press(&right), window_rect(), &metrics(), &Mono);
    assert!(!handled.format_changed);
    let left = Key::Named(NamedKey::ArrowLeft);
    let handled =
        key(&mut compose, &mut editor, &plain_press(&left), window_rect(), &metrics(), &Mono);
    assert!(handled.format_changed);
    assert_eq!(compose.format(), Format::Html);
    // Nothing typed on the row reaches the body.
    let a = Key::Character("a".into());
    key(&mut compose, &mut editor, &plain_press(&a), window_rect(), &metrics(), &Mono);
    assert_eq!(editor.text(), "# Agenda\n\n- soup\n");
}

#[test]
fn a_click_on_a_format_box_picks_it_and_the_label_only_focuses_the_row() {
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "# Agenda\n\n- soup\n").frameless();
    let m = metrics();
    let layout = layout_in(&compose, &editor, window_rect(), &m, &Mono);
    let row = layout.format.expect("shown");
    let at = |compose: &mut ComposeState, editor: &mut EditorView, x: f64| {
        press(compose, editor, x, row.y + 1.0, window_rect(), &m, &Mono)
    };
    let handled = at(&mut compose, &mut editor, layout.format_text.x + 1.0);
    assert!(handled.format_changed);
    assert_eq!(compose.format(), Format::Text);
    assert_eq!(compose.focus, Focus::Format);
    let handled = at(&mut compose, &mut editor, row.x + 1.0);
    assert!(!handled.format_changed);
    assert_eq!(compose.format(), Format::Text);
    let handled = at(&mut compose, &mut editor, layout.format_html.x + 1.0);
    assert!(handled.format_changed);
    assert_eq!(compose.format(), Format::Html);
}

#[test]
fn the_form_is_inset_from_every_window_edge() {
    let m = metrics();
    let window = window_rect();
    let compose = composer();
    let layout = layout_for(&compose, false);
    // Nothing the form draws touches an edge.
    assert!(layout.fields[0].x > window.x);
    assert!(layout.fields[0].y > window.y);
    assert!(layout.fields[0].right() < window.right());
    assert!(layout.send_row.bottom() < window.bottom());
    assert_eq!(layout.fields[0].x, window.x + m.pad);
    assert_eq!(layout.fields[0].y, window.y + m.pad);
    // A click in the margin belongs to no element.
    assert_eq!(layout.focus_at(window.x + 1.0, window.y + 1.0, &compose), None);
}

#[test]
fn the_splitter_is_grabbable_beside_its_bar_and_only_while_the_preview_is_up() {
    let m = metrics();
    let compose = composer();
    let layout = layout_for(&compose, true);
    assert!(layout.on_splitter(397.0, 300.0, &m));
    assert!(!layout.on_splitter(380.0, 300.0, &m));
    assert!(!layout_for(&compose, false).on_splitter(397.0, 300.0, &m));
}

#[test]
fn dragging_the_splitter_moves_the_form_and_the_preview_with_it() {
    let window = Rect { x: 0.0, y: 0.0, w: 800.0, h: 600.0 };
    let at = |compose: &ComposeState| {
        ComposeLayout::new(
            window,
            &metrics(),
            &Mono,
            compose,
            Rendering { markdown: true, preview: true },
        )
    };
    let mut compose = composer();
    assert!(!compose.drag_split_to(600.0, window, &metrics()), "a press starts the drag");

    compose.begin_split_drag();
    assert!(compose.drag_split_to(600.0, window, &metrics()));
    let dragged = at(&compose);
    // The bar lands under the pointer — the form is inset from the
    // window, and the drag reads its fraction from the same inset —
    // and the form and the preview stop a 4-point gap short of it.
    assert_eq!(dragged.splitter.unwrap().x, 599.5);
    assert_eq!(dragged.fields[0].right(), 596.0);
    assert_eq!(dragged.body.right(), 596.0);
    assert_eq!(dragged.preview.unwrap().x, 604.0);

    // Neither side is draggable away to nothing.
    compose.drag_split_to(-200.0, window, &metrics());
    assert_eq!(compose.split(), MIN_SPLIT);
    compose.drag_split_to(2000.0, window, &metrics());
    assert_eq!(compose.split(), MAX_SPLIT);

    assert!(compose.end_split_drag());
    assert!(!compose.end_split_drag());
    assert!(!compose.drag_split_to(400.0, window, &metrics()));
    assert_eq!(compose.split(), MAX_SPLIT);
}

#[test]
fn a_remembered_split_opens_the_composer_where_it_was_left() {
    let mut compose = composer();
    compose.set_split(0.7);
    assert_eq!(compose.split(), 0.7);
    // A file that lost its mind does not take the window with it.
    compose.set_split(f64::NAN);
    assert_eq!(compose.split(), DEFAULT_SPLIT);
    compose.set_split(0.0);
    assert_eq!(compose.split(), MIN_SPLIT);
}

#[test]
fn header_rows_stack_between_subject_and_the_add_row() {
    let m = metrics();
    let mut compose = composer();
    compose.add_header("Cc");
    compose.add_header("Bcc");
    let content = content_rect(window_rect(), &m);
    let layout = layout_for(&compose, false);
    assert_eq!(layout.extra.len(), 2);
    assert_eq!(layout.extra[0].y, content.y + 3.0 * m.header_height);
    assert_eq!(layout.add.y, content.y + 5.0 * m.header_height);
    assert_eq!(layout.attachments.y, layout.add.bottom());
    assert_eq!(layout.body.y, layout.attachments.bottom());
    // The body runs down to the Send row, which keeps the foot of the
    // inset the form lives in.
    assert_eq!(layout.body.bottom(), layout.send_row.y);
    assert_eq!(layout.send_row.bottom(), content.bottom());
}

#[test]
fn send_is_the_widest_box_on_the_row_for_its_length() {
    let m = metrics();
    let compose = composer();
    let layout = layout_for(&compose, false);
    // Both boxes are their label plus padding on each side; Send's is
    // the more generous, so it is wider than its text alone warrants.
    let padding = |box_rect: Rect, label: &str| {
        (box_rect.w - Mono.measure_str(label, m.font_size)) / 2.0
    };
    assert!(
        padding(layout.send, SEND_LABEL)
            > padding(layout.save_draft, SAVE_DRAFT_LABEL)
    );
}

#[test]
fn the_draft_action_leads_the_send_row_and_send_ends_it() {
    let compose = composer();
    let layout = layout_for(&compose, false);
    assert_eq!(layout.save_draft.x, layout.send_row.x);
    assert_eq!(layout.draft_folder.x, layout.save_draft.right());
    // The folder stretches from the draft action to Send, which keeps
    // the far end of the row.
    assert_eq!(layout.draft_folder.right(), layout.send.x);
    assert_eq!(layout.send.right(), layout.send_row.right());
    assert!(layout.save_draft.w > layout.send.w);
}

#[test]
fn the_send_row_narrows_with_the_form_while_the_preview_is_up() {
    let compose = composer();
    let split = layout_for(&compose, true);
    assert_eq!(split.send_row.w, split.fields[0].w);
    assert_eq!(split.send.right(), split.send_row.right());
    assert!(split.draft_folder.w > 0.0);
}

#[test]
fn clicks_land_on_the_element_under_them() {
    let mut compose = composer();
    compose.add_header("Cc");
    compose.add_header("Custom");
    let layout = layout_for(&compose, false);
    let at = |x, y| layout.focus_at(x, y, &compose);
    let x = layout.fields[0].x + 2.0;
    assert_eq!(at(x, layout.fields[0].y + 1.0), Some(Focus::From));
    assert_eq!(at(x, layout.fields[1].y + 1.0), Some(Focus::To));
    assert_eq!(at(x, layout.fields[2].y + 1.0), Some(Focus::Subject));
    // A picked header's label column is inert; its value has focus.
    assert_eq!(at(10.0, layout.extra[0].y + 1.0), Some(Focus::HeaderValue(0)));
    // A Custom header's label column is its editable name.
    assert_eq!(at(10.0, layout.extra[1].y + 1.0), Some(Focus::HeaderName(1)));
    assert_eq!(at(200.0, layout.extra[1].y + 1.0), Some(Focus::HeaderValue(1)));
    assert_eq!(at(10.0, layout.add.y + 1.0), Some(Focus::AddHeader));
    assert_eq!(at(10.0, layout.body.y + 1.0), Some(Focus::Body));
    let send_y = layout.send_row.y + 1.0;
    assert_eq!(at(layout.send.x + 1.0, send_y), Some(Focus::Send));
    assert_eq!(at(layout.save_draft.x + 1.0, send_y), Some(Focus::SaveDraft));
    assert_eq!(at(layout.draft_folder.x + 1.0, send_y), Some(Focus::DraftFolder));
}

#[test]
fn focus_cycles_through_headers_in_order() {
    let mut compose = composer();
    compose.add_header("Cc");
    compose.add_header("Custom");
    compose.focus = Focus::Subject;
    let forward = [
        Focus::HeaderValue(0),
        Focus::HeaderName(1),
        Focus::HeaderValue(1),
        Focus::AddHeader,
        Focus::AddAttachment,
        Focus::Body,
        Focus::SaveDraft,
        Focus::DraftFolder,
        Focus::Send,
        Focus::From,
    ];
    for expected in forward {
        compose.focus_next();
        assert_eq!(compose.focus, expected);
    }
    // Tab wraps at both ends.
    compose.focus_previous();
    assert_eq!(compose.focus, Focus::Send);
}

#[test]
fn the_picker_offers_unused_standard_headers_plus_custom() {
    let mut compose = composer();
    compose.add_header("Cc");
    compose.open_picker();
    let picker = compose.picker.as_ref().unwrap();
    // Cc is taken; Bcc, Reply-To and Custom remain.
    assert_eq!(picker.item_labels(), vec!["Bcc", "Reply-To", "Custom"]);
}

#[test]
fn picking_a_header_focuses_its_value_and_custom_its_name() {
    let mut compose = composer();
    compose.add_header("Cc");
    assert_eq!(compose.focus, Focus::HeaderValue(0));
    assert!(!compose.extra[0].custom);
    assert_eq!(compose.extra[0].name.text(), "Cc");

    compose.add_header("Custom");
    assert_eq!(compose.focus, Focus::HeaderName(1));
    assert!(compose.extra[1].custom);
    assert_eq!(compose.extra[1].name.text(), "");
}

#[test]
fn backspace_in_an_empty_header_removes_it() {
    let mut compose = composer();
    compose.add_header("Cc");
    compose.add_header("Bcc");
    compose.focus = Focus::HeaderValue(1);
    assert!(compose.backspace_in_empty_header());
    assert_eq!(compose.extra.len(), 1);
    assert_eq!(compose.focus, Focus::HeaderValue(0));

    assert!(compose.backspace_in_empty_header());
    assert!(compose.extra.is_empty());
    assert_eq!(compose.focus, Focus::Subject);
}

#[test]
fn backspace_in_a_custom_value_returns_to_its_name_first() {
    let mut compose = composer();
    compose.add_header("Custom");
    compose.extra[0].name.insert("X-List");
    compose.focus = Focus::HeaderValue(0);
    assert!(compose.backspace_in_empty_header());
    assert_eq!(compose.focus, Focus::HeaderName(0));
    assert_eq!(compose.extra.len(), 1);
}

#[test]
fn backspace_with_text_in_the_input_is_ordinary_editing() {
    let mut compose = composer();
    compose.add_header("Cc");
    compose.extra[0].value.insert("a@b.c");
    compose.focus = Focus::HeaderValue(0);
    assert!(!compose.backspace_in_empty_header());
}

#[test]
fn ctrl_n_and_p_walk_the_form_rows_but_not_the_body() {
    use winit::keyboard::Key;
    let mut compose = composer();
    compose.add_header("Cc");
    compose.focus = Focus::Subject;
    let n = Key::Character("n".into());
    let p = Key::Character("p".into());
    let ctrl = |key| KeyPress {
        key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: true,
        alt: false,
    };
    assert!(compose.line_step(&ctrl(&n), false, false));
    assert_eq!(compose.focus, Focus::HeaderValue(0));

    assert!(compose.line_step(&ctrl(&p), false, false));
    assert_eq!(compose.focus, Focus::Subject);

    compose.focus = Focus::Body;
    assert!(!compose.line_step(&ctrl(&n), false, false));
    assert!(!compose.line_step(&ctrl(&p), false, false));
    assert_eq!(compose.focus, Focus::Body);
}

#[test]
fn ctrl_p_on_the_bodys_first_line_returns_to_the_form() {
    use winit::keyboard::Key;
    let mut compose = composer();
    compose.focus = Focus::Body;
    let key = Key::Character("p".into());
    let p = KeyPress {
        key: &key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: true,
        alt: false,
    };
    assert!(compose.line_step(&p, true, false));
    assert_eq!(compose.focus, Focus::AddAttachment);
}

#[test]
fn ctrl_n_on_the_bodys_last_line_reaches_the_send_row() {
    use winit::keyboard::Key;
    let mut compose = composer();
    compose.focus = Focus::Body;
    let key = Key::Character("n".into());
    let n = KeyPress {
        key: &key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: true,
        alt: false,
    };
    // A line below to go to keeps the press in the body.
    assert!(!compose.line_step(&n, false, false));
    assert_eq!(compose.focus, Focus::Body);

    assert!(compose.line_step(&n, false, true));
    assert_eq!(compose.focus, Focus::SaveDraft);
    // From there the row's own elements follow, in the order it reads.
    assert!(compose.line_step(&n, false, false));
    assert_eq!(compose.focus, Focus::DraftFolder);
    assert!(compose.line_step(&n, false, false));
    assert_eq!(compose.focus, Focus::Send);
    // Send is the last stop: there is nothing below to step to.
    assert!(!compose.line_step(&n, false, false));
    assert_eq!(compose.focus, Focus::Send);
}

#[test]
fn walking_lines_stops_at_the_form_ends_where_tab_would_wrap() {
    use winit::keyboard::Key;
    let mut compose = composer();
    compose.set_focus(Focus::From);
    let key = Key::Character("p".into());
    let p = KeyPress {
        key: &key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: true,
        alt: false,
    };
    assert!(!compose.line_step(&p, false, false));
    assert_eq!(compose.focus, Focus::From);

    // Tab is the one that goes round.
    compose.focus_previous();
    assert_eq!(compose.focus, Focus::Send);
}

#[test]
fn send_asks_before_it_goes_and_the_answer_decides() {
    use winit::keyboard::{Key, NamedKey};
    let mut compose = composer();
    compose.set_focus(Focus::Send);
    assert_eq!(compose.activate(), None);
    assert!(compose.closing.question.is_some());

    // Escape leaves the message where it was.
    let escape = Key::Named(NamedKey::Escape);
    assert_eq!(compose.confirm_key(&plain_press(&escape)), None);
    assert!(compose.closing.question.is_none());

    // Taking the question's first answer sends.
    compose.activate();
    let enter = Key::Named(NamedKey::Enter);
    assert_eq!(compose.confirm_key(&plain_press(&enter)), Some(ComposeAction::Send));
    assert!(compose.closing.question.is_none());
}

#[test]
fn send_goes_unasked_when_the_question_is_switched_off() {
    let mut compose = composer();
    compose.closing.on_send = false;
    compose.set_focus(Focus::Send);
    assert_eq!(compose.activate(), Some(ComposeAction::Send));
    assert!(compose.closing.question.is_none());
    // Save Draft never asked, and still does not.
    compose.set_focus(Focus::SaveDraft);
    assert_eq!(compose.activate(), Some(ComposeAction::SaveDraft));
}

#[test]
fn a_close_goes_unasked_when_the_question_is_switched_off() {
    let mut compose = composer();
    compose.closing.on_discard = false;
    assert!(compose.close_requested("Ready when you are."));
    assert!(compose.closing.question.is_none());
    // A message with the transport still waits for its answer.
    compose.begin_send();
    assert!(!compose.close_requested("Ready when you are."));
}

#[test]
fn the_form_hands_the_transport_every_row_it_holds() {
    let mut compose = composer();
    compose.from = TextInput::new("Jane Doe <jane@example.com>".to_string());
    compose.to = TextInput::new("ada@example.com".to_string());
    compose.subject = TextInput::new("Lunch".to_string());
    compose.add_header("Cc");
    compose.input_mut(Focus::HeaderValue(0)).unwrap().set_text("bob@shop.example".into());
    compose.reply.in_reply_to = Some("<a@x>".to_string());
    // The body belongs to the editor beside the form, so it comes in
    // rather than out.
    let letter = compose.letter("One o'clock?");
    assert_eq!(letter.from, "Jane Doe <jane@example.com>");
    assert_eq!(letter.subject, "Lunch");
    assert_eq!(letter.extra, [("Cc".to_string(), "bob@shop.example".to_string())]);
    assert_eq!(letter.in_reply_to.as_deref(), Some("<a@x>"));
    assert_eq!(letter.body, "One o'clock?");
    // Which of the rows are recipients is the message's business.
    let envelope = letter.envelope().expect("the form is addressed");
    assert_eq!(envelope.sender, "jane@example.com");
    assert_eq!(envelope.recipients, ["ada@example.com", "bob@shop.example"]);
}

#[test]
fn a_message_on_the_wire_holds_the_form_and_a_refusal_gives_it_back() {
    let mut compose = composer();
    compose.set_focus(Focus::Send);
    compose.begin_send();
    assert!(compose.sending());
    assert_eq!(compose.send_label(), SENDING_LABEL);
    // The window cannot be closed out from under a message that is
    // neither sent nor not sent.
    assert!(!compose.close_requested("Ready when you are."));
    assert!(compose.closing.question.is_none());

    compose.send_failed("The server said 550 relay not permitted.");
    assert!(!compose.sending());
    assert_eq!(compose.send_label(), SEND_LABEL);
    let question = compose.closing.question.as_ref().expect("the reason is up");
    assert_eq!(question.choice_labels(), ["OK"]);
    // The one answer dismisses the reason and leaves the message in
    // the form to be corrected.
    use winit::keyboard::{Key, NamedKey};
    let enter = Key::Named(NamedKey::Enter);
    assert_eq!(compose.confirm_key(&plain_press(&enter)), None);
    assert!(compose.closing.question.is_none());
}

#[test]
fn save_draft_is_its_own_answer_and_names_the_folder() {
    let mut compose = composer();
    compose.set_focus(Focus::SaveDraft);
    assert_eq!(compose.activate(), Some(ComposeAction::SaveDraft));
    assert!(compose.closing.question.is_none());

    compose.set_focus(Focus::DraftFolder);
    compose.input_mut(Focus::DraftFolder).unwrap().set_text("  INBOX.Drafts  ".into());
    assert_eq!(compose.draft_folder(), "INBOX.Drafts");
}

#[test]
fn a_close_asked_for_twice_is_taken_as_meant() {
    let mut compose = composer();
    let body = "Ready when you are.";
    // The first one asks.
    assert!(!compose.close_requested(body));
    assert!(compose.closing.question.is_some());
    // Asked again with the question still up, the window goes rather
    // than the question being put up over itself.
    assert!(compose.close_requested(body));
}

#[test]
fn a_form_with_nothing_in_it_closes_without_a_question() {
    let mut compose = composer();
    assert!(compose.is_empty(""));
    assert!(compose.close_requested(""));
    assert!(compose.closing.question.is_none());

    // The signature the identity put under the body is not writing.
    let signed = with_signature("", "Jane Doe\nAcme Corp", Default::default());
    assert!(compose.is_empty(&signed));
    assert!(compose.close_requested(&signed));
    assert!(compose.closing.question.is_none());
}

#[test]
fn anything_written_in_the_form_brings_the_question_back() {
    let filled = |fill: fn(&mut ComposeState)| {
        let mut compose = composer();
        fill(&mut compose);
        compose
    };
    let cases = [
        filled(|compose| compose.to.set_text("ada@example.com".into())),
        filled(|compose| compose.subject.set_text("Lunch".into())),
        filled(|compose| {
            compose.extra.push(ExtraHeader {
                name: TextInput::new("Cc".to_string()),
                custom: false,
                value: TextInput::new("bo@example.test".to_string()),
            })
        }),
        filled(|compose| compose.attachments.push(attached("notes.pdf"))),
    ];
    for mut compose in cases {
        assert!(!compose.is_empty(""));
        assert!(!compose.close_requested(""));
        assert!(compose.closing.question.is_some());
    }

    // And so does a body with something of the writer's in it.
    let mut compose = composer();
    assert!(!compose.is_empty("Lunch on Friday?"));
    assert!(!compose.close_requested("Lunch on Friday?"));
    assert!(compose.closing.question.is_some());
}

#[test]
fn a_reply_nothing_was_written_into_closes_without_a_question() {
    let mut compose = composer();
    let draft = reply_draft();
    let quote = draft.body.clone();
    compose.apply(draft);
    // The recipients, the subject and the quote came with the reply;
    // none of them is the writer's.
    assert!(compose.is_empty(&quote));
    assert!(compose.close_requested(&quote));
    assert!(compose.closing.question.is_none());

    // A line written above the quote is, and is worth a question.
    let written = format!("Friday works.\n{quote}");
    assert!(!compose.is_empty(&written));
    assert!(!compose.close_requested(&written));
    assert!(compose.closing.question.is_some());
}

#[test]
fn a_draft_taken_up_again_is_not_empty() {
    let mut compose = composer();
    let draft = Draft { editing: Some(7), ..reply_draft() };
    let body = draft.body.clone();
    compose.apply(draft);
    // Every line of a saved draft was written by whoever saved it.
    assert!(!compose.is_empty(&body));
    assert!(!compose.close_requested(&body));
    assert!(compose.closing.question.is_some());
}

#[test]
fn a_draft_that_names_its_folder_is_saved_back_there() {
    let folder = crate::sync::mcp_send::FOLDER;
    let mut compose = composer();
    compose.apply(Draft { editing: Some(7), folder: Some(folder.to_string()), ..reply_draft() });
    assert_eq!(compose.draft_folder().trim_start_matches('/'), folder);
}

#[test]
fn a_template_reads_like_a_draft_and_writes_like_a_new_message() {
    let mut compose = composer();
    let draft = Draft { editing: Some(7), template: true, ..reply_draft() };
    let body = draft.body.clone();
    compose.apply(draft);
    // Neither a save nor a send replaces or drops the template's row.
    assert_eq!(compose.editing(), None);
    // Its lines are still the writer's own.
    assert!(!compose.is_empty(&body));

    let mut edited = composer();
    edited.apply(Draft { editing: Some(7), ..reply_draft() });
    assert_eq!(edited.editing(), Some(7));
}

#[test]
fn clicking_away_keeps_what_was_written_and_drops_an_empty_form() {
    let compose = composer();
    assert_eq!(compose.leave(""), Some(ComposeAction::Discard));
    assert_eq!(compose.leave("Written."), Some(ComposeAction::SaveDraft));
}

#[test]
fn clicking_away_saves_a_draft_once() {
    let mut compose = composer();
    compose.begin_save();
    assert_eq!(compose.leave("Written."), None);
    // A save that failed leaves its note up; once that is answered
    // the next click away tries again.
    compose.save_failed("no account");
    assert_eq!(compose.leave("Written."), None);
    compose.closing.question = None;
    assert_eq!(compose.leave("Written."), Some(ComposeAction::SaveDraft));
}

#[test]
fn clicking_away_leaves_a_message_on_the_wire_alone() {
    let mut compose = composer();
    compose.begin_send();
    assert_eq!(compose.leave("Written."), None);
}

#[test]
fn closing_offers_the_draft_and_the_discard() {
    use winit::keyboard::{Key, NamedKey};
    let mut compose = composer();
    compose.open_picker();
    compose.confirm_close();
    // The question replaces whatever was up.
    assert!(compose.picker.is_none());
    let modal = compose.closing.question.as_ref().unwrap();
    assert_eq!(modal.choice_labels().len(), 3);

    let down = Key::Named(NamedKey::ArrowDown);
    let enter = Key::Named(NamedKey::Enter);
    // Enter right after the close discards.
    assert_eq!(compose.confirm_key(&plain_press(&enter)), Some(ComposeAction::Discard));

    compose.confirm_close();
    compose.confirm_key(&plain_press(&down));
    assert_eq!(compose.confirm_key(&plain_press(&enter)), Some(ComposeAction::SaveDraft));

    // The last answer is the one that changes nothing.
    compose.confirm_close();
    compose.confirm_key(&plain_press(&down));
    compose.confirm_key(&plain_press(&down));
    assert_eq!(compose.confirm_key(&plain_press(&enter)), None);
    assert!(compose.closing.question.is_none());
}

#[test]
fn a_click_on_the_question_answers_it_and_one_beside_it_dismisses_it() {
    let m = metrics();
    let window = Rect { x: 0.0, y: 0.0, w: 801.0, h: 600.0 };
    let mut compose = composer();
    compose.set_focus(Focus::Send);
    compose.activate();
    // The question and its two answers are centered in the upper
    // third; the first answer sits one row under the question.
    let modal_height = m.header_height + 2.0 * m.row_height;
    let y = (window.h - modal_height) / 3.0 + m.header_height + m.row_height / 2.0;
    assert_eq!(
        compose.confirm_click(window.w / 2.0, y, window, &m),
        Some(ComposeAction::Send)
    );

    compose.activate();
    assert_eq!(compose.confirm_click(2.0, window.h - 2.0, window, &m), None);
    assert!(compose.closing.question.is_none());
}

#[test]
fn to_cc_and_bcc_complete_addresses_and_subject_does_not() {
    let mut compose = composer_with_book();
    type_into(&mut compose, "ada");
    assert!(compose.addresses.open.is_some());

    compose.add_header("Bcc");
    type_into(&mut compose, "ada");
    assert!(compose.addresses.open.is_some());

    // A custom header typed as an address header completes too.
    compose.add_header("Custom");
    compose.extra[1].name.insert("cc");
    compose.set_focus(Focus::HeaderValue(1));
    type_into(&mut compose, "ada");
    assert!(compose.addresses.open.is_some());

    // A custom header that is not one, and Subject, offer nothing.
    compose.extra[1].name.set_text("X-List".into());
    compose.refresh_completion();
    assert!(compose.addresses.open.is_none());

    compose.set_focus(Focus::Subject);
    type_into(&mut compose, "ada");
    assert!(compose.addresses.open.is_none());
}

#[test]
fn accepting_replaces_the_recipient_the_cursor_is_in() {
    let mut compose = composer_with_book();
    type_into(&mut compose, "ada");
    let outcome = compose.accept_completion(&offer("Ada Lovelace <ada@example.com>"));
    // The accepted recipient is the last one, so the separator for
    // the next one comes with it.
    assert_eq!(compose.to.text(), "Ada Lovelace <ada@example.com>, ");
    assert!(compose.addresses.open.is_none());
    // The bare address goes back to the caller to be credited.
    assert_eq!(outcome, CompletionOutcome::Took("ada@example.com".into()));

    // Typing on from there completes the second recipient alone.
    type_into(&mut compose, "shop");
    assert!(compose.addresses.open.is_some());
    compose.accept_completion(&offer("bob@shop.example"));
    assert_eq!(
        compose.to.text(),
        "Ada Lovelace <ada@example.com>, bob@shop.example, "
    );
}

#[test]
fn a_choice_counts_for_the_next_recipient_of_the_same_message() {
    // Two addresses a query cannot separate; the book's order puts
    // Ada second. Choosing her once moves her ahead of him for the
    // recipient typed after her, without waiting for a new composer.
    let book = ["bo@shop.example", "Ada Bo <ada@bo.example>"]
        .iter()
        .map(|label| Candidate::unused(label))
        .collect();
    let mut compose = ComposeState::new(
        String::new(),
        DEFAULT_DRAFTS_FOLDER.to_string(),
        book,
        Vec::new(),
        None,
    );
    type_into(&mut compose, "bo");
    assert_eq!(
        compose.addresses.open.as_ref().unwrap().labels()[0],
        "bo@shop.example"
    );

    // The book here stands for each address by its whole label, so
    // that is what the choice credits.
    compose.accept_completion(&Offer {
        label: "Ada Bo <ada@bo.example>".into(),
        text: "Ada Bo <ada@bo.example>".into(),
        addr: "Ada Bo <ada@bo.example>".into(),
    });
    type_into(&mut compose, "bo");
    assert_eq!(
        compose.addresses.open.as_ref().unwrap().labels()[0],
        "Ada Bo <ada@bo.example>"
    );
}

#[test]
fn a_recipient_between_others_keeps_the_commas_around_it() {
    use winit::keyboard::{Key, NamedKey};
    let mut compose = composer_with_book();
    compose.to.set_text("first@example.com, ad, last@example.com".into());
    // set_text leaves the cursor at the end; put it after "ad".
    let left = Key::Named(NamedKey::ArrowLeft);
    let press = KeyPress {
        key: &left,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: false,
        alt: false,
    };
    for _ in 0.."last@example.com".chars().count() + 2 {
        compose.to.key(&press);
    }
    compose.refresh_completion();
    assert!(compose.addresses.open.is_some());
    compose.accept_completion(&offer("Ada Lovelace <ada@example.com>"));
    assert_eq!(
        compose.to.text(),
        "first@example.com, Ada Lovelace <ada@example.com>, last@example.com"
    );
}

#[test]
fn escape_keeps_the_list_down_for_the_recipient_being_written() {
    use winit::keyboard::Key;

    let mut compose = composer_with_book();
    type_into(&mut compose, "ada");
    assert!(compose.addresses.open.is_some());
    // What a script driving the form reads before it presses Tab.
    assert!(compose.completing());

    let escape = Key::Named(NamedKey::Escape);
    assert_eq!(
        compose.completion_key(&plain_press(&escape)),
        CompletionOutcome::Handled
    );
    assert!(compose.addresses.open.is_none());
    assert!(!compose.completing());

    // Typing on in the address Escape was pressed over does not bring
    // the list back — this is an address the book does not have.
    type_into(&mut compose, "m@example.org");
    assert!(compose.addresses.open.is_none());

    // The next recipient is a new question, and gets an answer.
    type_into(&mut compose, ", ada");
    assert!(compose.addresses.open.is_some());
}

#[test]
fn leaving_the_field_takes_the_escape_with_it() {
    use winit::keyboard::Key;

    let mut compose = composer_with_book();
    type_into(&mut compose, "ada");
    let escape = Key::Named(NamedKey::Escape);
    compose.completion_key(&plain_press(&escape));
    assert!(compose.addresses.open.is_none());

    // Coming back to the field asks again: Escape put away the list
    // that was up, not the field's completion for good.
    compose.focus_next();
    compose.set_focus(Focus::To);
    compose.refresh_completion();
    assert!(compose.addresses.open.is_some());
}

#[test]
fn a_blank_recipient_and_a_field_left_behind_offer_nothing() {
    let mut compose = composer_with_book();
    type_into(&mut compose, "ada, ");
    assert!(compose.addresses.open.is_none());

    type_into(&mut compose, "bob");
    assert!(compose.addresses.open.is_some());
    // Moving on puts the list away with the field it belonged to.
    compose.focus_next();
    assert!(compose.addresses.open.is_none());
}

#[test]
fn the_suggestion_list_hangs_off_the_field_it_completes() {
    let mut compose = composer_with_book();
    compose.add_header("Cc");
    let layout = layout_for(&compose, false);
    // The list sits over the field's text, not its label.
    let to = layout.value_rect(Focus::To).unwrap();
    assert_eq!(to.x, layout.fields[1].x + layout.label_width);
    assert_eq!(to.y, layout.fields[1].y);
    assert_eq!(layout.value_rect(Focus::HeaderValue(0)).unwrap().y, layout.extra[0].y);
    assert!(layout.value_rect(Focus::Body).is_none());
    assert!(layout.value_rect(Focus::AddHeader).is_none());
}

#[test]
fn the_preview_page_takes_the_themes_pane_color_and_renders_the_markdown() {
    let page = preview_page("# Hi", markdown::Quote::Markdown);
    let bg = style().pane_bg;
    assert!(page.contains(&format!("background:#{:02x}{:02x}{:02x}", bg.r, bg.g, bg.b)));
    assert!(page.contains("<h1>Hi</h1>"));
}

#[test]
fn the_preview_page_marks_the_line_each_block_came_from() {
    let page = preview_page("# Hi\n\nSan Francisco\n", markdown::Quote::Markdown);
    let heading = page.find(&markdown::line_id(0)).expect("heading");
    let last = page.find(&markdown::line_id(2)).expect("last line");
    assert!(heading < last);
}

fn reply_draft() -> Draft {
    Draft {
        to: "Anna <anna@example.test>".to_string(),
        cc: "Bo <bo@example.test>".to_string(),
        subject: "Re: Review".to_string(),
        body: "\n\nOn ... wrote:\n> original".to_string(),
        in_reply_to: Some("<a1@example.test>".to_string()),
        references: Some("<a1@example.test>".to_string()),
        attachments: Vec::new(),
        editing: None,
        template: false,
        quote: markdown::Quote::Markdown,
        attribution: Some("On ... wrote:".to_string()),
        reply_position: ReplyPosition::Before,
        folder: None,
    }
}

fn attached(name: &str) -> Attachment {
    Attachment::listed(AttachedFile {
        file_name: name.to_string(),
        mime_type: "application/pdf".to_string(),
        size_bytes: 12,
    })
}

#[test]
fn a_reply_fills_the_form_and_puts_cc_on_a_header_row() {
    let mut compose = composer();
    compose.apply(reply_draft());
    assert_eq!(compose.to.text(), "Anna <anna@example.test>");
    assert_eq!(compose.subject.text(), "Re: Review");
    assert_eq!(compose.extra.len(), 1);
    assert_eq!(compose.extra[0].name.text(), "Cc");
    assert_eq!(compose.extra[0].value.text(), "Bo <bo@example.test>");
    // A picked header, so its name is not editable and the picker
    // will not offer Cc a second time.
    assert!(!compose.extra[0].custom);
    compose.open_picker();
    assert!(!compose.picker.as_ref().unwrap().item_labels().contains(&"Cc"));
}

#[test]
fn a_draft_without_cc_adds_no_header_row() {
    let mut compose = composer();
    compose.apply(Draft { cc: String::new(), ..reply_draft() });
    assert!(compose.extra.is_empty());
}

#[test]
fn the_threading_headers_ride_along_without_a_row_of_their_own() {
    let mut compose = composer();
    compose.apply(reply_draft());
    assert_eq!(compose.reply.in_reply_to.as_deref(), Some("<a1@example.test>"));
    assert_eq!(compose.reply.references.as_deref(), Some("<a1@example.test>"));
    // Only Cc took a row; In-Reply-To and References are not headers
    // the reader edits.
    assert_eq!(compose.extra.len(), 1);
}

#[test]
fn focus_starts_where_there_is_something_to_do() {
    // A reply is addressed already, so the reader writes.
    let mut reply = composer();
    reply.apply(reply_draft());
    assert_eq!(reply.focus, Focus::Body);

    // A forward has no recipient yet.
    let mut forward = composer();
    forward.apply(Draft { to: String::new(), cc: String::new(), ..reply_draft() });
    assert_eq!(forward.focus, Focus::To);
}

#[test]
fn the_attached_files_take_the_row_above_the_body() {
    let mut compose = composer();
    compose.apply(Draft {
        attachments: vec![attached("invoice.pdf"), attached("chart.png")],
        ..reply_draft()
    });
    let names: Vec<&str> =
        compose.attachments.iter().map(Attachment::file_name).collect();
    assert_eq!(names, ["invoice.pdf", "chart.png"]);

    let layout = layout_for(&compose, false);
    let row = layout.attachments;
    assert_eq!(row.y, layout.add.bottom());
    assert_eq!(layout.body.y, row.bottom());
    assert_eq!(layout.body.bottom(), layout.send_row.y);
    // A box per file, after the label and in the order they were
    // attached, all ahead of the file picker; a click on one focuses
    // that file.
    assert_eq!(layout.attached.len(), 2);
    assert!(layout.attached[0].x > row.x);
    assert!(layout.attached[1].x >= layout.attached[0].right());
    assert!(layout.attached[1].right() <= layout.add_attachment.x);
    for (index, at) in layout.attached.iter().enumerate() {
        assert_eq!(
            layout.focus_at(at.x + 1.0, at.y + 1.0, &compose),
            Some(Focus::Attachment(index))
        );
    }
    // The rest of the row is inert, and a click on it does not fall
    // through to the body below it either.
    assert_eq!(layout.focus_at(row.x + 1.0, row.y + 1.0, &compose), None);
}

#[test]
fn a_composer_with_no_attachments_keeps_the_row_for_the_file_picker() {
    let mut compose = composer();
    compose.apply(reply_draft());
    let layout = layout_for(&compose, false);
    assert!(layout.attached.is_empty());
    assert_eq!(layout.body.y, layout.attachments.bottom());
    assert_eq!(layout.add_attachment.right(), layout.attachments.right());
}

#[test]
fn a_file_is_taken_off_by_the_mark_at_the_end_of_its_box() {
    let mut compose = composer();
    compose.apply(Draft {
        attachments: vec![attached("invoice.pdf"), attached("chart.png")],
        ..reply_draft()
    });
    let layout = layout_for(&compose, false);
    let first = layout.attached[0];
    let m = metrics();
    // The name only focuses the file; the mark at the end takes it off.
    assert!(!layout.removes_attachment(0, first.x + 1.0, first.y + 1.0, &m, &Mono));
    assert!(layout.removes_attachment(0, first.right() - 1.0, first.y + 1.0, &m, &Mono));

    compose.set_focus(Focus::Attachment(0));
    assert!(compose.remove_attachment(0));
    let names: Vec<&str> =
        compose.attachments.iter().map(Attachment::file_name).collect();
    assert_eq!(names, ["chart.png"]);
    // The file that took its place is the one now focused.
    assert_eq!(compose.focus, Focus::Attachment(0));
    assert!(compose.remove_attachment(0));
    // With none left the focus stays on the row, at the file picker.
    assert_eq!(compose.focus, Focus::AddAttachment);
    assert!(!compose.remove_attachment(0));
}

#[test]
fn every_attached_file_is_a_tab_stop_between_the_header_row_and_the_file_picker() {
    let mut compose = composer();
    compose.apply(Draft {
        attachments: vec![attached("invoice.pdf"), attached("chart.png")],
        ..reply_draft()
    });
    compose.set_focus(Focus::AddHeader);
    for expected in [
        Focus::Attachment(0),
        Focus::Attachment(1),
        Focus::AddAttachment,
        Focus::Body,
        Focus::SaveDraft,
    ] {
        compose.focus_next();
        assert_eq!(compose.focus, expected);
    }
    // And back the way it came.
    compose.focus_previous();
    assert_eq!(compose.focus, Focus::Body);
}

#[test]
fn the_file_picker_ends_the_attachments_row() {
    let compose = composer();
    let layout = layout_for(&compose, false);
    assert_eq!(layout.add_attachment.y, layout.attachments.y);
    assert_eq!(layout.add_attachment.right(), layout.attachments.right());
    assert_eq!(
        layout.focus_at(layout.add_attachment.x + 1.0, layout.attachments.y + 1.0, &compose),
        Some(Focus::AddAttachment)
    );
}

#[test]
fn a_dropped_file_is_attached_under_its_own_name() {
    let mut compose = composer();
    let dir = std::env::temp_dir().join(format!("inboxctl-attach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to drop from");
    let path = dir.join("notes.md");
    std::fs::write(&path, b"# Notes").expect("a file to drop");
    assert!(compose.attach_path(&path));
    assert_eq!(compose.attachments[0].file_name(), "notes.md");
    assert_eq!(compose.attachments[0].file.mime_type, "text/markdown");
    assert_eq!(compose.attachments[0].file.size_bytes, 7);
    assert_eq!(compose.attachments[0].bytes.as_deref(), Some(&b"# Notes"[..]));
    assert!(!compose.attachments[0].inline);
    // The same file again is attached under a name of its own, so the
    // two are told apart wherever the message names them.
    assert!(compose.attach_path(&path));
    assert_eq!(compose.attachments[1].file_name(), "notes (2).md");
    // What is not there is not attached.
    assert!(!compose.attach_path(&dir.join("gone.md")));
    assert_eq!(compose.attachments.len(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_links_in_a_body_that_read_as_paths_are_found_with_their_spans() {
    let body = "see [notes](/tmp/notes.md) and ![](shot.png)\n[web](https://x.y/z) [m](mailto:a@b)\n[a b](<~/Screen Shot.png>) [](~/f)";
    let links = file_links(body);
    assert_eq!(links.len(), 4);
    assert_eq!(links[2].target, "~/Screen Shot.png");
    assert_eq!(links[2].text, "a b");
    assert_eq!(&body.lines().next().unwrap()[links[0].bytes.clone()], "[notes](/tmp/notes.md)");
    assert_eq!(links[0].text, "notes");
    assert_eq!(links[0].target, "/tmp/notes.md");
    assert!(!links[0].picture);
    assert_eq!(&body.lines().next().unwrap()[links[1].bytes.clone()], "![](shot.png)");
    assert!(links[1].picture);
    assert_eq!(links[1].text, "");
    assert_eq!(links[3].row, 2);
    assert_eq!(links[3].target, "~/f");
}

#[test]
fn a_link_to_a_file_on_disk_attaches_it_and_names_the_attachment() {
    let dir = std::env::temp_dir().join(format!("inboxctl-linked-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to link into");
    std::fs::write(dir.join("notes.md"), b"# Notes").expect("a file to link");
    std::fs::write(dir.join("shot.png"), b"PNG").expect("a picture to link");
    let notes = dir.join("notes.md").display().to_string();
    let shot = dir.join("shot.png").display().to_string();
    let gone = dir.join("gone.md").display().to_string();

    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    editor.set_text(&format!(
        "Read [these]({notes}) and []({notes})\n![]({shot})\n[missing]({gone}) [web](https://a.b/c)"
    ));
    assert!(compose.attach_linked_files(&mut editor));
    assert_eq!(
        editor.text().trim_end(),
        "Read [these](notes.md) and [notes (2).md](<notes (2).md>)\n![shot.png](shot.png)\n\
         [missing](".to_string() + &gone + ") [web](https://a.b/c)"
    );
    let names: Vec<&str> = compose.attachments.iter().map(|file| file.file_name()).collect();
    assert_eq!(names, ["notes.md", "notes (2).md", "shot.png"]);
    assert!(compose.attachments[2].inline);
    assert!(!compose.attachments[0].inline);
    assert_eq!(compose.attachments[0].bytes.as_deref(), Some(&b"# Notes"[..]));
    // Once rewritten, the body names attachments, and a second pass
    // has nothing to do.
    assert!(!compose.attach_linked_files(&mut editor));
    // A file taken off the row is not brought back by its name.
    assert!(compose.remove_attachment(0));
    assert!(!compose.attach_linked_files(&mut editor));
    assert_eq!(compose.attachments.len(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn closing_a_link_to_a_file_in_the_body_attaches_it() {
    let dir = std::env::temp_dir().join(format!("inboxctl-typed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to link into");
    std::fs::write(dir.join("notes.md"), b"# Notes").expect("a file to link");
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    compose.set_focus(Focus::Body);
    editor.paste(
        &format!("[notes]({}", dir.join("notes.md").display()),
        window_rect(),
        &metrics(),
        &Mono,
    );
    let close = winit::keyboard::Key::Character(")".into());
    let press = KeyPress {
        key: &close,
        key_unmodified: None,
        text: Some(")"),
        cmd: false,
        shift: true,
        ctrl: false,
        alt: false,
    };
    let handled = key(&mut compose, &mut editor, &press, window_rect(), &metrics(), &Mono);
    assert!(handled.redraw);
    assert_eq!(editor.text().trim_end(), "[notes](notes.md)");
    assert_eq!(compose.attachments.len(), 1);
    assert_eq!(compose.attachments[0].file_name(), "notes.md");
    let letter = compose.letter(&editor.text());
    assert_eq!(letter.attachments.len(), 1);
    assert!(!letter.attachments[0].inline);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_home_relative_link_target_is_read_from_the_home_directory() {
    let home = dirs::home_dir().expect("a home directory");
    let name = format!(".inboxctl-linked-{}", std::process::id());
    std::fs::write(home.join(&name), b"x").expect("a file in the home directory");
    assert_eq!(linked_path(&format!("~/{name}")), Some(home.join(&name)));
    assert_eq!(linked_path("~"), None);
    assert_eq!(linked_path("~/"), None);
    std::fs::remove_file(home.join(&name)).ok();
}

#[test]
fn a_link_completed_inside_its_parens_attaches_the_file_too() {
    let dir = std::env::temp_dir().join(format!("inboxctl-filled-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to link into");
    std::fs::write(dir.join("shot.png"), b"PNG").expect("a picture to link");
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    compose.set_focus(Focus::Body);
    // The closing paren is already there; the last letter of the name
    // is typed in front of it.
    editor.paste(&format!("![]({})", dir.join("shot.pn").display()), window_rect(), &metrics(), &Mono);
    let left = winit::keyboard::Key::Named(NamedKey::ArrowLeft);
    let step = KeyPress {
        key: &left,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: false,
        alt: false,
    };
    key(&mut compose, &mut editor, &step, window_rect(), &metrics(), &Mono);
    assert!(compose.attachments.is_empty());
    let g = winit::keyboard::Key::Character("g".into());
    let typed = KeyPress { key: &g, text: Some("g"), ..step };
    key(&mut compose, &mut editor, &typed, window_rect(), &metrics(), &Mono);
    assert_eq!(editor.text().trim_end(), "![shot.png](shot.png)");
    assert_eq!(compose.attachments.len(), 1);
    assert!(compose.attachments[0].inline);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_rewrites_for_a_saved_body_come_back_to_front_as_line_edits() {
    let dir = std::env::temp_dir().join(format!("inboxctl-rewrites-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to link into");
    std::fs::write(dir.join("a.md"), b"a").expect("a file to link");
    std::fs::write(dir.join("b.md"), b"b").expect("a file to link");
    let a = dir.join("a.md").display().to_string();
    let b = dir.join("b.md").display().to_string();
    let mut compose = composer();
    let body = format!("one []({a}) two []({b})\nthree []({a})");
    let edits = compose.linked_rewrites(&body);
    assert_eq!(edits.len(), 3);
    assert_eq!((edits[0].row, edits[0].text.as_str()), (1, "[a (2).md](<a (2).md>)"));
    assert_eq!((edits[1].row, edits[1].text.as_str()), (0, "[b.md](b.md)"));
    assert_eq!((edits[2].row, edits[2].text.as_str()), (0, "[a.md](a.md)"));
    assert!(edits[1].bytes.start > edits[2].bytes.end);
    assert_eq!(&body.lines().next().unwrap()[edits[2].bytes.clone()], format!("[]({a})"));
    // Applied in that order, each edit lands on the text it was made for.
    let mut lines: Vec<String> = body.lines().map(String::from).collect();
    for edit in &edits {
        lines[edit.row].replace_range(edit.bytes.clone(), &edit.text);
    }
    assert_eq!(lines.join("\n"), "one [a.md](a.md) two [b.md](b.md)\nthree [a (2).md](<a (2).md>)");
    assert!(compose.linked_rewrites(&lines.join("\n")).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_picture_whose_link_loses_its_bang_goes_out_as_a_file_to_save() {
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    let named = compose.attach_pasted("png", b"PNG".to_vec());
    assert_eq!(named, "![pasted-1.png](pasted-1.png)");
    assert!(compose.letter(&named).attachments[0].inline);
    // Shown as a link rather than a picture, it is a file to save.
    assert!(!compose.letter("[pasted-1.png](pasted-1.png)").attachments[0].inline);
    // Not named at all, it is still a file to save, not a part nobody
    // can see.
    assert!(!compose.letter("Sent it.").attachments[0].inline);
    // A file attached from disk that the body then shows as a picture
    // is inline.
    let dir = std::env::temp_dir().join(format!("inboxctl-inline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to attach from");
    std::fs::write(dir.join("shot.png"), b"PNG").expect("a picture to attach");
    assert!(compose.attach_path(&dir.join("shot.png")));
    assert!(!compose.attachments[1].inline);
    let letter = compose.letter("![shot](shot.png)");
    assert!(letter.attachments[1].inline);
    editor.set_text("![shot](shot.png)");
    assert!(compose.preview_document(&editor.text()).contains("src=\"data:image/png;base64,"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_linked_picture_named_with_a_space_shows_in_the_preview() {
    let dir = std::env::temp_dir().join(format!("inboxctl-spaced-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory to link into");
    std::fs::write(dir.join("Screen Shot.png"), b"PNG").expect("a picture to link");
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    editor.set_text(&format!("![]({})", dir.join("Screen Shot.png").display()));
    assert!(compose.attach_linked_files(&mut editor));
    assert_eq!(editor.text().trim_end(), "![Screen Shot.png](<Screen Shot.png>)");
    let page = compose.preview_document(&editor.text());
    assert!(page.contains("src=\"data:image/png;base64,"), "{page}");
    assert!(!page.contains("Screen%20Shot.png\""), "{page}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_pasted_picture_is_attached_and_the_body_names_it() {
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    compose.set_focus(Focus::Body);
    let v = winit::keyboard::Key::Character("v".into());
    let paste = KeyPress {
        key: &v,
        key_unmodified: None,
        text: None,
        cmd: true,
        shift: false,
        ctrl: false,
        alt: false,
    };
    super::super::clipboard::set_test_image(Some(("png".to_string(), b"PNG".to_vec())));
    let handled =
        key(&mut compose, &mut editor, &paste, window_rect(), &metrics(), &Mono);
    super::super::clipboard::set_test_image(None);

    assert!(handled.redraw);
    assert_eq!(editor.text().trim_end(), "![pasted-1.png](pasted-1.png)");
    assert_eq!(compose.attachments.len(), 1);
    assert!(compose.attachments[0].inline);
    assert_eq!(compose.attachments[0].file.mime_type, "image/png");
    // The letter carries it beside the body that names it.
    let letter = compose.letter(&editor.text());
    assert_eq!(letter.attachments.len(), 1);
    assert!(letter.attachments[0].inline);
    assert_eq!(letter.attachments[0].file_name, "pasted-1.png");
}

#[test]
fn the_body_holds_the_keyboard_only_while_the_focus_is_on_it() {
    let mut compose = composer();
    compose.set_focus(Focus::To);
    assert!(!compose.body_has_keys());
    compose.set_focus(Focus::Body);
    assert!(compose.body_has_keys());
    // A question over the form takes the typing off the body until it
    // is answered.
    compose.send_failed("the server said no");
    assert!(!compose.body_has_keys());
}

#[test]
fn a_forwarded_file_is_listed_and_left_out_of_the_letter() {
    let mut compose = composer();
    compose.apply(Draft {
        attachments: vec![attached("invoice.pdf")],
        ..reply_draft()
    });
    assert_eq!(compose.unsendable_attachments(), 1);
    assert!(compose.letter("body").attachments.is_empty());
}

#[test]
fn mailbox_strings_show_the_name_when_there_is_one() {
    let named = Mailbox {
        name: Some("Jane Doe".to_string()),
        address: EmailAddress("jane@example.com".to_string()),
    };
    assert_eq!(mailbox_string(&named), "Jane Doe <jane@example.com>");
    let bare = Mailbox { name: None, address: EmailAddress("jane@example.com".to_string()) };
    assert_eq!(mailbox_string(&bare), "jane@example.com");
}

#[test]
fn an_empty_name_is_not_written_in_front_of_the_address() {
    assert_eq!(named_address(Some(""), "jane@example.com"), "jane@example.com");
}

#[test]
fn a_composer_opens_carrying_the_settings_of_the_identity_it_opens_on() {
    let mut compose = composer_with_identities();
    assert_eq!(compose.active_identity(), Some("work"));
    assert_eq!(
        rows(&compose),
        vec![
            ("Reply-To".to_string(), "team@example.com".to_string()),
            ("Bcc".to_string(), "archive@example.com".to_string()),
            ("Organization".to_string(), "Acme Corp".to_string()),
        ]
    );
    assert_eq!(compose.take_pending_signature().as_deref(), Some("Jane Doe\nAcme Corp"));
    // The signature is handed over once; there is nothing more to do
    // until an identity changes.
    assert_eq!(compose.take_pending_signature(), None);
}

#[test]
fn the_from_field_completes_against_the_identities_by_name_or_address() {
    let mut compose = composer_with_identities();
    compose.set_focus(Focus::From);
    compose.from = TextInput::new(String::new());

    type_into(&mut compose, "lists");
    assert_eq!(
        compose.addresses.open.as_ref().unwrap().labels(),
        ["jane+lists@example.com (identity: lists)"]
    );
    // The address finds the same row, and the name of the other one
    // finds that one — neither identity is reachable only one way.
    compose.from = TextInput::new(String::new());
    type_into(&mut compose, "work");
    assert_eq!(
        compose.addresses.open.as_ref().unwrap().labels(),
        ["Jane Doe <jane@example.com> (identity: work)"]
    );
}

#[test]
fn taking_a_from_suggestion_writes_the_address_without_the_note() {
    let mut compose = composer_with_identities();
    compose.set_focus(Focus::From);
    compose.from = TextInput::new(String::new());
    type_into(&mut compose, "lists");
    let choice = compose.addresses.open.as_ref().unwrap().selection().clone();

    // Nothing is credited to the address book: From says who is
    // writing, not who is being written to.
    assert_eq!(compose.accept_completion(&choice), CompletionOutcome::Handled);
    assert_eq!(compose.from.text(), "jane+lists@example.com");
    assert!(compose.addresses.open.is_none());
}

#[test]
fn arriving_on_from_offers_nothing_until_the_field_is_typed_in() {
    use winit::keyboard::Key;
    let mut compose = composer_with_identities();
    let mut editor = EditorView::new(String::new(), "").frameless();
    compose.set_focus(Focus::To);
    let p = Key::Character("p".into());
    let ctrl = |key| KeyPress {
        key,
        key_unmodified: None,
        text: None,
        cmd: false,
        shift: false,
        ctrl: true,
        alt: false,
    };

    // Up out of To lands on From, the form's first row.
    key(&mut compose, &mut editor, &ctrl(&p), window_rect(), &metrics(), &Mono);
    assert_eq!(compose.focus, Focus::From);
    assert!(compose.addresses.open.is_none());

    // There is no row above it, so the press walks the cursor inside
    // the field instead, which is not an edit and offers nothing.
    key(&mut compose, &mut editor, &ctrl(&p), window_rect(), &metrics(), &Mono);
    assert_eq!(compose.focus, Focus::From);
    assert!(compose.addresses.open.is_none());

    // Typing is what asks the identities.
    let j = Key::Character("j".into());
    let typed = KeyPress {
        key: &j,
        key_unmodified: None,
        text: Some("j"),
        cmd: false,
        shift: false,
        ctrl: false,
        alt: false,
    };
    key(&mut compose, &mut editor, &typed, window_rect(), &metrics(), &Mono);
    assert!(compose.addresses.open.is_some());
}

#[test]
fn switching_from_to_another_identity_reports_it_before_anything_is_sent() {
    use winit::keyboard::Key;
    let mut compose = composer_with_identities();
    let mut editor = EditorView::new(String::new(), "").frameless();
    take_identity_signature(&mut compose, &mut editor);
    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.co".to_string());
    let m = Key::Character("m".into());
    let typed = KeyPress { text: Some("m"), ..plain_press(&m) };

    let handled = key(&mut compose, &mut editor, &typed, window_rect(), &metrics(), &Mono);
    assert_eq!(handled.identity_chosen.map(|identity| identity.name).as_deref(), Some("lists"));

    // Walking the cursor through the same From chooses nothing anew.
    let left = Key::Named(NamedKey::ArrowLeft);
    let handled = key(&mut compose, &mut editor, &plain_press(&left), window_rect(), &metrics(), &Mono);
    assert!(handled.identity_chosen.is_none());
}

#[test]
fn a_change_of_identity_replaces_what_the_last_one_settled() {
    let mut compose = composer_with_identities();
    compose.take_pending_signature();
    compose.set_focus(Focus::From);

    // The bare alias, typed by hand rather than taken from the list.
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();

    assert_eq!(compose.active_identity(), Some("lists"));
    // It settles none of the three, so the rows the work identity put
    // there go away with it rather than being left behind on mail it
    // has nothing to do with.
    assert!(rows(&compose).is_empty());
    // And its lack of a signature takes the last one back out.
    assert_eq!(compose.take_pending_signature().as_deref(), Some(""));
}

#[test]
fn a_signature_before_the_quote_sits_between_the_writing_and_the_attribution() {
    use SignaturePosition::{AfterQuoted, BeforeQuoted};
    let at = QuoteAt::Attribution("On ... wrote:".to_string());
    let reply = "\nOn ... wrote:\n> original";
    let above = placed_signature(reply, "Jane", BeforeQuoted, &at, Default::default());
    assert_eq!(above, "\n-- \nJane\n\nOn ... wrote:\n> original");
    // An identity that signs under the quote moves the signature there,
    // and back again, rather than leaving a second one.
    let below = placed_signature(&above, "Jill", AfterQuoted, &at, Default::default());
    assert_eq!(below, "\nOn ... wrote:\n> original\n\n-- \nJill\n");
    assert_eq!(placed_signature(&below, "Jane", BeforeQuoted, &at, Default::default()), above);

    let written = placed_signature("Friday works.\n\nOn ... wrote:\n> original", "Jane", BeforeQuoted, &at, Default::default());
    assert_eq!(written, "Friday works.\n\n-- \nJane\n\nOn ... wrote:\n> original");

    // A reply whose attribution was edited away still finds its quote.
    let edited = placed_signature("Friday works.\n\nAnna said:\n> original", "Jane", BeforeQuoted, &at, Default::default());
    assert_eq!(edited, "Friday works.\n\n-- \nJane\n\nAnna said:\n> original");

    // Nothing quoted leaves the end as the only place.
    assert_eq!(placed_signature("Hello.", "Jane", BeforeQuoted, &QuoteAt::Nowhere, Default::default()), "Hello.\n\n-- \nJane\n");
}

#[test]
fn the_line_under_a_quote_is_kept_apart_from_the_quote_and_the_signature() {
    let at = QuoteAt::Attribution("On ... wrote:".to_string());
    let signed = "On ... wrote:\n> one\n>\n> two\n\n-- \nJane\n";
    let (body, row) = under_quote(signed, &at).expect("a quote");
    assert_eq!(body, "On ... wrote:\n> one\n>\n> two\n\n\n\n-- \nJane\n");
    assert_eq!(body.lines().nth(row), Some(""));
    assert_eq!(body.lines().nth(row - 1), Some(""));
    assert_eq!(row, 5);

    // Signed above, the quote runs to the end.
    let (body, row) = under_quote("\n-- \nJane\n\nOn ... wrote:\n> one", &at).expect("a quote");
    assert_eq!(body, "\n-- \nJane\n\nOn ... wrote:\n> one\n\n\n");
    assert_eq!(row, 7);

    assert_eq!(under_quote("Hello.", &QuoteAt::Nowhere), None);
}

#[test]
fn a_reply_written_under_its_quote_opens_there_and_still_closes_without_a_question() {
    let mut compose = composer_on(identities());
    let draft = Draft {
        body: "On ... wrote:\n> original\n\n".to_string(),
        reply_position: ReplyPosition::After,
        ..reply_draft()
    };
    let mut editor = EditorView::new(String::new(), &draft.body).frameless();
    compose.apply(draft);
    take_identity_signature(&mut compose, &mut editor);
    place_reply_cursor(&compose, &mut editor);
    assert_eq!(editor.text().trim_end(), "On ... wrote:\n> original\n\n\n\n-- \nJane Doe\nAcme Corp");
    assert!(compose.is_empty(&editor.text()));
}

#[test]
fn a_reply_signed_above_its_quote_still_closes_without_a_question() {
    let mut identities = identities();
    identities[0].signature_position = SignaturePosition::BeforeQuoted;
    let mut compose = composer_on(identities);
    let draft = Draft { body: "\nOn ... wrote:\n> original".to_string(), ..reply_draft() };
    let mut editor = EditorView::new(String::new(), &draft.body).frameless();
    compose.apply(draft);
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text().trim_end(), "\n-- \nJane Doe\nAcme Corp\n\nOn ... wrote:\n> original");
    assert!(compose.is_empty(&editor.text()));

    // An identity without a signature takes it back out of that place.
    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text().trim_end(), "\nOn ... wrote:\n> original");
}

#[test]
fn a_saved_draft_keeps_the_signature_it_was_written_with() {
    let mut compose = composer_on(identities());
    let written = "Nearly done.\n\n-- \nJane, off the clock\n";
    let draft = Draft {
        body: written.to_string(),
        attribution: None,
        editing: Some(7),
        ..reply_draft()
    };
    let mut editor = EditorView::new(String::new(), &draft.body).frameless();
    compose.apply(draft);
    take_identity_signature(&mut compose, &mut editor);
    // The identity the composer opened on signs differently; the draft's
    // own signature stays as it was saved.
    assert_eq!(editor.text(), written);

    // Naming another identity still moves the signature, as in any
    // composer: the writer asked for that one.
    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text().trim_end(), "Nearly done.");
}

#[test]
fn an_identity_that_prefers_a_format_puts_the_composer_in_it() {
    let mut identities = identities();
    identities[0].prefer_compose = PreferCompose::Html;
    identities[1].prefer_compose = PreferCompose::Text;
    let mut compose = composer_on(identities.clone());
    // What the last composer was left at yields to the preference.
    compose.set_format(Format::Text);
    assert_eq!(compose.format(), Format::Html);

    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();
    assert_eq!(compose.format(), Format::Text);

    // An identity with no preference leaves the remembered format.
    identities[0].prefer_compose = PreferCompose::None;
    let mut compose = composer_on(identities);
    compose.set_format(Format::Text);
    assert_eq!(compose.format(), Format::Text);
}

#[test]
fn an_identity_leaves_a_header_row_the_writer_has_edited_alone() {
    let mut compose = composer_with_identities();
    compose.take_pending_signature();
    // The writer redirects answers somewhere else for this message.
    compose.extra[0].value = TextInput::new("me@personal.test".to_string());

    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();

    assert_eq!(
        rows(&compose),
        vec![("Reply-To".to_string(), "me@personal.test".to_string())]
    );
}

#[test]
fn a_from_naming_no_identity_leaves_the_form_as_it_was() {
    let mut compose = composer_with_identities();
    compose.take_pending_signature();
    compose.set_focus(Focus::From);
    compose.from = TextInput::new("someone@elsewhere.test".to_string());
    compose.refresh_completion();

    // An address nobody sends as is a From the writer is still typing
    // — the settings in force stay in force until another identity
    // takes over.
    assert_eq!(compose.active_identity(), Some("work"));
    assert_eq!(rows(&compose).len(), 3);
    assert_eq!(compose.take_pending_signature(), None);
}

/// The pane a composer is written in is not the window it would have
/// had, so the routing places everything in the rect it is handed:
/// the press walks the form drawn there, and the click lands on the
/// element the same rect put under the pointer.
#[test]
fn the_routing_answers_within_the_rect_the_composer_is_drawn_in() {
    use winit::keyboard::{Key, NamedKey};
    // A message pane: offset from the window origin, and half its width.
    let pane = Rect { x: 380.0, y: 40.0, w: 420.0, h: 520.0 };
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "Ready when you are.").frameless();
    let m = metrics();

    let tab = Key::Named(NamedKey::Tab);
    let was = compose.focus;
    let handled = key(&mut compose, &mut editor, &plain_press(&tab), pane, &m, &Mono);
    assert!(handled.redraw);
    assert_ne!(compose.focus, was, "Tab walks the form wherever it is drawn");

    // A click on the Send box of the form laid out in the pane asks
    // the question rather than sending behind the writer's back.
    let layout = layout_in(&compose, &editor, pane, &m, &Mono);
    assert!(pane.contains(layout.send.x + 1.0, layout.send.y + 1.0));
    let handled = press(
        &mut compose,
        &mut editor,
        layout.send.x + 1.0,
        layout.send.y + 1.0,
        pane,
        &m,
        &Mono,
    );
    assert_eq!(compose.focus, Focus::Send);
    assert_eq!(handled.finished, None);
    assert!(compose.closing.question.is_some());

    // Answering it hands the action back to whatever holds the
    // composer — the window, or the pane.
    let enter = Key::Named(NamedKey::Enter);
    let handled = key(&mut compose, &mut editor, &plain_press(&enter), pane, &m, &Mono);
    assert_eq!(handled.finished, Some(ComposeAction::Send));
}

/// What is typed with the body focused reaches the editor under the
/// form, and not the form.
#[test]
fn typing_in_the_body_reaches_the_editor_under_the_form() {
    let pane = Rect { x: 380.0, y: 40.0, w: 420.0, h: 520.0 };
    let mut compose = composer();
    let mut editor = EditorView::new(String::new(), "").frameless();
    let m = metrics();
    let layout = layout_in(&compose, &editor, pane, &m, &Mono);
    press(
        &mut compose,
        &mut editor,
        layout.body.x + 4.0,
        layout.body.y + 4.0,
        pane,
        &m,
        &Mono,
    );
    assert_eq!(compose.focus, Focus::Body);

    let key_a = winit::keyboard::Key::Character("a".into());
    let mut press_a = plain_press(&key_a);
    press_a.text = Some("a");
    key(&mut compose, &mut editor, &press_a, pane, &m, &Mono);
    assert_eq!(editor.text().trim_end(), "a");
    assert_eq!(compose.to.text(), "", "the form took none of it");
}

#[test]
fn a_signature_replaces_the_one_under_the_delimiter_rather_than_stacking() {
    assert_eq!(with_signature("", "Jane", Default::default()), "\n-- \nJane\n");
    assert_eq!(with_signature("Hello.\n", "Jane", Default::default()), "Hello.\n\n-- \nJane\n");

    // A second identity swaps its signature in where the first left
    // one, and one with none takes the row of dashes away too.
    let one = with_signature("Hello.\n", "Jane", Default::default());
    assert_eq!(with_signature(&one, "Jane, at home", Default::default()), "Hello.\n\n-- \nJane, at home\n");
    assert_eq!(with_signature(&one, "", Default::default()), "Hello.");

    // Only the last delimiter is the writer's: the one inside a
    // quoted reply belongs to whoever is being answered.
    let reply = "\n\n> Hello.\n>\n> -- \n> Bob\n";
    assert_eq!(
        with_signature(reply, "Jane", Default::default()),
        "\n\n> Hello.\n>\n> -- \n> Bob\n\n-- \nJane\n"
    );
    // An editor that stripped the trailing space still leaves a
    // signature this recognizes.
    assert_eq!(with_signature("Hello.\n\n--\nJane\n", "Jill", Default::default()), "Hello.\n\n-- \nJill\n");
}

#[test]
fn a_signature_without_the_delimiter_is_found_again_by_its_text() {
    let bare = SignatureStyle { undelimited: true, replaces: None };
    let signed = with_signature("Hello.\n", "Jane\nAcme", bare);
    assert_eq!(signed, "Hello.\n\nJane\nAcme\n");

    // The next signature takes its place, delimited or not.
    let replaces = Some("Jane\nAcme");
    assert_eq!(with_signature(&signed, "Jill", SignatureStyle { undelimited: true, replaces }), "Hello.\n\nJill\n");
    assert_eq!(with_signature(&signed, "Jill", SignatureStyle { undelimited: false, replaces }), "Hello.\n\n-- \nJill\n");
    assert_eq!(with_signature(&signed, "", SignatureStyle { undelimited: false, replaces }), "Hello.");

    // A signature the writer edited is theirs and stays.
    let edited = "Hello.\n\nJane\nAcme, Berlin\n";
    assert_eq!(
        with_signature(edited, "Jill", SignatureStyle { undelimited: true, replaces }),
        "Hello.\n\nJane\nAcme, Berlin\n\nJill\n"
    );
}

#[test]
fn an_identity_without_the_delimiter_signs_and_hands_over_without_it() {
    let mut identities = identities();
    identities[0].signature_no_separator = true;
    identities[0].options = IdentityOptions::default();
    identities[1].signature = Some("Jane, lists".to_string());
    let mut compose = composer_on(identities);
    let mut editor = EditorView::new(String::new(), "").frameless();
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text(), "\nJane Doe\nAcme Corp\n");
    assert!(compose.is_empty(&editor.text()));

    // The delimited identity takes the undelimited signature's place.
    compose.set_focus(Focus::From);
    compose.from = TextInput::new("jane+lists@example.com".to_string());
    compose.refresh_completion();
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text(), "\n-- \nJane, lists\n");

    // And back again.
    compose.from = TextInput::new("Jane Doe <jane@example.com>".to_string());
    compose.refresh_completion();
    take_identity_signature(&mut compose, &mut editor);
    assert_eq!(editor.text(), "\nJane Doe\nAcme Corp\n");
}
#[test]
fn body_search_consumes_enter_and_tab_before_form_navigation() {
    let mut compose = composer();
    compose.focus = Focus::Body;
    let mut editor = EditorView::new(String::new(), "cat\ncat").frameless();
    let f = Key::Character("f".into());
    let mut press = plain_press(&f);
    press.ctrl = true;
    key(&mut compose, &mut editor, &press, window_rect(), &metrics(), &Mono);
    let query = Key::Character("cat".into());
    let mut press = plain_press(&query);
    press.text = Some("cat");
    key(&mut compose, &mut editor, &press, window_rect(), &metrics(), &Mono);
    for named in [NamedKey::Enter, NamedKey::Tab] {
        let named = Key::Named(named);
        let result = key(&mut compose, &mut editor, &plain_press(&named), window_rect(), &metrics(), &Mono);
        assert!(result.finished.is_none());
        assert_eq!(compose.focus, Focus::Body);
    }
    assert_eq!(editor.row, 1);
    assert_eq!(editor.text(), "cat\ncat\n");
}

#[test]
fn emacs_page_down_does_not_attach_a_clipboard_image() {
    let mut compose = composer();
    compose.focus = Focus::Body;
    let mut editor = EditorView::new(String::new(), &"line\n".repeat(100))
        .with_bindings(&crate::settings::config::EditorChoice::Emacs).frameless();
    let v = Key::Character("v".into());
    let mut press = plain_press(&v);
    press.ctrl = true;
    super::super::clipboard::set_test_image(Some(("png".to_string(), b"PNG".to_vec())));
    key(&mut compose, &mut editor, &press, window_rect(), &metrics(), &Mono);
    super::super::clipboard::set_test_image(None);
    assert!(compose.attachments.is_empty());
    assert!(editor.row > 0);
    assert!(!editor.dirty);
}

