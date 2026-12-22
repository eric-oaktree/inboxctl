//! What `n r`, `n R` and `n f` put in the composer.
//!
//! A reply is a [`Draft`]: the recipients, a `Re:`/`Fwd:` subject, the
//! threading headers, and a body holding the original under an attribution
//! line. The original is quoted as Markdown — an HTML message goes through
//! [`markdown::from_html`] first — so the composer, which edits text, can
//! edit it, and so the body reads as Markdown and goes back out as HTML.
//!
//! What gets quoted is the reader's selection when there is one, and the
//! whole body when there is not: answering one paragraph of a long message
//! is the common case, and pointing at it beats deleting the rest.
//!
//! Either way the quote comes from the part that was on screen. A message
//! carrying both an HTML and a text body is read in one of them, and a
//! reply written from the other would quote back text the reader never
//! saw — a GitHub notification read as text quoting the HTML alternative's
//! tracking links is the case that shows it.

use super::compose::{named_address, Attachment};
use crate::content::email::{Account, Identity, ReplyPosition};
use crate::content::markdown;
use crate::store::ShownMessage;

use chrono::TimeZone;

/// Which of the three the reader asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    /// To the sender alone.
    Reply,
    /// To the sender, with everyone else the message reached on Cc.
    ReplyAll,
    /// The message, its attachments, and no recipient.
    Forward,
}

/// The text the reader had selected when they asked for the reply, in
/// whichever form the pane they selected it in could give it: the body
/// widget hands over plain text, the webview hands over the HTML of the
/// selected range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Text(String),
    Html(String),
}

/// Which body the reader had on screen, and so which one the quote is
/// taken from when there is no selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// The webview, showing the message's HTML.
    Html,
    /// The body widget, showing the message's text.
    Text,
}

/// A composer's starting contents.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    /// The threading headers the sent message carries. Not shown in the
    /// form — nobody edits these — and not headers the reader added.
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    /// Carried by a forward, which lists what came with the message it
    /// forwards, and by a draft reopened for editing, which carries the
    /// bytes as well. Empty otherwise.
    pub attachments: Vec<Attachment>,
    /// The saved draft this composer is editing, whose row the next save
    /// replaces and a send drops. `None` for a message written from
    /// nothing.
    pub editing: Option<i64>,
    /// `editing` names a template: the composer opens it the way it opens
    /// any saved draft, and neither a save nor a send touches its row.
    pub template: bool,
    /// What the quoted original in `body` is made of, which decides
    /// whether it renders or stands as the characters it is written with.
    pub quote: markdown::Quote,
    /// The line the quote in `body` opens with, which is where a signature
    /// placed before the quote goes. `None` where nothing is quoted.
    pub attribution: Option<String>,
    /// Whether the writing goes above the quote or under it, which is
    /// where the composer puts the cursor.
    pub reply_position: ReplyPosition,
    /// The folder a save puts the draft in. `None` is the sending
    /// account's drafts folder.
    pub folder: Option<String>,
}

/// The identity `message` went out as, for `n E` to send it again: the one
/// whose address it is from, looked for first in the account it was
/// synchronized into. `None` when somebody else sent it.
pub fn sent_as<'a>(accounts: &'a [Account], message: &ShownMessage) -> Option<&'a Identity> {
    let enabled = || accounts.iter().filter(|account| account.enabled);
    enabled()
        .filter(|account| account.name == message.account)
        .chain(enabled())
        .find_map(|account| account.identity_for(&message.from_addr))
}

