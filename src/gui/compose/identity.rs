//! Who the letter is from: the identity's headers and signature, and where a reply's text starts.

use super::*;

/// The headers an identity fills in, in the order its rows are added.
/// Organization is not one of the picker's names, so a row carrying it is
/// a Custom one and keeps its name editable like any other.
pub(super) const IDENTITY_REPLY_TO: &str = "Reply-To";
pub(super) const IDENTITY_BCC: &str = "Bcc";
pub(super) const IDENTITY_ORGANIZATION: &str = "Organization";

/// The line RFC 3676 §4.3 puts before a signature. Written with the
/// trailing space it specifies; recognized without it, since editors that
/// strip trailing whitespace leave a bare `--` behind.
pub(super) const SIGNATURE_DELIMITER: &str = "-- ";

/// How a signature is written into the body and found there again.
/// The default writes the delimiter above it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SignatureStyle<'a> {
    /// Leaves the delimiter out: the signature follows the body after a
    /// blank line.
    pub undelimited: bool,
    /// A signature written without the delimiter that the body may still
    /// carry. Having no delimiter to be found by, it is found by its text.
    pub replaces: Option<&'a str>,
}

impl SignatureStyle<'_> {
    /// Where the writer's own signature starts in `lines`: the last
    /// delimiter, or else the last place `replaces` is written in full.
    fn start(&self, lines: &[&str]) -> Option<usize> {
        let delimited = lines.iter().rposition(|line| line.trim_end() == "--");
        let replaced = self.replaces.and_then(|text| {
            let text: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
            if text.is_empty() || text.len() > lines.len() {
                return None;
            }
            (0..=lines.len() - text.len())
                .rev()
                .find(|&at| lines[at..at + text.len()].iter().map(|line| line.trim_end()).eq(text.iter().copied()))
        });
        delimited.max(replaced)
    }
}

/// Puts the signature of a newly chosen identity into the body, in place
/// of the one the identity before it left there. The form settles which
/// identity is in force and the editor holds the text, so this is where
/// the two meet. Does nothing until an identity changes; hands back the
/// identity when one did.
pub fn take_identity_signature(compose: &mut ComposeState, editor: &mut EditorView) -> Option<Identity> {
    let signature = compose.take_pending_signature()?;
    let body = compose.signed(&editor.text(), &signature);
    editor.set_text(&body);
    compose.active().cloned()
}

/// Puts a reply's cursor under its quote when the identity writes there,
/// once the signature has taken its place. Leaves every other composer
/// where the editor opened it: at the top.
pub fn place_reply_cursor(compose: &ComposeState, editor: &mut EditorView) {
    if compose.reply.position != ReplyPosition::After {
        return;
    }
    let Some((body, row)) = under_quote(&editor.text(), &compose.reply.quote_at) else { return };
    editor.set_text(&body);
    editor.cursor_to_line(row);
}

/// `Jane Doe <jane@example.com>`, or the bare address without a name.
pub fn mailbox_string(mailbox: &Mailbox) -> String {
    named_address(mailbox.name.as_deref(), &mailbox.address.0)
}

/// `Jane Doe <jane@example.test>`, or the bare address where there is no
/// name to show: a name that is empty is no name.
pub fn named_address(name: Option<&str>, address: &str) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("{name} <{address}>"),
        _ => address.to_string(),
    }
}

/// What an identity's options put in the Reply-To, Bcc and Organization
/// rows, in that order. An option the identity does not set is the empty
/// string, which is the absence of the row rather than an empty one.
pub(super) fn identity_headers(identity: &Identity) -> [String; 3] {
    let options = &identity.options;
    [
        options.reply_to.as_ref().map(mailbox_string).unwrap_or_default(),
        options.bcc.iter().map(mailbox_string).collect::<Vec<_>>().join(", "),
        options.organization.clone().unwrap_or_default(),
    ]
}

/// The format an identity's `prefer_compose` switches to, if any.
pub(super) fn preferred_format(prefer: PreferCompose) -> Option<Format> {
    match prefer {
        PreferCompose::None => None,
        PreferCompose::Html => Some(Format::Html),
        PreferCompose::Text => Some(Format::Text),
    }
}

/// Where the quoted original begins in a composer's body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum QuoteAt {
    /// Nothing is quoted: a message written from nothing.
    #[default]
    Nowhere,
    /// At the attribution line the reply was opened with, or at the first
    /// quoted line once the writer has edited that line away.
    Attribution(String),
    /// At the first quoted line, and the line above it when that is not
    /// blank — a saved draft's own attribution.
    FirstQuoted,
}

