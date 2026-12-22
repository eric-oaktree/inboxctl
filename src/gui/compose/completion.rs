//! Address completion in the recipient rows.

use super::*;

/// The headers whose value is a list of addresses, and so completes
/// against the address book. A Custom header typed as one of these
/// names counts too.
pub(super) const ADDRESS_HEADERS: [&str; 4] = ["To", "Cc", "Bcc", "Reply-To"];

/// What a press or click did to the suggestion list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionOutcome {
    /// Not the list's; the form carries on with it.
    Ignored,
    /// The list dealt with it and nothing was taken.
    Handled,
    /// This address went into the field. The caller records the choice,
    /// which is what puts the address at the top of the list next time.
    Took(String),
}

impl CompletionOutcome {
    /// True when the list dealt with the press or click, taken or not.
    pub fn handled(&self) -> bool {
        !matches!(self, CompletionOutcome::Ignored)
    }

    /// The address that went into the field, if one did.
    pub fn taken(self) -> Option<String> {
        match self {
            CompletionOutcome::Took(addr) => Some(addr),
            _ => None,
        }
    }
}

pub(super) fn is_address_header(name: &str) -> bool {
    let name = name.trim();
    ADDRESS_HEADERS.iter().any(|header| header.eq_ignore_ascii_case(name))
}

/// The recipient the cursor sits in, as a character range into the
/// field: the text between the commas around the cursor, without the
/// spaces that separate it from them. An empty range where the cursor
/// sits on a separator, which is a recipient about to be typed.
pub(super) fn recipient_range(input: &TextInput) -> (usize, usize) {
    let chars: Vec<char> = input.text().chars().collect();
    let cursor = input.cursor().min(chars.len());
    let mut start = chars[..cursor].iter().rposition(|&c| c == ',').map_or(0, |at| at + 1);
    let mut end = chars[cursor..]
        .iter()
        .position(|&c| c == ',')
        .map_or(chars.len(), |at| cursor + at);
    // The trim stops at the cursor from either side: a space just typed
    // is part of the recipient being written, not padding around it.
    while start < cursor && chars[start].is_whitespace() {
        start += 1;
    }
    while end > cursor && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    (start, end)
}

impl ComposeState {
    /// True where the focused field holds a list of addresses.
    pub(super) fn completes_addresses(&self, focus: Focus) -> bool {
        match focus {
            Focus::To => true,
            Focus::HeaderValue(index) => self
                .extra
                .get(index)
                .is_some_and(|header| is_address_header(header.name.text())),
            _ => false,
        }
    }

    /// Offers what matches the field being typed in: the identities under
    /// From, the address book under the recipient the cursor sits in.
    /// Called after every edit of one of those fields — an empty query,
    /// or one nothing matches, leaves no list up — and it is also where
    /// a From typed by hand settles which identity is in force.
    pub fn refresh_completion(&mut self) {
        self.addresses.open = None;
        let focus = self.focus;
        if focus == Focus::From {
            let typed = self.from.text().trim().to_string();
            if !self.dismissed_at(focus, 0) {
                self.addresses.open = Completions::matching(&typed, &self.addresses.identity_book);
            }
            self.sync_identity();
            return;
        }
        if !self.completes_addresses(focus) {
            return;
        }
        let Some(input) = self.input(focus) else { return };
        let (start, end) = recipient_range(input);
        let typed: String =
            input.text().chars().skip(start).take(end - start).collect();
        if self.dismissed_at(focus, start) {
            return;
        }
        self.addresses.open = Completions::matching(&typed, &self.addresses.book);
    }

    /// True where an Escape dismissed the suggestions for this very
    /// recipient. The recipient is named by where it starts in the field,
    /// so the comma that begins the next one asks the book again.
    pub(super) fn dismissed_at(&self, focus: Focus, start: usize) -> bool {
        self.addresses.dismissed == Some((focus, start))
    }

    /// Where in the focused field the recipient being typed begins — 0
    /// for From, which names one mailbox rather than a list.
    pub(super) fn recipient_start(&self) -> usize {
        if self.focus == Focus::From {
            return 0;
        }
        match self.input(self.focus) {
            Some(input) => recipient_range(input).0,
            None => 0,
        }
    }

    /// Puts the chosen row where the cursor's recipient was. A recipient
    /// at the end of the field gets `", "` after it, so the next one is
    /// typed straight into place. Hands back the bare address, which the
    /// caller credits in the address book.
    ///
    /// From is not a list of recipients but the one address the message
    /// goes out as, so a choice there replaces the whole field and brings
    /// its identity's settings with it. It is credited to nobody: the
    /// address book is a record of who the reader writes to.
    pub fn accept_completion(&mut self, choice: &Offer) -> CompletionOutcome {
        self.addresses.open = None;
        self.addresses.dismissed = None;
        let focus = self.focus;
        if focus == Focus::From {
            let end = self.from.text().chars().count();
            self.from.replace(0, end, &choice.text);
            self.sync_identity();
            return CompletionOutcome::Handled;
        }
        let Some(input) = self.input_mut(focus) else { return CompletionOutcome::Handled };
        let (start, end) = recipient_range(input);
        let last = end == input.text().chars().count();
        let text = &choice.text;
        let replacement = if last { format!("{text}, ") } else { text.clone() };
        input.replace(start, end, &replacement);
        // The book this composer offers from was read when it opened, so
        // the choice is counted there as well as on disk — the next
        // recipient of this same message sees it straight away.
        if let Some(candidate) =
            self.addresses.book.iter_mut().find(|candidate| candidate.offer.addr == choice.addr)
        {
            candidate.picked_again();
        }
        CompletionOutcome::Took(choice.addr.clone())
    }

    /// The suggestion list takes the keys that walk and accept it while
    /// it is up. A press it passes on is the field's to type, after which
    /// [`refresh_completion`] reads the field again.
    ///
    /// [`refresh_completion`]: ComposeState::refresh_completion
    pub fn completion_key(&mut self, press: &KeyPress) -> CompletionOutcome {
        let Some(list) = &mut self.addresses.open else { return CompletionOutcome::Ignored };
        match list.key(press) {
            CompletionAction::Accept(choice) => self.accept_completion(&choice),
            CompletionAction::Cancel => {
                self.addresses.open = None;
                self.addresses.dismissed = Some((self.focus, self.recipient_start()));
                CompletionOutcome::Handled
            }
            CompletionAction::Changed => CompletionOutcome::Handled,
            CompletionAction::Pass => CompletionOutcome::Ignored,
        }
    }

    /// A click while the list is up. On one of its rows the address goes
    /// into the field; anywhere else in the list is inert. `Ignored`
    /// leaves the click to the form under it.
    pub fn completion_click(
        &mut self,
        x: f64,
        y: f64,
        layout: &ComposeLayout,
        window: Rect,
        m: &UiMetrics,
    ) -> CompletionOutcome {
        let focus = self.focus;
        let Some(anchor) = layout.value_rect(focus) else { return CompletionOutcome::Ignored };
        let Some(list) = &mut self.addresses.open else { return CompletionOutcome::Ignored };
        if !list.contains(x, y, anchor, window, m) {
            return CompletionOutcome::Ignored;
        }
        match list.click(x, y, anchor, window, m) {
            Some(choice) => self.accept_completion(&choice),
            None => CompletionOutcome::Handled,
        }
    }
}