/// Builds the draft. `mine` is the reader's own addresses, which a
/// reply-all drops from the recipients rather than mailing them back to
/// themselves. `reply_line` and `position` are the answering identity's
/// attribution, as [`crate::content::reply_line`] reads it, and the side of the
/// quote it writes on; a forward says whose message it is in its own
/// words and is written above it either way. `copy_self` is the answering
/// identity's own mailbox when it asks to be copied on a reply-all
/// (`reply_all_include_self`); it goes on Cc after everyone else.
#[allow(clippy::too_many_arguments)]
pub fn draft(
    kind: ReplyKind,
    message: &ShownMessage,
    selection: Option<&Selection>,
    reading: Reading,
    mine: &[String],
    reply_line: Option<&str>,
    position: ReplyPosition,
    copy_self: Option<&str>,
) -> Draft {
    let position = match kind {
        ReplyKind::Forward => ReplyPosition::Before,
        ReplyKind::Reply | ReplyKind::ReplyAll => position,
    };
    let sender = sender_mailbox(message);
    let attribution = match (kind, reply_line) {
        (ReplyKind::Reply | ReplyKind::ReplyAll, Some(line)) => crate::content::reply_line::render(
            line,
            &crate::content::reply_line::Answered {
                name: message.from_name.as_deref(),
                address: &message.from_addr,
                subject: &message.subject,
                date: message.date,
            },
        ),
        _ => attribution(kind, message.date, &sender),
    };
    let (to, cc) = match kind {
        ReplyKind::Reply => (reply_target(message), String::new()),
        ReplyKind::ReplyAll => {
            let to = reply_target(message);
            (to.clone(), reply_all_cc(message, &to, mine, copy_self))
        }
        // A forward is addressed by the reader, not by the message.
        ReplyKind::Forward => (String::new(), String::new()),
    };
    let (body, quote) = quoted_body(message, selection, reading, &attribution, position);
    Draft {
        to,
        cc,
        subject: prefixed_subject(kind, &message.subject),
        body,
        quote,
        attribution: Some(attribution),
        folder: None,
        reply_position: position,
        in_reply_to: match kind {
            // A forward starts its own thread; it answers nothing.
            ReplyKind::Forward => None,
            _ => message.message_id.clone(),
        },
        references: match kind {
            ReplyKind::Forward => None,
            _ => threaded_references(message),
        },
        attachments: match kind {
            ReplyKind::Forward => {
                message.attachments.iter().cloned().map(Attachment::listed).collect()
            }
            _ => Vec::new(),
        },
        editing: None,
        template: false,
    }
}

/// `Jane Doe <jane@example.test>`, or the bare address.
fn sender_mailbox(message: &ShownMessage) -> String {
    named_address(message.from_name.as_deref(), &message.from_addr)
}

/// Where the answer goes: `Reply-To` when the message names one, the
/// sender otherwise.
fn reply_target(message: &ShownMessage) -> String {
    match &message.reply_to {
        Some(reply_to) if !reply_to.trim().is_empty() => reply_to.trim().to_string(),
        _ => sender_mailbox(message),
    }
}

/// Everyone else the message reached — its To and Cc — minus the reader
/// and minus whoever is already on the reply's To line. Order is kept and
/// duplicates dropped, comparing by address so a differing display name
/// does not mail somebody twice. `copy_self` comes last, unless the To line
/// already reaches it.
fn reply_all_cc(message: &ShownMessage, to: &str, mine: &[String], copy_self: Option<&str>) -> String {
    let addressed: Vec<String> = crate::store::parse_address_list(to)
        .into_iter()
        .map(|(_, address)| address.to_lowercase())
        .collect();
    let mut seen = addressed.clone();
    seen.extend(mine.iter().map(|address| address.to_lowercase()));
    // The sender is on To even when a Reply-To sent the answer elsewhere.
    seen.push(message.from_addr.to_lowercase());
    let mut out: Vec<String> = Vec::new();
    for raw in [&message.to_addrs, &message.cc_addrs] {
        for (name, address) in crate::store::parse_address_list(raw) {
            let key = address.to_lowercase();
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            out.push(match name {
                Some(name) if !name.is_empty() => format!("{name} <{address}>"),
                _ => address,
            });
        }
    }
    if let Some(own) = copy_self {
        let reached = crate::store::parse_address_list(own)
            .into_iter()
            .all(|(_, address)| addressed.contains(&address.to_lowercase()));
        if !reached {
            out.push(own.to_string());
        }
    }
    out.join(", ")
}