pub(super) fn quote_start(lines: &[&str], at: &QuoteAt) -> Option<usize> {
    let first_quoted = || {
        let index = lines.iter().position(|line| line.starts_with('>'))?;
        Some(if index > 0 && !lines[index - 1].trim().is_empty() { index - 1 } else { index })
    };
    match at {
        QuoteAt::Nowhere => None,
        QuoteAt::Attribution(attribution) => lines
            .iter()
            .position(|line| line.trim() == attribution.trim())
            .or_else(first_quoted),
        QuoteAt::FirstQuoted => first_quoted(),
    }
}

/// The body with an empty line to write on under the quote, a blank line
/// apart from it and from whatever follows, and the index of that line.
/// `None` where nothing is quoted.
pub(super) fn under_quote(body: &str, at: &QuoteAt) -> Option<(String, usize)> {
    let lines: Vec<&str> = body.lines().collect();
    let start = quote_start(&lines, at)?;
    let mut end = start;
    if !lines[end].starts_with('>') {
        end += 1;
    }
    while lines.get(end).is_some_and(|line| line.starts_with('>')) {
        end += 1;
    }
    let rest: Vec<&str> = lines[end..].iter().copied().skip_while(|line| line.trim().is_empty()).collect();
    let mut out: Vec<&str> = lines[..end].to_vec();
    out.extend(["", ""]);
    if !rest.is_empty() {
        out.push("");
        out.extend(rest);
    }
    Some((out.join("\n") + "\n", end + 1))
}

/// The body with `signature` above the quote or under it, and with no
/// other signature of the writer's in either place — so a change to an
/// identity that signs elsewhere moves the signature rather than leaving
/// two. A body with no quote signs at the end whatever `position` says.
pub fn placed_signature(
    body: &str,
    signature: &str,
    position: SignaturePosition,
    at: &QuoteAt,
    style: SignatureStyle,
) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let Some(start) = quote_start(&lines, at) else { return with_signature(body, signature, style) };
    let (writing, quoted) = lines.split_at(start);
    let signed_above = style.start(writing).is_some();
    if position == SignaturePosition::AfterQuoted && !signed_above {
        return with_signature(body, signature, style);
    }
    let (above, below) = match position {
        SignaturePosition::BeforeQuoted => (signature, ""),
        SignaturePosition::AfterQuoted => ("", signature),
    };
    let writing = with_signature(&writing.join("\n"), above, style);
    let quoted = with_signature(&quoted.join("\n"), below, style);
    if writing.is_empty() {
        format!("\n{quoted}")
    } else if writing.ends_with('\n') {
        format!("{writing}\n{quoted}")
    } else {
        format!("{writing}\n\n{quoted}")
    }
}

