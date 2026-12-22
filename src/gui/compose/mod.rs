//! The New Message form around the body editor: From/To/Subject inputs,
//! extra header rows added from a picker (Cc, Bcc, Reply-To — or Custom,
//! whose name is typed), a row of the files the message carries — dropped
//! on the window, chosen from the Send row's picker, or pasted as a
//! picture the body then names — a Send row under that, and an HTML preview
//! that appears beside the form only while the body reads as Markdown and
//! is to go out as HTML, on a splitter the writer drags, and the next
//! composer opens where this one left it. While Markdown is detected a
//! row under Subject says whether the body is sent as HTML or as the text
//! it was typed as; the last choice is what the next composer opens on. The recipient fields complete against the address book as
//! they are typed, one comma-separated recipient at a time. The body
//! editor itself stays the aux window's `EditorView`; this module owns
//! everything else and the focus between them.

use std::cell::Cell;

use winit::keyboard::NamedKey;

use crate::content::email::{Identity, Mailbox, PreferCompose, ReplyPosition, SignaturePosition};
use crate::labels::compose as labels;
use crate::content::markdown;
use crate::content::mime::{Format, Letter};
use crate::store::AttachedFile;

use super::reply::Draft;
use crate::shared::text_edit::PendingEdit;
use crate::shared::widgets::focus;

use super::draw::{Canvas, Rect};
use super::font::TextRenderer;
use super::layout::{SPLITTER_GRAB_POINTS, SPLITTER_POINTS};
use super::webview::{Blocking, HtmlView, Still};
use super::keys::{KeyFlow, KeyPress};
use super::widgets::completion::{Candidate, CompletionAction, Completions, Offer};
use super::widgets::confirm::{Confirm, ConfirmAction, ConfirmChoice, ConfirmClick};
use super::widgets::editor::{EditorView, Measure};
use super::widgets::file_name::elide_file_name;
use super::widgets::picker::{Picker, PickerAction, PickerClick, PickerItem};
use super::widgets::text_input::{
    ClipAction, EditAction, EmacsMap, TextInput, TextInputAction,
};
use super::widgets::{style, UiMetrics, draw_pane_frame};


mod attachments;
mod closing;
mod completion;
mod draw;
mod stops;
mod identity;
mod input;
mod layout;
#[cfg(test)]
mod tests;

pub use attachments::*;
use closing::*;
pub use completion::*;
pub use draw::*;
pub use identity::*;
pub use input::*;
pub use layout::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    From,
    To,
    Subject,
    /// The HTML/Text row under Subject, there only while the body reads
    /// as Markdown.
    Format,
    /// A Custom header's name; picked names are fixed.
    HeaderName(usize),
    HeaderValue(usize),
    /// The "Header" row; Enter (or a click) opens the picker.
    AddHeader,
    Body,
    /// One file on the attachments row; taking it removes that file.
    Attachment(usize),
    /// The Send row's actions and the folder the draft goes to.
    Send,
    SaveDraft,
    DraftFolder,
    /// The Send row's file picker.
    AddAttachment,
}

/// What the composer was told to do with the message it holds. The window
/// that owns the composer carries it out and disposes of the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeAction {
    Send,
    /// Keep the message in the folder the Send row names.
    SaveDraft,
    Discard,
}

const FIELDS: [(Focus, &str); 3] = [
    (Focus::From, labels::FIELD_FROM),
    (Focus::To, labels::FIELD_TO),
    (Focus::Subject, labels::FIELD_SUBJECT),
];

/// The headers the picker offers besides Custom.
const HEADER_CHOICES: [&str; 3] = ["Cc", "Bcc", "Reply-To"];
const CUSTOM_CHOICE: &str = labels::HEADER_CHOICE_CUSTOM;

/// The Send row, left to right: the draft action, the folder it names,
/// and the send at the far end. On the row the draft action runs into the
/// folder field beside it; on its own — as an answer to a question — it
/// is just the action.
const SAVE_DRAFT_LABEL: &str = labels::SAVE_DRAFT_LABEL;
const SAVE_DRAFT_ANSWER: &str = labels::SAVE_DRAFT_ANSWER;
/// The file picker, after the folder the draft goes to.
const ADD_ATTACHMENT_LABEL: &str = labels::ADD_ATTACHMENT_LABEL;
const SEND_LABEL: &str = labels::SEND_LABEL;
/// The format row: its label and the two choices across it.
const FORMAT_LABEL: &str = labels::FORMAT_LABEL;
const FORMAT_HTML: &str = labels::FORMAT_HTML;
const FORMAT_TEXT: &str = labels::FORMAT_TEXT;
/// What Send reads while the message is with the transport.
const SENDING_LABEL: &str = labels::SENDING_LABEL;