/// `Re: ` for a reply, `Fwd: ` for a forward — added only when the subject
/// does not already carry that prefix, so a thread does not accumulate
/// them.
fn prefixed_subject(kind: ReplyKind, subject: &str) -> String {
    let subject = subject.trim();
    let (prefix, existing): (&str, &[&str]) = match kind {
        ReplyKind::Forward => ("Fwd: ", &["fwd:", "fw:"]),
        _ => ("Re: ", &["re:"]),
    };
    let lowered = subject.to_lowercase();
    if existing.iter().any(|known| lowered.starts_with(known)) {
        subject.to_string()
    } else {
        format!("{prefix}{subject}")
    }
}

/// The `References` a reply carries: the original's own chain with its
/// `Message-ID` appended.
fn threaded_references(message: &ShownMessage) -> Option<String> {
    let existing = message.references.as_deref().unwrap_or_default().trim();
    match (existing.is_empty(), message.message_id.as_deref()) {
        (true, None) => None,
        (true, Some(id)) => Some(id.trim().to_string()),
        (false, None) => Some(existing.to_string()),
        (false, Some(id)) => Some(format!("{existing} {}", id.trim())),
    }
}

/// The composer's body: the attribution, the original quoted beneath it,
/// and the line the cursor opens on — above the attribution, or under the
/// quote past a blank line that keeps the writing out of the blockquote.
/// One empty line above, not two: a second one is a blank line to delete.
fn quoted_body(
    message: &ShownMessage,
    selection: Option<&Selection>,
    reading: Reading,
    attribution: &str,
    position: ReplyPosition,
) -> (String, markdown::Quote) {
    let (original, form) = original_markdown(message, selection, reading);
    // A picture spelled out as its address is megabytes of base64 in the
    // composer, whichever part or selection it came from.
    let quoted = quote(&markdown::without_data_uris(&original));
    let body = match position {
        ReplyPosition::Before => format!("\n{attribution}\n{quoted}"),
        ReplyPosition::After => format!("{attribution}\n{quoted}\n\n"),
    };
    (body, form)
}

/// The line above the quote. A reply names when the original was written,
/// a forward names that it is somebody else's message.
fn attribution(kind: ReplyKind, date: i64, sender: &str) -> String {
    let when = chrono::Local
        .timestamp_opt(date, 0)
        .single()
        .map(|date| date.format("%Y-%m-%d %H:%M").to_string());
    match (kind, when) {
        (ReplyKind::Forward, Some(when)) => format!("Forwarded message from {sender}, {when}:"),
        (ReplyKind::Forward, None) => format!("Forwarded message from {sender}:"),
        (_, Some(when)) => format!("On {when}, {sender} wrote:"),
        (_, None) => format!("{sender} wrote:"),
    }
}

/// What the quote is made of: the selection when the reader made one, and
/// the whole body of the part they were reading otherwise.
///
/// HTML becomes Markdown, which is what makes a quoted HTML original
/// render as the message it was. A text original goes in as it stands —
/// the composer holds text, and a marker in it is a character the sender
/// typed. Which of the two it is travels with the draft as
/// [`markdown::Quote`], and that is what keeps the difference afterwards.
///
/// The part that was on screen comes first and the other one only stands
/// in for it, so a message carrying only one body is quoted whichever
/// pane the reader left the toggle in.
fn original_markdown(
    message: &ShownMessage,
    selection: Option<&Selection>,
    reading: Reading,
) -> (String, markdown::Quote) {
    match selection {
        Some(Selection::Html(html)) => (markdown::from_html(html), markdown::Quote::Markdown),
        Some(Selection::Text(text)) => (text.to_string(), markdown::Quote::Literal),
        None => {
            let html = || {
                message
                    .body_html
                    .as_deref()
                    .map(|html| (markdown::from_html(html), markdown::Quote::Markdown))
            };
            let text = || {
                message
                    .body_text
                    .as_deref()
                    .map(|text| (text.to_string(), markdown::Quote::Literal))
            };
            match reading {
                Reading::Html => html().or_else(text),
                Reading::Text => text().or_else(html),
            }
            // Nothing quoted is nothing to hold back.
            .unwrap_or_else(|| (String::new(), markdown::Quote::Markdown))
        }
    }
}

