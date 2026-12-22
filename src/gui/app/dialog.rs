//! The question the window is asking over its panes: a picker, a line to
//! type on, or a yes-or-no. One stands at a time, and it owns the keyboard
//! and the pointer until it is answered or dismissed.

use super::*;

/// The full-window overlays, lowest first: the wizard, and the
/// notices over it. Unlike a `Dialog` they stack.
pub(crate) struct Sheets {
    /// The Connection Wizard while it is up. It opens by itself on a start
    /// with no account configured, and from `c A` after that.
    pub(crate) wizard: Option<Wizard>,
    /// A modal that says one thing and takes one answer: what `c a` shows
    /// when the rules name no address list.
    pub(crate) notice: Option<Confirm>,
    /// One line and an OK button, over everything.
    pub(crate) message_box: Option<MessageBox>,
}

pub(crate) enum Dialog {
    /// `g`: a folder or a tag to show.
    Goto(Picker),
    /// `m v`: a folder for the messages captured when the chord was pressed.
    Move(Vec<i64>, Picker),
    /// `m t`: a tag for the same.
    Tag(Vec<i64>, Picker),
    /// `m T`: their whole tag line.
    TagLine(Vec<i64>, Prompt),
    /// `m n`: their note.
    NoteLine(Vec<i64>, Prompt),
    /// `F` and `R`: the name a folder is created under or renamed to.
    FolderName(FolderEdit, Prompt),
    /// `D`: whether the folder and its mail are to go.
    FolderDelete(FolderRef, Confirm),
    /// `c a`: the address list to edit.
    AddressList(Picker),
}

/// What a press or a click came to, whichever widget took it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Chosen(String),
    Dismissed,
    Changed,
    Pass,
}

impl From<PickerAction> for Answer {
    fn from(action: PickerAction) -> Self {
        match action {
            PickerAction::Submit(key) => Answer::Chosen(key),
            PickerAction::Cancel => Answer::Dismissed,
            PickerAction::Changed => Answer::Changed,
            PickerAction::Pass => Answer::Pass,
        }
    }
}

impl From<PickerClick> for Answer {
    fn from(click: PickerClick) -> Self {
        match click {
            PickerClick::Choose(key) => Answer::Chosen(key),
            PickerClick::Outside => Answer::Dismissed,
            PickerClick::Inside => Answer::Changed,
        }
    }
}

impl From<PromptAction> for Answer {
    fn from(action: PromptAction) -> Self {
        match action {
            PromptAction::Submit(line) => Answer::Chosen(line),
            PromptAction::Cancel => Answer::Dismissed,
            PromptAction::Changed => Answer::Changed,
            PromptAction::Pass => Answer::Pass,
        }
    }
}

impl From<PromptClick> for Answer {
    fn from(click: PromptClick) -> Self {
        match click {
            PromptClick::Outside => Answer::Dismissed,
            PromptClick::Inside => Answer::Changed,
        }
    }
}

impl From<ConfirmAction> for Answer {
    fn from(action: ConfirmAction) -> Self {
        match action {
            ConfirmAction::Choose(key) => Answer::Chosen(key),
            ConfirmAction::Cancel => Answer::Dismissed,
            ConfirmAction::Changed => Answer::Changed,
            ConfirmAction::Pass => Answer::Pass,
        }
    }
}

impl From<ConfirmClick> for Answer {
    fn from(click: ConfirmClick) -> Self {
        match click {
            ConfirmClick::Choose(key) => Answer::Chosen(key),
            ConfirmClick::Outside => Answer::Dismissed,
            ConfirmClick::Inside => Answer::Changed,
        }
    }
}

impl Sheets {
    /// Draws whichever sheets are up, lowest first. A notice is the answer
    /// to what was just done on the wizard.
    pub(crate) fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: draw::Rect) {
        if let Some(wizard) = &self.wizard {
            wizard.draw(canvas, text, m, window);
        }
        if let Some(notice) = &self.notice {
            notice.draw(canvas, text, m, window);
        }
        if let Some(message_box) = &self.message_box {
            message_box.draw(canvas, text, m, window);
        }
    }
}

impl Dialog {
    pub(crate) fn key(&mut self, press: &KeyPress) -> Answer {
        match self {
            Dialog::Goto(picker) | Dialog::Move(_, picker) | Dialog::Tag(_, picker) | Dialog::AddressList(picker) => {
                picker.key(press).into()
            }
            Dialog::TagLine(_, prompt) | Dialog::NoteLine(_, prompt) | Dialog::FolderName(_, prompt) => prompt.key(press).into(),
            Dialog::FolderDelete(_, confirm) => confirm.key(press).into(),
        }
    }

    pub(crate) fn click(&mut self, x: f64, y: f64, window: draw::Rect, m: &UiMetrics) -> Answer {
        match self {
            Dialog::Goto(picker) | Dialog::Move(_, picker) | Dialog::Tag(_, picker) | Dialog::AddressList(picker) => {
                picker.click(x, y, window, m).into()
            }
            Dialog::TagLine(_, prompt) | Dialog::NoteLine(_, prompt) | Dialog::FolderName(_, prompt) => prompt.click(x, y, window, m).into(),
            Dialog::FolderDelete(_, confirm) => confirm.click(x, y, window, m).into(),
        }
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, window: draw::Rect) {
        match self {
            Dialog::Goto(picker) | Dialog::Move(_, picker) | Dialog::Tag(_, picker) | Dialog::AddressList(picker) => {
                picker.draw(canvas, text, m, window)
            }
            Dialog::TagLine(_, prompt) | Dialog::NoteLine(_, prompt) | Dialog::FolderName(_, prompt) => prompt.draw(canvas, text, m, window),
            Dialog::FolderDelete(_, confirm) => confirm.draw(canvas, text, m, window),
        }
    }

