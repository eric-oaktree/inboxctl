//! Leaving the composer: the question a close puts up, and its answers.

use super::*;

/// The keys the confirmation modals hand back, one per [`ComposeAction`]
/// plus the answer that leaves the message alone.
pub(super) const ANSWER_SEND: &str = "send";
pub(super) const ANSWER_SAVE_DRAFT: &str = "save-draft";
pub(super) const ANSWER_DISCARD: &str = "discard";
pub(super) const ANSWER_CANCEL: &str = "cancel";

impl ComposeState {
    /// True while something inside the form answers Escape itself: the
    /// question a send or a close asks, the header picker, or the address
    /// suggestions under a recipient field. A composer in the message
    /// pane closes on Escape, and must not take one of these away from
    /// what put it up.
    pub fn takes_escape(&self) -> bool {
        self.closing.question.is_some() || self.picker.is_some() || self.addresses.open.is_some()
    }

    /// The question Cmd-W and the close button ask, so a message is never
    /// thrown away by the same key that closes a window with nothing in it.
    /// Discard comes first, so Enter right after the close discards.
    pub fn confirm_close(&mut self) {
        self.picker = None;
        self.addresses.open = None;
        self.closing.question = Some(Confirm::new(
            labels::CONFIRM_CLOSE,
            vec![
                ConfirmChoice { label: labels::DISCARD_ANSWER.to_string(), key: ANSWER_DISCARD.to_string() },
                ConfirmChoice {
                    label: SAVE_DRAFT_ANSWER.to_string(),
                    key: ANSWER_SAVE_DRAFT.to_string(),
                },
                ConfirmChoice { label: labels::CANCEL_ANSWER.to_string(), key: ANSWER_CANCEL.to_string() },
            ],
        ));
    }

    /// A close asked for by the window: the first one puts the question up,
    /// and one asked for again while it is already up is taken as meant.
    /// True when the window should go, which keeps a question the reader
    /// cannot see or does not want from making a composer unclosable.
    ///
    /// A form with nothing written in it goes at once: there is no message
    /// to save and none to discard, so the question would have no answer
    /// worth giving. With `confirm_discard` off, so does a form with a
    /// message in it: the reader asked not to be asked.
    ///
    /// A message already with the transport is neither discardable nor
    /// savable: it is gone or it is not, so the close waits for the
    /// answer, which the timeout on the conversation bounds.
    pub fn close_requested(&mut self, body: &str) -> bool {
        if self.sending {
            return false;
        }
        if self.closing.question.is_some() {
            return true;
        }
        if !self.closing.on_discard || self.is_empty(body) {
            return true;
        }
        self.confirm_close();
        false
    }

    /// Turns a modal's answer into the action it stands for, closing the
    /// modal either way. Cancel leaves the message where it was.
    pub(super) fn answer(&mut self, key: &str) -> Option<ComposeAction> {
        self.closing.question = None;
        match key {
            ANSWER_SEND => Some(ComposeAction::Send),
            ANSWER_SAVE_DRAFT => Some(ComposeAction::SaveDraft),
            ANSWER_DISCARD => Some(ComposeAction::Discard),
            _ => None,
        }
    }

    /// A press while a question is up; the modal owns the keyboard then,
    /// so every press is consumed and only an answer comes back.
    pub fn confirm_key(&mut self, press: &KeyPress) -> Option<ComposeAction> {
        let modal = self.closing.question.as_mut()?;
        match modal.key(press) {
            ConfirmAction::Choose(key) => self.answer(&key),
            ConfirmAction::Cancel => {
                self.closing.question = None;
                None
            }
            ConfirmAction::Changed | ConfirmAction::Pass => None,
        }
    }

    /// A click while a question is up. A click outside the modal dismisses
    /// it, the way a click outside the header picker does.
    pub fn confirm_click(
        &mut self,
        x: f64,
        y: f64,
        window: Rect,
        m: &UiMetrics,
    ) -> Option<ComposeAction> {
        let modal = self.closing.question.as_mut()?;
        match modal.click(x, y, window, m) {
            ConfirmClick::Choose(key) => self.answer(&key),
            ConfirmClick::Outside => {
                self.closing.question = None;
                None
            }
            ConfirmClick::Inside => None,
        }
    }
}