/// Send's box is padded this many times what the rest of the row is, so
/// the action the window is for is the one that reads as a button.
const SEND_PADDING: f64 = 3.0;

/// Where a draft goes when the account has no recognizable drafts folder.
/// Written as a path from the root, the way the field shows any folder.
pub const DEFAULT_DRAFTS_FOLDER: &str = "/Drafts";

pub struct ExtraHeader {
    pub name: TextInput,
    /// True for a Custom header, whose name stays editable.
    pub custom: bool,
    pub value: TextInput,
}

/// What a reply answers: the thread headers it carries, the text it quotes,
/// and where the writing starts.
pub struct ReplyContext {
    /// The side of the quote a reply opens its cursor on.
    position: ReplyPosition,
    /// The threading headers of the message being answered. They belong on
    /// the sent message, not in the form: nobody edits them.
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    /// The body this composer opened on: the quoted original and nothing
    /// else. What has been written since is the difference between it and
    /// the editor, and that difference is the only thing that can put the
    /// Markdown toggle up.
    opened: String,
    /// What the quoted original is made of. A plain-text one is
    /// characters, whatever they look like.
    quote: markdown::Quote,
    /// Where the quoted original begins in the body, which is where a
    /// signature placed before it goes.
    quote_at: QuoteAt,
}

/// The question a close puts up, and which answers it offers.
pub struct Closing {
    /// The question a send or a close is waiting on.
    pub question: Option<Confirm>,
    /// Whether Send asks first (`ui.confirm_send`).
    pub on_send: bool,
    pub on_discard: bool,
}

/// Address completion: the open list, the books it draws on, and the spot
/// it was dismissed at.
pub struct AddressCompletion {
    /// The address suggestions under the recipient field being typed in.
    pub open: Option<Completions>,
    /// The field and recipient an Escape dismissed the suggestions for.
    /// Typing on past that recipient does not bring them back: the reader
    /// who pressed Escape is writing an address the book does not have,
    /// and every further character would otherwise offer it again.
    dismissed: Option<(Focus, usize)>,
    /// Every known address as the string a field takes, best-known
    /// first; what the recipient fields complete against.
    book: Vec<Candidate>,
    identity_book: Vec<Candidate>,
}

/// The rendered preview beside the body, and the splitter between them.
pub struct PreviewPane {
    /// Bumped when the preview document changes; keys `HtmlView::load`,
    /// which ignores an id it already shows.
    revision: i64,
    /// Right-half preview; `None` where WebKit isn't available.
    view: Option<HtmlView>,
    html: String,
    /// Where the splitter sits, as a fraction of the window's width.
    split: f64,
    dragging: bool,
}

pub struct ComposeState {
    pub from: TextInput,
    pub to: TextInput,
    pub subject: TextInput,
    pub extra: Vec<ExtraHeader>,
    /// The folder Save Draft writes to, on the Send row.
    draft_folder: TextInput,
    pub focus: Focus,
    /// The files the message carries, listed on their own row between the
    /// body and the Send row: what a forward brought with it, and what has
    /// been dropped on the window, picked or pasted since.
    pub attachments: Vec<Attachment>,
    /// How many pictures have been pasted into this composer, which is
    /// what numbers the next one's name.
    pasted: usize,
    /// The attachment names the body has been rewritten to point at, in
    /// place of the paths it linked. A file taken off the row is not put
    /// back by the link that still names it.
    linked: std::collections::HashSet<String>,
    /// What a body that reads as Markdown goes out as. Opens on what the
    /// last composer was left at.
    format: Format,
    /// Whether the format row was on the form the last time it was laid
    /// out, which is what puts the row in the Tab order. The body is the
    /// editor's, so the form learns this from its layout.
    format_shown: Cell<bool>,
    /// The header picker while the "Header" row is activated.
    pub picker: Option<Picker>,
    pub closing: Closing,
    /// Whether a close with text in the form asks to save or discard
    /// (`ui.confirm_discard`).
    reply: ReplyContext,
    pub addresses: AddressCompletion,
    /// The identities the reader may send as, and the same list as the
    /// rows the From field completes against.
    identities: Vec<Identity>,
    /// The name of the identity the From field currently reads as, and
    /// whose settings the form is therefore carrying.
    active_identity: Option<String>,
    /// The signature a newly chosen identity brings, waiting to be put in
    /// the body. Empty where that identity has none, which is what takes
    /// the last one back out.
    pending_signature: Option<String>,
    /// The signature, written without the delimiter, that the pending one
    /// takes the place of.
    replaced_signature: Option<String>,
    /// True from the moment the message goes to the transport until the
    /// transport says what became of it. The form is read-only meanwhile:
    rendered: PreviewPane,
    /// what is on the wire is what the window is showing.
    sending: bool,
    /// True from the moment the message goes to the store as a draft
    /// until the store says it failed. A second save meanwhile would
    /// write a second row.
    saving: bool,
    /// The saved draft this form was opened from: the row Save Draft
    /// writes over, and the row a sent message takes with it.
    editing: Option<i64>,
    /// The rows this composer opened on, the way `opened` is the body it
    /// opened on. What the form holds beyond this is what the writer put
    /// there, and it is the only thing a close can throw away.
    opened_form: FormRows,
}