    /// Whether this is one of the pickers, which is what the control
    /// socket reports.
    pub(crate) fn is_picker(&self) -> bool {
        matches!(self, Dialog::Goto(_) | Dialog::Move(..) | Dialog::Tag(..))
    }
}

impl App {
    /// The whole window, which is what a modal centers itself in.
    pub(crate) fn window_rect(&self) -> draw::Rect {
        let (w, h) = self.frame_size();
        draw::Rect { x: 0.0, y: 0.0, w, h }
    }

    /// Puts a dialog up. The native webview floats above the canvas the
    /// dialog is drawn on, so its still takes its place first.
    pub(crate) fn ask(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.capture_html_still();
        self.request_redraw();
    }

    /// Acts on what the standing dialog was told.
    pub(crate) fn answer_dialog(&mut self, answer: Answer) -> Result<(), Box<dyn Error>> {
        match answer {
            Answer::Pass => return Ok(()),
            Answer::Changed => {}
            Answer::Dismissed => self.dialog = None,
            Answer::Chosen(said) => match self.dialog.take() {
                Some(Dialog::Goto(_)) => self.show_goto_target(&said)?,
                Some(Dialog::Move(ids, _)) => self.move_to_folder(ids, &said)?,
                Some(Dialog::Tag(ids, _)) => self.tag_messages(ids, &said)?,
                Some(Dialog::TagLine(ids, _)) => self.submit_tag_editor(ids, &said)?,
                Some(Dialog::NoteLine(ids, _)) => self.submit_note_editor(ids, &said)?,
                Some(Dialog::FolderName(edit, _)) => self.submit_folder_prompt(edit, &said),
                Some(Dialog::FolderDelete(folder, _)) => {
                    if said == "delete" {
                        self.send_folder_job(&folder.account, folder.path, FolderWork::Delete);
                    }
                }
                Some(Dialog::AddressList(_)) => self.open_addresslist_editor(&said)?,
                None => {}
            },
        }
        self.request_redraw();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::Key;

    fn press<'a>(key: &'a Key, text: Option<&'a str>) -> KeyPress<'a> {
        KeyPress { key, key_unmodified: None, text, cmd: false, shift: false, ctrl: false, alt: false }
    }

    fn metrics() -> UiMetrics {
        UiMetrics {
            font_size: 13.0,
            line_height: 16.0,
            ascent: 12.0,
            ink_height: 16.0,
            scale: 1.0,
            row_height: 22.0,
            header_height: 26.0,
            pad: 8.0,
        }
    }

    fn items(keys: &[&str]) -> Vec<PickerItem> {
        keys.iter().map(|key| PickerItem { label: key.to_string(), key: key.to_string() }).collect()
    }

    const WINDOW: draw::Rect = draw::Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };

    #[test]
    fn enter_answers_with_what_each_kind_of_dialog_holds() {
        let enter = Key::Named(NamedKey::Enter);
        let mut picker = Dialog::Move(vec![7], Picker::new(items(&["Archive", "Work"])));
        assert_eq!(picker.key(&press(&enter, None)), Answer::Chosen("Archive".into()));
        let mut line = Dialog::TagLine(vec![7], Prompt::new("Tags", "work".into()));
        assert_eq!(line.key(&press(&enter, None)), Answer::Chosen("work".into()));
    }

    #[test]
    fn a_key_the_widget_has_no_use_for_is_passed_and_typing_is_a_change() {
        let mut line = Dialog::FolderName(FolderEdit::Create { account: "a".into() }, Prompt::new("New", String::new()));
        let x = Key::Character("x".into());
        assert_eq!(line.key(&press(&x, Some("x"))), Answer::Changed);
        let f5 = Key::Named(NamedKey::F5);
        assert_eq!(line.key(&press(&f5, None)), Answer::Pass);
    }

    #[test]
    fn a_click_beside_any_dialog_dismisses_it() {
        let m = metrics();
        let mut dialogs = [
            Dialog::Goto(Picker::new(items(&["Inbox"]))),
            Dialog::TagLine(vec![1], Prompt::new("Tags", String::new())),
        ];
        for dialog in &mut dialogs {
            assert_eq!(dialog.click(1.0, 1.0, WINDOW, &m), Answer::Dismissed);
        }
    }

    #[test]
    fn only_the_three_message_pickers_are_reported_as_pickers() {
        assert!(Dialog::Tag(vec![1], Picker::new(items(&["a"]))).is_picker());
        assert!(!Dialog::AddressList(Picker::new(items(&["a"]))).is_picker());
        assert!(!Dialog::TagLine(vec![1], Prompt::new("Tags", String::new())).is_picker());
    }

    #[test]
    fn the_flag_digit_chord_waits_without_a_cheatsheet() {
        assert!(!Chord::FlagDigit(MarkTarget::Selected).hinted());
        assert!(Chord::Mark(MarkTarget::Selected).hinted());
    }
}