/// Markdown blockquote: `> ` before every line, and a bare `>` where the
/// line is empty, so the quote stays one block instead of breaking into
/// several at every paragraph gap.
fn quote(text: &str) -> String {
    text.trim_end()
        .lines()
        .map(|line| {
            let line = line.trim_end();
            if line.is_empty() { ">".to_string() } else { format!("> {line}") }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> ShownMessage {
        ShownMessage {
            id: 7,
            account: "1".to_string(),
            imap_folder: None,
            date: 0,
            from_name: Some("Anna Roth".to_string()),
            from_addr: "anna@example.test".to_string(),
            to_addrs: "Alex <alex@example.test>, Bo <bo@example.test>".to_string(),
            cc_addrs: "Cleo <cleo@example.test>".to_string(),
            subject: "Review on Thursday".to_string(),
            tags: Vec::new(),
            body_text: Some("Can we move it?".to_string()),
            body_html: None,
            reply_to: None,
            message_id: Some("<a1@example.test>".to_string()),
            in_reply_to: None,
            references: None,
            draft: false,
            attachments: Vec::new(),
        }
    }

    fn mine() -> Vec<String> {
        vec!["alex@example.test".to_string()]
    }

    /// An account named `name` sending as `alex`, under the identity `identity`.
    fn sending_account(name: &str, identity: &str, enabled: bool) -> Account {
        let server = "protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
             security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n";
        toml::from_str(&format!(
            "name = \"{name}\"\nemail_address = \"alex@example.test\"\nenabled = {enabled}\n\
             [[identities]]\nname = \"{identity}\"\nfrom = \"Alex <alex@example.test>\"\n\
             [incoming]\n{server}[outgoing]\n{server}"
        ))
        .expect("account should parse")
    }

    #[test]
    fn a_sent_message_is_sent_again_as_its_identity_from_its_own_account() {
        let accounts = [sending_account("0", "other", true), sending_account("1", "own", true)];
        let sent = ShownMessage { from_addr: "Alex@example.test".to_string(), ..message() };
        assert_eq!(sent_as(&accounts, &sent).map(|identity| identity.name.as_str()), Some("own"));
        // Synchronized into an account that does not send as it.
        let elsewhere = ShownMessage { account: "9".to_string(), from_addr: sent.from_addr.clone(), ..message() };
        assert_eq!(sent_as(&accounts, &elsewhere).map(|identity| identity.name.as_str()), Some("other"));
        let disabled = [sending_account("1", "own", false)];
        assert!(sent_as(&disabled, &sent).is_none());
        assert!(sent_as(&accounts, &message()).is_none(), "somebody else's message");
    }

    #[test]
    fn a_reply_goes_to_the_sender_alone() {
        let draft = draft(ReplyKind::Reply, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(draft.to, "Anna Roth <anna@example.test>");
        assert!(draft.cc.is_empty());
        assert_eq!(draft.subject, "Re: Review on Thursday");
    }

    #[test]
    fn a_reply_all_ccs_the_others_but_not_the_reader() {
        let draft = draft(ReplyKind::ReplyAll, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(draft.to, "Anna Roth <anna@example.test>");
        assert_eq!(draft.cc, "Bo <bo@example.test>, Cleo <cleo@example.test>");
    }

    #[test]
    fn a_reply_all_does_not_repeat_an_address_the_message_listed_twice() {
        let mut message = message();
        message.cc_addrs = "Bo <bo@example.test>, BO <BO@EXAMPLE.TEST>".to_string();
        let draft = draft(ReplyKind::ReplyAll, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(draft.cc, "Bo <bo@example.test>");
    }

    #[test]
    fn a_reply_all_copies_the_reader_when_the_identity_asks() {
        let own = Some("Alex <alex@example.test>");
        let all = draft(ReplyKind::ReplyAll, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, own);
        assert_eq!(all.cc, "Bo <bo@example.test>, Cleo <cleo@example.test>, Alex <alex@example.test>");
        // Once, though the message listed the reader too.
        assert_eq!(all.cc.matches("alex@example.test").count(), 1);
        // A plain reply copies nobody.
        let reply = draft(ReplyKind::Reply, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, own);
        assert!(reply.cc.is_empty());
        // Answering one's own message: the To line already reaches the reader.
        let mut sent = message();
        sent.from_addr = "ALEX@example.test".to_string();
        let again = draft(ReplyKind::ReplyAll, &sent, None, Reading::Text, &mine(), None, ReplyPosition::Before, own);
        assert!(!again.cc.contains("alex@example.test"), "{}", again.cc);
    }

    #[test]
    fn a_reply_to_header_takes_the_answer_and_the_sender_stays_off_cc() {
        let mut message = message();
        message.reply_to = Some("list@example.test".to_string());
        let reply = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(reply.to, "list@example.test");

        let all = draft(ReplyKind::ReplyAll, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(all.to, "list@example.test");
        assert!(!all.cc.contains("anna@example.test"));
    }

    #[test]
    fn a_forward_has_no_recipient_and_carries_the_attachments() {
        let mut message = message();
        message.attachments = vec![crate::store::AttachedFile {
            file_name: "invoice.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size_bytes: 1024,
        }];
        let draft = draft(ReplyKind::Forward, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.to.is_empty() && draft.cc.is_empty());
        assert_eq!(draft.subject, "Fwd: Review on Thursday");
        assert_eq!(draft.attachments.len(), 1);
        // A forward opens a thread of its own.
        assert_eq!(draft.in_reply_to, None);
        assert_eq!(draft.references, None);
    }

    #[test]
    fn a_reply_keeps_the_attachments_out() {
        let mut message = message();
        message.attachments = vec![crate::store::AttachedFile {
            file_name: "invoice.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size_bytes: 1024,
        }];
        assert!(draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None).attachments.is_empty());
    }

    #[test]
    fn an_answered_subject_does_not_collect_prefixes() {
        assert_eq!(prefixed_subject(ReplyKind::Reply, "Re: Agenda"), "Re: Agenda");
        assert_eq!(prefixed_subject(ReplyKind::Reply, "RE: Agenda"), "RE: Agenda");
        assert_eq!(prefixed_subject(ReplyKind::Forward, "Fwd: Agenda"), "Fwd: Agenda");
        assert_eq!(prefixed_subject(ReplyKind::Forward, "FW: Agenda"), "FW: Agenda");
        // The other prefix still applies: forwarding a reply is a forward.
        assert_eq!(prefixed_subject(ReplyKind::Forward, "Re: Agenda"), "Fwd: Re: Agenda");
    }

    #[test]
    fn a_reply_joins_the_thread_it_answers() {
        let mut message = message();
        message.references = Some("<root@example.test>".to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(draft.in_reply_to.as_deref(), Some("<a1@example.test>"));
        assert_eq!(draft.references.as_deref(), Some("<root@example.test> <a1@example.test>"));
    }

    #[test]
    fn a_thread_that_starts_here_references_only_the_message_answered() {
        let draft = draft(ReplyKind::Reply, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert_eq!(draft.references.as_deref(), Some("<a1@example.test>"));
    }

    #[test]
    fn the_body_quotes_the_original_under_an_attribution() {
        let mut message = message();
        message.body_text = Some("Can we move it?\n\nAgenda follows.".to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        // One line to write on above the attribution, and no second one to
        // delete.
        assert!(draft.body.starts_with("\nOn "));
        assert!(draft.body.contains("Anna Roth <anna@example.test> wrote:"));
        assert!(draft.body.contains("> Can we move it?"));
        // A paragraph gap inside the quote stays inside it.
        assert!(draft.body.contains("\n>\n"));
        assert!(draft.body.contains("> Agenda follows."));
    }

    #[test]
    fn a_reply_written_under_the_quote_opens_on_a_line_below_it() {
        let mut message = message();
        message.body_text = Some("Can we move it?".to_string());
        let reply = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), Some("{name}:"), ReplyPosition::After, None);
        // A blank line between the quote and the writing, so the writing
        // does not run on into the blockquote.
        assert_eq!(reply.body, "Anna Roth:\n> Can we move it?\n\n");
        assert_eq!(reply.reply_position, ReplyPosition::After);

        // A forward is written above what it forwards either way.
        let forward = draft(ReplyKind::Forward, &message, None, Reading::Text, &mine(), None, ReplyPosition::After, None);
        assert!(forward.body.starts_with("\nForwarded message"));
        assert_eq!(forward.reply_position, ReplyPosition::Before);
    }

    #[test]
    fn a_message_read_as_html_is_quoted_as_markdown() {
        let mut message = message();
        message.body_text = Some("ignored".to_string());
        message.body_html = Some("<p>Please read <b>this</b>.</p><ul><li>one</li></ul>".to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Html, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("> Please read **this**."));
        assert!(draft.body.contains("> - one"));
        assert!(!draft.body.contains("ignored"));
    }

    #[test]
    fn an_html_paragraph_gap_is_one_quoted_blank_line() {
        let mut message = message();
        message.body_html =
            Some("<div>Line</div><div><br></div><div>Second line</div>".to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Html, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.ends_with("> Line\n>\n> Second line"), "{:?}", draft.body);
    }

    #[test]
    fn a_message_read_as_text_quotes_its_text_part() {
        let mut message = message();
        message.body_text = Some("Anna wrote this in plain text.".to_string());
        message.body_html =
            Some("<p>the HTML alternative, with <a href=\"http://track\">a link</a></p>"
                .to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("> Anna wrote this in plain text."));
        assert!(!draft.body.contains("HTML alternative"));
        assert!(!draft.body.contains("http://track"));
    }

    #[test]
    fn no_quote_carries_an_inline_picture_s_base64() {
        let picture = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==";
        let mut message = message();
        message.body_text = Some(format!("Chart below.\n[{picture}]\nThanks."));
        message.body_html = Some(format!(
            "<p>Chart below.</p><img src=\"{picture}\"><p><a href=\"{picture}\">full size</a></p>"
        ));
        let selection = Selection::Text(format!("[{picture}]\nThanks."));
        for (reading, selection) in [(Reading::Text, None), (Reading::Html, None), (Reading::Text, Some(&selection))] {
            let draft = draft(ReplyKind::Reply, &message, selection, reading, &mine(), None, ReplyPosition::Before, None);
            assert!(!draft.body.contains("base64"), "{:?}", draft.body);
            assert!(draft.body.contains("Thanks.") || draft.body.contains("full size"), "{:?}", draft.body);
        }
    }

    #[test]
    fn the_pane_a_message_has_no_body_for_falls_back_to_the_other() {
        let mut html_only = message();
        html_only.body_text = None;
        html_only.body_html = Some("<p>only HTML here</p>".to_string());
        let text_pane = draft(ReplyKind::Reply, &html_only, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(text_pane.body.contains("> only HTML here"));

        let mut text_only = message();
        text_only.body_text = Some("only text here".to_string());
        text_only.body_html = None;
        let html_pane = draft(ReplyKind::Reply, &text_only, None, Reading::Html, &mine(), None, ReplyPosition::Before, None);
        assert!(html_pane.body.contains("> only text here"));
    }

    #[test]
    fn a_text_selection_is_quoted_instead_of_the_whole_body() {
        let mut message = message();
        message.body_text = Some("First paragraph.\n\nSecond paragraph.".to_string());
        let selection = Selection::Text("Second paragraph.".to_string());
        let draft = draft(ReplyKind::Reply, &message, Some(&selection), Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("> Second paragraph."));
        assert!(!draft.body.contains("First paragraph."));
    }

    #[test]
    fn an_html_selection_is_converted_before_it_is_quoted() {
        let mut message = message();
        message.body_html = Some("<p>whole body</p>".to_string());
        let selection = Selection::Html("<b>just this</b>".to_string());
        let draft = draft(ReplyKind::Reply, &message, Some(&selection), Reading::Html, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("> **just this**"));
        assert!(!draft.body.contains("whole body"));
    }

    #[test]
    fn a_quoted_text_original_goes_in_as_it_stands_and_is_marked_literal() {
        let mut message = message();
        message.body_text = Some("Jobs:\n  * Test shard 2 succeeded".to_string());
        message.body_html = None;
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        // The editor holds the sender's own characters, backslashes
        // nowhere; what they are made of travels beside the body.
        assert!(draft.body.contains(">   * Test shard 2 succeeded"));
        assert!(!draft.body.contains('\\'));
        assert_eq!(draft.quote, markdown::Quote::Literal);
        // So the composer opens with the Markdown toggle down.
        assert!(!markdown::renders(&draft.body, &draft.body, draft.quote));
    }

    #[test]
    fn a_quoted_html_original_is_marked_markdown() {
        let mut message = message();
        message.body_text = None;
        message.body_html = Some("<ul><li>one</li><li>two</li></ul>".to_string());
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Html, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("> - one"));
        assert_eq!(draft.quote, markdown::Quote::Markdown);
        // An HTML original is Markdown by definition: the toggle is up
        // from the start, so the quote reads as the message it was.
        assert!(markdown::renders(&draft.body, &draft.body, draft.quote));
    }

    #[test]
    fn a_text_selection_is_marked_literal_too() {
        let mut message = message();
        message.body_text = Some("  * Lint succeeded".to_string());
        let selection = Selection::Text("  * Lint succeeded".to_string());
        let draft = draft(ReplyKind::Reply, &message, Some(&selection), Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains(">   * Lint succeeded"));
        assert_eq!(draft.quote, markdown::Quote::Literal);
    }

    #[test]
    fn writing_markdown_beside_a_literal_quote_puts_the_toggle_up() {
        let mut message = message();
        message.body_text = Some("Jobs:\n  * Test shard 2 succeeded".to_string());
        message.body_html = None;
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        let written = format!("Two things:\n\n- merge it\n- tag it\n{}", draft.body);
        assert!(markdown::renders(&draft.body, &written, draft.quote));
        // And the quote stays the characters it was made of.
        let rendered = markdown::to_html(&written, draft.quote);
        assert!(rendered.contains("<li>merge it</li>"));
        assert!(!rendered.contains("<li>Test shard 2 succeeded</li>"));
    }

    #[test]
    fn a_reply_opens_its_quote_with_the_identitys_reply_line() {
        let line = Some("{name} ({address}) on {subject}:");
        let reply = draft(ReplyKind::Reply, &message(), None, Reading::Text, &mine(), line, ReplyPosition::Before, None);
        let written = "Anna Roth (anna@example.test) on Review on Thursday:";
        assert!(reply.body.starts_with(&format!("\n{written}\n> ")), "{}", reply.body);
        // The line is kept, so a signature can be put above it.
        assert_eq!(reply.attribution.as_deref(), Some(written));
        // A forward keeps saying whose message it carries.
        let forward = draft(ReplyKind::Forward, &message(), None, Reading::Text, &mine(), line, ReplyPosition::Before, None);
        assert!(forward.body.contains("Forwarded message from Anna Roth"));
    }

    #[test]
    fn a_forward_says_whose_message_it_is() {
        let draft = draft(ReplyKind::Forward, &message(), None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("Forwarded message from Anna Roth <anna@example.test>"));
        assert!(draft.body.contains("> Can we move it?"));
    }

    #[test]
    fn a_message_with_no_body_still_makes_a_draft() {
        let mut message = message();
        message.body_text = None;
        let draft = draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None);
        assert!(draft.body.contains("wrote:"));
    }

    #[test]
    fn a_sender_without_a_name_is_quoted_by_address() {
        let mut message = message();
        message.from_name = None;
        assert_eq!(draft(ReplyKind::Reply, &message, None, Reading::Text, &mine(), None, ReplyPosition::Before, None).to, "anna@example.test");
    }
}