impl ComposeState {
    pub fn new(
        from: String,
        drafts: String,
        book: Vec<Candidate>,
        identities: Vec<Identity>,
        preview: Option<HtmlView>,
    ) -> Self {
        let identity_book = identities
            .iter()
            .map(|identity| {
                Candidate::annotated(
                    mailbox_string(&identity.from),
                    format!("identity: {}", identity.name),
                    identity.from.address.0.clone(),
                )
            })
            .collect();
        let mut compose = ComposeState {
            from: TextInput::new(from),
            to: TextInput::new(String::new()),
            subject: TextInput::new(String::new()),
            extra: Vec::new(),
            draft_folder: TextInput::new(drafts),
            focus: Focus::To,
            attachments: Vec::new(),
            pasted: 0,
            linked: std::collections::HashSet::new(),
            format: Format::default(),
            format_shown: Cell::new(false),
            picker: None,
            closing: Closing {
                question: None,
                on_send: true,
                on_discard: true,
            },
            reply: ReplyContext {
                position: ReplyPosition::Before,
                in_reply_to: None,
                references: None,
                opened: String::new(),
                quote: markdown::Quote::default(),
                quote_at: QuoteAt::Nowhere,
            },
            addresses: AddressCompletion {
                open: None,
                dismissed: None,
                book,
                identity_book,
            },
            identities,
            active_identity: None,
            pending_signature: None,
            replaced_signature: None,
            sending: false,
            rendered: PreviewPane {
                revision: 0,
                view: preview,
                html: String::new(),
                split: DEFAULT_SPLIT,
                dragging: false,
            },
            saving: false,
            editing: None,
            opened_form: FormRows::default(),
        };
        // The composer opens on an identity, so it opens carrying that
        // identity's settings rather than waiting to be told again.
        compose.sync_identity();
        compose
    }

    pub fn input(&self, focus: Focus) -> Option<&TextInput> {
        match focus {
            Focus::From => Some(&self.from),
            Focus::To => Some(&self.to),
            Focus::Subject => Some(&self.subject),
            Focus::HeaderName(index) => self.extra.get(index).map(|h| &h.name),
            Focus::HeaderValue(index) => self.extra.get(index).map(|h| &h.value),
            Focus::DraftFolder => Some(&self.draft_folder),
            Focus::Format
            | Focus::AddHeader
            | Focus::Body
            | Focus::Attachment(_)
            | Focus::Send
            | Focus::SaveDraft
            | Focus::AddAttachment => None,
        }
    }

    /// Fills the form from a reply, reply-all or forward. Cc goes in as an
    /// ordinary header row, the same one the picker adds, so it is
    /// editable and removable like any other. Focus lands where the reader
    /// has something to do: on the body for a reply, whose recipients are
    /// already right, and on To for a forward, which has none.
    pub fn apply(&mut self, draft: Draft) {
        self.to = TextInput::new(draft.to);
        self.subject = TextInput::new(draft.subject);
        if !draft.cc.is_empty() {
            self.extra.push(ExtraHeader {
                name: TextInput::new("Cc".to_string()),
                custom: false,
                value: TextInput::new(draft.cc),
            });
        }
        if let Some(folder) = draft.folder {
            self.draft_folder = TextInput::new(format!("/{folder}"));
        }
        self.attachments = draft.attachments;
        self.reply.in_reply_to = draft.in_reply_to;
        self.reply.references = draft.references;
        // A template is read like any saved draft and written like a new
        // message, so its own row outlives every use.
        self.editing = if draft.template { None } else { draft.editing };
        // A draft taken up again opens on nothing: every line of it was
        // written by whoever saved it, and it is theirs to be read as
        // Markdown. A reply opens on its quote, which is not.
        self.reply.opened = if draft.editing.is_some() { String::new() } else { draft.body };
        // Such a draft also carries the signature it was saved with, edits
        // and all, so the opening identity has nothing to put there: the
        // signature in the body is the writer's. Changing the identity in
        // the form still moves it, the way it does in any composer.
        if draft.editing.is_some() {
            self.pending_signature = None;
        }
        self.reply.quote = draft.quote;
        // A saved draft no longer says which line its quote opens with, so
        // the first quoted line stands for it.
        self.reply.quote_at = match (draft.attribution, draft.editing) {
            (Some(line), _) => QuoteAt::Attribution(line),
            (None, Some(_)) => QuoteAt::FirstQuoted,
            (None, None) => QuoteAt::Nowhere,
        };
        self.reply.position = draft.reply_position;
        self.focus = if self.to.text().is_empty() { Focus::To } else { Focus::Body };
        self.opened_form = self.form_rows();
    }

