//! Which row of the form has the keyboard, and how it moves.

use super::*;

impl ComposeState {
    /// The Tab order: fields, the format row while it is shown, each
    /// header (a Custom one's name before its value), the "Header" row,
    /// the attachments row, the body, then the Send row.
    pub(super) fn stops(&self) -> Vec<Focus> {
        let mut stops = vec![Focus::From, Focus::To, Focus::Subject];
        if self.format_shown.get() {
            stops.push(Focus::Format);
        }
        for (index, header) in self.extra.iter().enumerate() {
            if header.custom {
                stops.push(Focus::HeaderName(index));
            }
            stops.push(Focus::HeaderValue(index));
        }
        stops.push(Focus::AddHeader);
        // Each attached file is its own stop, so one is taken off from
        // the keyboard the way it is with the pointer; the picker ends
        // the row.
        stops.extend((0..self.attachments.len()).map(Focus::Attachment));
        stops.push(Focus::AddAttachment);
        stops.push(Focus::Body);
        // In the order the Send row reads.
        stops.push(Focus::SaveDraft);
        stops.push(Focus::DraftFolder);
        stops.push(Focus::Send);
        stops
    }

    /// Moves the focus. The suggestion list belongs to the field it was
    /// typed in, so leaving that field closes it — and takes any Escape
    /// with it, so coming back to the field offers again.
    pub fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        self.addresses.open = None;
        self.addresses.dismissed = None;
    }

    /// Tab wraps around the form: `step` past either end comes out at the
    /// other.
    pub(super) fn step_focus(&mut self, step: i64) {
        self.set_focus(focus::wrapped(&self.stops(), self.focus, step));
    }

    /// The line motion does not wrap: the form has a first row and a last
    /// one, and a step off either end stays put. True when the focus moved.
    pub(super) fn line_step_focus(&mut self, step: i64) -> bool {
        let Some(stop) = focus::bounded(&self.stops(), self.focus, step) else {
            return false;
        };
        self.set_focus(stop);
        true
    }

    pub fn focus_next(&mut self) {
        self.step_focus(1);
    }

    pub fn focus_previous(&mut self) {
        self.step_focus(-1);
    }

    /// Ctrl-N/Ctrl-P and the arrows walk the form rows like lines. The
    /// body keeps them for its own lines, except at the ends: a step off
    /// its first or last line — where there is no line to go to — leaves
    /// the body for the row above or the Send row below. `body_at_top` and
    /// `body_at_bottom` say where the body's cursor sits. Walking lines
    /// stops at the form's ends rather than coming out at the other one.
    /// True when the focus moved.
    pub fn line_step(
        &mut self,
        press: &KeyPress,
        body_at_top: bool,
        body_at_bottom: bool,
    ) -> bool {
        let in_body = self.focus == Focus::Body;
        match EmacsMap.action(press) {
            Some(EditAction::Down) if !in_body || body_at_bottom => self.line_step_focus(1),
            Some(EditAction::Up) if !in_body || body_at_top => self.line_step_focus(-1),
            _ => false,
        }
    }

    /// Opens the header picker: the standard headers not already present,
    /// plus Custom for a typed name.
    pub fn open_picker(&mut self) {
        self.set_focus(Focus::AddHeader);
        let items = HEADER_CHOICES
            .iter()
            .filter(|choice| {
                !self.extra.iter().any(|header| header.name.text() == **choice)
            })
            .chain(std::iter::once(&CUSTOM_CHOICE))
            .map(|choice| PickerItem { label: choice.to_string(), key: choice.to_string() })
            .collect();
        self.picker = Some(Picker::new(items));
    }

    /// A picker submit: adds the chosen header row. Custom starts with an
    /// empty, editable name and focuses it; picked names focus the value.
    pub fn add_header(&mut self, choice: &str) {
        self.picker = None;
        let custom = choice == CUSTOM_CHOICE;
        let name = if custom { String::new() } else { choice.to_string() };
        self.extra.push(ExtraHeader {
            name: TextInput::new(name),
            custom,
            value: TextInput::new(String::new()),
        });
        let index = self.extra.len() - 1;
        self.set_focus(if custom {
            Focus::HeaderName(index)
        } else {
            Focus::HeaderValue(index)
        });
    }

    /// Backspace in an empty header input: an empty row is removed, and a
    /// Custom value input hands the press to its name first. True when the
    /// press was consumed.
    pub fn backspace_in_empty_header(&mut self) -> bool {
        let (index, in_name) = match self.focus {
            Focus::HeaderName(index) => (index, true),
            Focus::HeaderValue(index) => (index, false),
            _ => return false,
        };
        let Some(header) = self.extra.get(index) else { return false };
        let focused_empty =
            if in_name { header.name.text().is_empty() } else { header.value.text().is_empty() };
        if !focused_empty {
            return false;
        }
        if !in_name && header.custom && !header.name.text().is_empty() {
            self.set_focus(Focus::HeaderName(index));
            return true;
        }
        // A name backspace never discards a value that still has text.
        if in_name && !header.value.text().is_empty() {
            return false;
        }
        self.extra.remove(index);
        self.set_focus(match index {
            0 => Focus::Subject,
            _ => Focus::HeaderValue(index - 1),
        });
        true
    }

    /// Enter on (or a click on) the focused Send row element. Send asks
    /// first unless `confirm_send` is off, so it returns nothing and leaves
    /// the question up; Save Draft is its own answer. None everywhere
    /// else, where Enter belongs to the focused field.
    pub fn activate(&mut self) -> Option<ComposeAction> {
        match self.focus {
            Focus::Send if !self.closing.on_send => Some(ComposeAction::Send),
            Focus::Send => {
                self.closing.question = Some(Confirm::new(
                    labels::CONFIRM_SEND,
                    vec![
                        ConfirmChoice {
                            label: SEND_LABEL.to_string(),
                            key: ANSWER_SEND.to_string(),
                        },
                        ConfirmChoice {
                            label: labels::CANCEL_ANSWER.to_string(),
                            key: ANSWER_CANCEL.to_string(),
                        },
                    ],
                ));
                None
            }
            Focus::SaveDraft => Some(ComposeAction::SaveDraft),
            _ => None,
        }
    }
}