/// The body with `signature` under the delimiter, in place of whatever
/// signature was under it before — which is what lets a change of
/// identity swap one for the other rather than stacking them. An empty
/// signature leaves the body without one.
///
/// The delimiter is looked for from the end, so a quoted reply carrying
/// the sender's own signature keeps it: only the last one on the message
/// is the writer's.
pub fn with_signature(body: &str, signature: &str, style: SignatureStyle) -> String {
    let mut lines: Vec<&str> = body.lines().collect();
    if let Some(at) = style.start(&lines) {
        lines.truncate(at);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let kept = lines.join("\n");
    let signature = signature.trim_end();
    if signature.is_empty() {
        return kept;
    }
    // A body with something in it keeps a blank line between it and the
    // signature; an empty one still opens with a line to write on.
    let gap = if kept.is_empty() { "\n" } else { "\n\n" };
    if style.undelimited {
        format!("{kept}{gap}{signature}\n")
    } else {
        format!("{kept}{gap}{SIGNATURE_DELIMITER}\n{signature}\n")
    }
}

impl ComposeState {
    /// `body` signed with `signature` where the identity in force puts it.
    pub fn signed(&self, body: &str, signature: &str) -> String {
        let active = self.active();
        let position = active.map(|identity| identity.signature_position).unwrap_or_default();
        let style = SignatureStyle {
            undelimited: active.is_some_and(|identity| identity.signature_no_separator),
            replaces: self.replaced_signature.as_deref(),
        };
        placed_signature(body, signature, position, &self.reply.quote_at, style)
    }

    /// The identity the From field sends as, if it names one: what a sent
    /// message records as the one last sent as.
    pub fn sending_identity(&self) -> Option<&Identity> {
        self.identity_from_field()
    }

    /// The identity the From field names, matched on the address alone —
    /// a reader who retyped the display name is still sending as
    /// themselves.
    pub(super) fn identity_from_field(&self) -> Option<&Identity> {
        let written = Mailbox::parse(self.from.text());
        self.identities.iter().find(|identity| {
            identity.from.address.0.eq_ignore_ascii_case(&written.address.0)
        })
    }

    /// The identity whose settings the form is carrying, if any.
    #[cfg(test)]
    pub fn active_identity(&self) -> Option<&str> {
        self.active_identity.as_deref()
    }

    /// Makes the identity the From field names the one in force. Called
    /// after every edit of that field, so typing an address by hand
    /// settles it exactly as taking the suggestion does; a field naming
    /// the identity already in force, or naming none, changes nothing.
    pub(super) fn sync_identity(&mut self) {
        let Some(identity) = self.identity_from_field() else { return };
        if self.active_identity.as_deref() == Some(identity.name.as_str()) {
            return;
        }
        let identity = identity.clone();
        let previous = self
            .active_identity
            .as_deref()
            .and_then(|name| self.identities.iter().find(|i| i.name == name))
            .cloned();
        let was = |identity: &Option<Identity>| match identity {
            Some(identity) => identity_headers(identity),
            None => [String::new(), String::new(), String::new()],
        };
        let (was, now) = (was(&previous), identity_headers(&identity));
        for (header, custom, was, now) in [
            (IDENTITY_REPLY_TO, false, &was[0], &now[0]),
            (IDENTITY_BCC, false, &was[1], &now[1]),
            (IDENTITY_ORGANIZATION, true, &was[2], &now[2]),
        ] {
            self.set_identity_header(header, custom, was, now);
        }
        if let Some(format) = preferred_format(identity.prefer_compose) {
            self.format = format;
        }
        // With no signature still waiting, the body carries the previous
        // identity's; one written without the delimiter is found by its text.
        if self.pending_signature.is_none() {
            self.replaced_signature = previous
                .filter(|previous| previous.signature_no_separator)
                .and_then(|previous| previous.signature);
        }
        self.active_identity = Some(identity.name.clone());
        self.pending_signature = Some(identity.signature.clone().unwrap_or_default());
    }

    /// Writes what the identity says into the row named `header`. A row
    /// still holding what the last identity put there is the identity's
    /// to rewrite, and an empty `now` takes such a row away again; a row
    /// the writer has since edited is theirs and is left alone.
    pub(super) fn set_identity_header(&mut self, header: &str, custom: bool, was: &str, now: &str) {
        let at = self
            .extra
            .iter()
            .position(|row| row.name.text().trim().eq_ignore_ascii_case(header));
        match at {
            Some(index) => {
                let held = self.extra[index].value.text().trim().to_string();
                if held != was.trim() && !held.is_empty() {
                    return;
                }
                if now.is_empty() {
                    self.extra.remove(index);
                    self.focus_off_removed_header(index);
                } else {
                    self.extra[index].value = TextInput::new(now.to_string());
                }
            }
            None => {
                if !now.is_empty() {
                    self.extra.push(ExtraHeader {
                        name: TextInput::new(header.to_string()),
                        custom,
                        value: TextInput::new(now.to_string()),
                    });
                }
            }
        }
    }

    /// Keeps the focus on a row that still exists after one was taken
    /// away, and off the body's side of the form.
    pub(super) fn focus_off_removed_header(&mut self, removed: usize) {
        let moved = |index: usize| match index.cmp(&removed) {
            std::cmp::Ordering::Less => Some(index),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(index - 1),
        };
        self.focus = match self.focus {
            Focus::HeaderName(index) => match moved(index) {
                Some(index) => Focus::HeaderName(index),
                None => Focus::Subject,
            },
            Focus::HeaderValue(index) => match moved(index) {
                Some(index) => Focus::HeaderValue(index),
                None => Focus::Subject,
            },
            focus => focus,
        };
    }

    /// The signature the identity now in force brings, handed over once.
    /// The body belongs to the editor beside the form rather than to the
    /// form, so the window owning both is what puts it there.
    pub fn take_pending_signature(&mut self) -> Option<String> {
        self.pending_signature.take()
    }
}