    /// True while the form holds nothing but what it opened with: no
    /// address, subject, header or file added or taken away, and a body
    /// still the quote it came with. The signature the identity put under
    /// the body is not writing either, so it is left out of the
    /// comparison, wherever it was put. Closing such a form throws nothing
    /// away, which is why it closes without asking.
    pub fn is_empty(&self, body: &str) -> bool {
        let style = SignatureStyle {
            undelimited: false,
            replaces: self
                .active()
                .filter(|identity| identity.signature_no_separator)
                .and_then(|identity| identity.signature.as_deref()),
        };
        let unsigned = |body: &str| {
            placed_signature(body, "", SignaturePosition::BeforeQuoted, &self.reply.quote_at, style).trim().to_string()
        };
        self.form_rows() == self.opened_form && unsigned(body) == unsigned(&self.reply.opened)
    }

    fn active(&self) -> Option<&Identity> {
        let name = self.active_identity.as_deref()?;
        self.identities.iter().find(|identity| identity.name == name)
    }

    pub fn input_mut(&mut self, focus: Focus) -> Option<&mut TextInput> {
        match focus {
            Focus::From => Some(&mut self.from),
            Focus::To => Some(&mut self.to),
            Focus::Subject => Some(&mut self.subject),
            Focus::HeaderName(index) => self.extra.get_mut(index).map(|h| &mut h.name),
            Focus::HeaderValue(index) => self.extra.get_mut(index).map(|h| &mut h.value),
            Focus::DraftFolder => Some(&mut self.draft_folder),
            Focus::Format
            | Focus::AddHeader
            | Focus::Body
            | Focus::Attachment(_)
            | Focus::Send
            | Focus::SaveDraft
            | Focus::AddAttachment => None,
        }
    }

    /// Whether `body` reads as Markdown: not on a reply to a plain-text
    /// message, yes once something Markdown has been written beside the
    /// quote, and yes from the start where the quote is itself Markdown.
    /// This is what puts the format row on the form.
    pub fn detects_markdown(&self, body: &str) -> bool {
        markdown::renders(&self.reply.opened, body, self.reply.quote)
    }

    /// What the form shows for `body`; what its layout is built from. The
    /// preview is up while the Markdown is to go out as HTML. Remembered,
    /// so the Tab order knows whether the format row is there.
    pub fn rendering(&self, body: &str) -> Rendering {
        let markdown = self.detects_markdown(body);
        self.format_shown.set(markdown);
        Rendering { markdown, preview: markdown && self.format == Format::Html }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Opens the composer on the format the last one was left at, unless
    /// the identity it opens on prefers one of its own.
    pub fn set_format(&mut self, format: Format) {
        let preferred = self.active().and_then(|identity| preferred_format(identity.prefer_compose));
        self.format = preferred.unwrap_or(format);
    }

    /// The folder Save Draft names, without the spaces around it.
    pub fn draft_folder(&self) -> &str {
        self.draft_folder.text().trim()
    }

    /// The form as the message it stands for, with `body` — which the
    /// editor beside the form owns — as its content. The rows go over
    /// whole: which of them are headers and which are only recipients is
    /// the message's business, not the form's.
    pub fn letter(&self, body: &str) -> Letter {
        let pictured = pictured_names(body);
        Letter {
            from: self.from.text().to_string(),
            to: self.to.text().to_string(),
            subject: self.subject.text().to_string(),
            extra: self
                .extra
                .iter()
                .map(|header| (header.name.text().to_string(), header.value.text().to_string()))
                .collect(),
            in_reply_to: self.reply.in_reply_to.clone(),
            references: self.reply.references.clone(),
            body: body.to_string(),
            quote: self.reply.quote,
            format: self.format,
            // A file the composer has no bytes for is left out: it is
            // listed, not carried. Nothing reaches here with one — the
            // send path stops a message that still lists one.
            //
            // Whether a file travels inline is the body's to say, as it
            // stands now: a picture the body shows is inline, and one it
            // no longer shows — the `!` edited off its link, or the link
            // deleted — goes as a file to save, where a reader finds it.
            attachments: self
                .attachments
                .iter()
                .filter_map(|file| {
                    Some(crate::content::mime::Attachment {
                        file_name: file.file.file_name.clone(),
                        mime_type: file.file.mime_type.clone(),
                        bytes: file.bytes.clone()?,
                        inline: pictured.contains(file.file_name()),
                    })
                })
                .collect(),
        }
    }

    /// The message is with the transport. The form stops taking edits: a
    /// recipient typed after the envelope went out would not be on it.
    pub fn begin_send(&mut self) {
        self.picker = None;
        self.addresses.open = None;
        self.closing.question = None;
        self.sending = true;
    }

    pub fn sending(&self) -> bool {
        self.sending
    }

    /// True while the message is on its way out or to the store: the
    /// answer comes back addressed to where the composer stands, so it
    /// has to stay there.
    pub fn in_flight(&self) -> bool {
        self.sending || self.saving
    }

    /// The message is on its way to the store as a draft.
    pub fn begin_save(&mut self) {
        self.saving = true;
    }

    /// What becomes of the message when the writer clicks away from the
    /// pane it is written in. Something written is kept as a draft
    /// without asking; a form with nothing written in it goes. `None`
    /// keeps the composer: the message is on the wire or already on its
    /// way to the store, or a question is up that the writer has to
    /// answer first.
    pub fn leave(&self, body: &str) -> Option<ComposeAction> {
        if self.sending || self.saving || self.closing.question.is_some() {
            return None;
        }
        if self.is_empty(body) {
            return Some(ComposeAction::Discard);
        }
        Some(ComposeAction::SaveDraft)
    }

    /// Whether the suggestion list is up. Tab and Enter belong to it while
    /// it is, which is what a script driving the form has to know before
    /// it presses either.
    pub fn completing(&self) -> bool {
        self.addresses.open.is_some()
    }

    /// The transport could not send the message. The form comes back —
    /// with everything that was written still in it — behind a note of
    /// what went wrong, so the send can be tried again once it is.
    pub fn send_failed(&mut self, reason: &str) {
        self.sending = false;
        self.closing.question = Some(Confirm::new(
            &labels::send_failed(reason),
            vec![ConfirmChoice { label: "OK".to_string(), key: ANSWER_CANCEL.to_string() }],
        ));
    }

    /// The saved draft this form is editing, if it was opened from one.
    pub fn editing(&self) -> Option<i64> {
        self.editing
    }

    /// The draft could not be written. The form stays up behind a note of
    /// why, with everything in it, so it can be saved again once it can.
    pub fn save_failed(&mut self, reason: &str) {
        self.saving = false;
        self.closing.question = Some(Confirm::new(
            &labels::draft_save_failed(reason),
            vec![ConfirmChoice { label: "OK".to_string(), key: ANSWER_CANCEL.to_string() }],
        ));
    }

    /// What the Send box reads, which is also what it is sized to.
    pub fn send_label(&self) -> &'static str {
        if self.sending { SENDING_LABEL } else { SEND_LABEL }
    }

    pub fn preview_still(&self) -> Option<std::rc::Rc<Still>> {
        self.rendered.view.as_ref().and_then(HtmlView::still)
    }

    /// The preview document: the page the body renders to, with every
    /// picture it names by a pasted file's name pointed at that file's own
    /// bytes. The preview fetches nothing, so a picture reaches it inline
    /// or not at all.
    fn preview_document(&self, body: &str) -> String {
        let mut page = preview_page(body, self.reply.quote);
        let pictured = pictured_names(body);
        for file in self.attachments.iter().filter(|file| pictured.contains(file.file_name())) {
            let Some(bytes) = &file.bytes else { continue };
            let data =
                format!("src=\"data:{};base64,{}\"", file.file.mime_type, crate::content::mime::base64(bytes));
            for name in crate::content::mime::named_as(file.file_name()) {
                page = page.replace(&format!("src=\"{name}\""), &data);
            }
        }
        page
    }
}
