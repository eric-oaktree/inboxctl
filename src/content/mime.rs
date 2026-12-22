//! The message a composer hands to the transport: the form's fields as
//! RFC 5322 bytes, and the envelope the SMTP conversation needs.
//!
//! The form is the whole of the message. Its From, To and Subject rows and
//! every header row added to it become headers in the order the form reads
//! them; the body becomes the content, as `text/plain` alone or — where it
//! reads as Markdown, which is what the composer's preview shows — as a
//! `multipart/alternative` carrying the source and the HTML rendered from
//! it, so a reader with either kind of client sees what was written.
//!
//! Everything goes out UTF-8 and base64-encoded: an accented name, an
//! em dash or a line longer than SMTP's limit is then not something the
//! writer has to think about.

use serde::{Deserialize, Serialize};

use crate::content::email::Mailbox;
use crate::content::markdown;

/// What a body that reads as Markdown goes out as. HTML sends the source
/// beside the page it renders to; Text sends the source alone, Markdown
/// marks and all. A body that does not read as Markdown is text either
/// way, so the choice only shows while the composer detects Markdown.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Html,
    Text,
}

impl Format {
    /// The other one.
    pub fn flipped(self) -> Format {
        match self {
            Format::Html => Format::Text,
            Format::Text => Format::Html,
        }
    }
}

/// The header rows whose value is a list of addresses the message goes to.
/// Reply-To is a list of addresses too, but it says where answers should
/// come back to rather than who this message is for, so it is not one.
const RECIPIENT_HEADERS: [&str; 3] = ["To", "Cc", "Bcc"];

/// Blind copies are recipients of the envelope and of nothing else: the
/// header would tell every other recipient who was copied in secret.
const BCC: &str = "Bcc";

/// What a file whose name says nothing about its contents goes out as.
const DEFAULT_TYPE: &str = "application/octet-stream";

/// The types a file name is recognized as, by the extension it ends in.
/// Short on purpose: what the composer attaches is what people attach,
/// and everything else travels as bytes under [`DEFAULT_TYPE`], which is
/// what a receiving client falls back to reading the name for anyway.
const TYPES_BY_EXTENSION: [(&str, &str); 21] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("tiff", "image/tiff"),
    ("tif", "image/tiff"),
    ("heic", "image/heic"),
    ("svg", "image/svg+xml"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("csv", "text/csv"),
    ("html", "text/html"),
    ("json", "application/json"),
    ("zip", "application/zip"),
    ("gz", "application/gzip"),
    ("doc", "application/msword"),
    ("xls", "application/vnd.ms-excel"),
    ("ppt", "application/vnd.ms-powerpoint"),
    ("ics", "text/calendar"),
];

/// The type a file of this name goes out as.
pub fn type_of_name(file_name: &str) -> String {
    let extension = file_name.rsplit_once('.').map(|(_, tail)| tail.to_ascii_lowercase());
    let Some(extension) = extension else { return DEFAULT_TYPE.to_string() };
    TYPES_BY_EXTENSION
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, mime_type)| (*mime_type).to_string())
        .unwrap_or_else(|| DEFAULT_TYPE.to_string())
}

/// A file the message carries, with the bytes as they go over the wire.
///
/// An `inline` file is one the body itself names — a picture pasted into
/// the composer — so it travels beside the body, under a Content-ID the
/// HTML form of the body points at, rather than as a file to be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub file_name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub inline: bool,
}

/// The header a saved draft carries to say its quoted original is plain
/// text. Nothing but inboxctl reads it, and only a draft has it: a message
/// on its way to somebody else says nothing about how it was written.
pub const QUOTE_HEADER: &str = "X-Inboxctl-Quote";

/// What the composer wrote, as the fields it wrote it in. Nothing here is
/// validated — [`Letter::envelope`] is where a message that cannot be
/// addressed is caught.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    /// The From row, as written.
    pub from: String,
    /// The To row, as written: a comma-separated list.
    pub to: String,
    pub subject: String,
    /// The header rows under Subject, name and value as the form holds
    /// them, in the order they were added.
    pub extra: Vec<(String, String)>,
    /// The threading headers of the message being answered, if any.
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub body: String,
    /// What the quoted original in the body is made of: a quote of an HTML
    /// message renders, a quote of a plain-text one is characters.
    pub quote: markdown::Quote,
    /// What the body goes out as where it reads as Markdown.
    pub format: Format,
    /// The files the message goes out carrying, in the order the composer
    /// lists them.
    pub attachments: Vec<Attachment>,
}

/// Who the message is from and who it goes to, as the SMTP conversation
/// says it: bare addresses, with no display names and no header of their
/// own. The Bcc rows are here and nowhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub sender: String,
    pub recipients: Vec<String>,
}

impl Letter {
    /// The addresses the conversation names, or why the message cannot be
    /// sent: it needs somebody to come from and somebody to go to.
    pub fn envelope(&self) -> Result<Envelope, String> {
        let sender = address_of(&self.from)
            .ok_or_else(|| "Enter a valid email address in From".to_string())?;
        let mut recipients: Vec<String> = Vec::new();
        for row in self.recipient_rows() {
            for address in addresses_in(row) {
                // An address named on two rows is one recipient: the
                // envelope would otherwise deliver the message twice.
                if !recipients.contains(&address) {
                    recipients.push(address);
                }
            }
        }
        if recipients.is_empty() {
            return Err("Enter at least one recipient".to_string());
        }
        Ok(Envelope { sender, recipients })
    }

    /// Every recipient the message names, as the display name it was
    /// written under and the bare address, with an address named twice
    /// listed once. What the address book is credited with when the
    /// message goes out.
    pub fn recipient_mailboxes(&self) -> Vec<(Option<String>, String)> {
        let mut named: Vec<(Option<String>, String)> = Vec::new();
        for row in self.recipient_rows() {
            for mailbox in mailboxes(row) {
                let address = mailbox.address.0;
                if address.is_empty()
                    || named.iter().any(|(_, seen)| seen == &address)
                {
                    continue;
                }
                named.push((mailbox.name, address));
            }
        }
        named
    }

    /// The From address alone — which account sends this message.
    pub fn sender_address(&self) -> Option<String> {
        address_of(&self.from)
    }

    /// The values of the rows naming recipients: To, and every Cc or Bcc
    /// row added under it.
    fn recipient_rows(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.to.as_str()).chain(
            self.extra
                .iter()
                .filter(|(name, _)| is_recipient_header(name))
                .map(|(_, value)| value.as_str()),
        )
    }

    /// The message as it goes over the wire, dated now and carrying a
    /// Message-ID minted for it.
    pub fn render(&self) -> Vec<u8> {
        self.rendered(false)
    }

    /// The message as it is kept in the drafts folder, carrying the one
    /// thing the message itself cannot say: what its quoted original is
    /// made of. Reopening the draft reads it back, so a reply to a
    /// plain-text message that was saved and taken up again still holds
    /// its quote as characters.
    pub fn render_draft(&self) -> Vec<u8> {
        self.rendered(true)
    }

    /// [`render_draft`] under a Message-ID the caller keeps, written
    /// without its angle brackets. The MCP server names a draft by it, so
    /// every save of the draft carries the same one.
    ///
    /// [`render_draft`]: Letter::render_draft
    pub fn render_draft_as(&self, message_id: &str) -> Vec<u8> {
        self.render_as(
            &now_rfc2822(),
            &format!("<{message_id}>"),
            &format!("----=_inboxctl_{}", unique_stamp()),
            true,
        )
    }

    fn rendered(&self, draft: bool) -> Vec<u8> {
        let stamp = unique_stamp();
        let domain = self
            .sender_address()
            .and_then(|address| address.rsplit_once('@').map(|(_, host)| host.to_string()))
            .unwrap_or_else(|| "localhost".to_string());
        self.render_as(
            &now_rfc2822(),
            &format!("<{stamp}@{domain}>"),
            &format!("----=_inboxctl_{stamp}"),
            draft,
        )
    }

    /// [`render`] with the three values that would otherwise differ from
    /// one call to the next handed in, so a test can read the result.
    ///
    /// [`render`]: Letter::render
    fn render_as(&self, date: &str, message_id: &str, boundary: &str, draft: bool) -> Vec<u8> {
        let mut out = String::new();
        let mut header = |name: &str, value: &str| {
            out.push_str(&format!("{name}: {value}\r\n"));
        };
        header("Date", date);
        header("Message-ID", message_id);
        header("From", &address_header(&self.from));
        header("To", &address_header(&self.to));
        if !self.subject.trim().is_empty() {
            header("Subject", &encoded_words(self.subject.trim()));
        }
        for (name, value) in &self.extra {
            let name = name.trim();
            let value = value.trim();
            // A row still waiting for its name or its value is a row the
            // writer has not finished, not an empty header to send.
            if name.is_empty() || value.is_empty() || name.eq_ignore_ascii_case(BCC) {
                continue;
            }
            let written =
                if is_address_header(name) { address_header(value) } else { encoded_words(value) };
            header(name, &written);
        }
        if let Some(in_reply_to) = &self.in_reply_to {
            header("In-Reply-To", in_reply_to);
        }
        if let Some(references) = &self.references {
            header("References", references);
        }
        if draft && self.quote == markdown::Quote::Literal {
            header(QUOTE_HEADER, "literal");
        }
        header("User-Agent", "inboxctl");
        header("MIME-Version", "1.0");
        out.push_str(&self.content(boundary));
        out.into_bytes()
    }

    /// The Content-Type headers and the body under them.
    ///
    /// The body alone is what the message is when nothing is attached. A
    /// picture the body names wraps it in a `multipart/related`, so the
    /// body and the picture it points at arrive as one thing; attached
    /// files wrap whatever that came to in a `multipart/mixed`. The three
    /// boundaries are derived from the one the caller minted and so are
    /// as unrepeatable as it is.
    fn content(&self, boundary: &str) -> String {
        let (named, files): (Vec<&Attachment>, Vec<&Attachment>) =
            self.attachments.iter().partition(|file| file.inline);
        let mut part = self.body_part(boundary);
        if !named.is_empty() {
            let body_type = if self.body_is_markdown() {
                "multipart/alternative"
            } else {
                "text/plain"
            };
            part = multipart(
                &format!("rel-{boundary}"),
                &format!("related; type=\"{body_type}\""),
                &part,
                &named,
            );
        }
        if !files.is_empty() {
            part = multipart(&format!("mix-{boundary}"), "mixed", &part, &files);
        }
        part
    }

    /// True where the body goes out as HTML as well as text.
    fn body_is_markdown(&self) -> bool {
        self.renders(&self.body.replace("\r\n", "\n"))
    }

    /// Whether the body renders. The composer decides this from what has
    /// been written beside the quote; a letter has only the body it was
    /// handed, so a quote that is Markdown by definition renders and a
    /// literal one is held out of the question. A writer who chose Text
    /// sends the source alone whatever it reads as.
    fn renders(&self, body: &str) -> bool {
        self.format == Format::Html && markdown::looks_like_markdown(body, self.quote)
    }

    /// The body as its own part. Markdown goes out as both what was typed
    /// and what it renders to; anything else is the text alone.
    ///
    /// The `text/plain` side is the body as the composer holds it, always:
    /// what was typed is what is sent.
    fn body_part(&self, boundary: &str) -> String {
        let body = self.body.replace("\r\n", "\n");
        if !self.renders(&body) {
            return format!("{}\r\n{}", text_part_headers("text/plain"), encoded(&body));
        }
        format!(
            "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n\
             --{boundary}\r\n{}\r\n{}\
             --{boundary}\r\n{}\r\n{}\
             --{boundary}--\r\n",
            text_part_headers("text/plain"),
            encoded(&body),
            text_part_headers("text/html"),
            encoded(&self.html_body(&body)),
        )
    }

    /// The HTML the body renders to, with every picture and link it names
    /// by an attachment's file name pointed at that attachment's part. The
    /// composer writes a pasted picture into the body as `![name](name)`
    /// and a linked file as `[text](name)`, which read as what they are
    /// wherever the text is; the `cid:` is what makes them so in the
    /// message that goes out.
    fn html_body(&self, body: &str) -> String {
        let mut html = markdown::to_html(body, self.quote);
        for file in &self.attachments {
            let id = content_id(&file.file_name);
            for name in named_as(&file.file_name) {
                if file.inline {
                    html = html.replace(&format!("src=\"{name}\""), &format!("src=\"cid:{id}\""));
                }
                html = html.replace(&format!("href=\"{name}\""), &format!("href=\"cid:{id}\""));
            }
        }
        html
    }
}

/// The forms a file name takes in rendered HTML: as written, and as the
/// Markdown renderer percent-escapes it — one form where they agree.
pub fn named_as(file_name: &str) -> Vec<String> {
    let escaped = markdown::href(file_name);
    if escaped == file_name {
        vec![escaped]
    } else {
        vec![file_name.to_string(), escaped]
    }
}

/// `body` and the files after it under one boundary. `kind` is the
/// multipart subtype with whatever parameters follow it.
fn multipart(boundary: &str, kind: &str, body: &str, files: &[&Attachment]) -> String {
    let mut out = format!(
        "Content-Type: multipart/{kind}; boundary=\"{boundary}\"\r\n\r\n--{boundary}\r\n{body}"
    );
    for file in files {
        out.push_str(&format!("--{boundary}\r\n{}", file_part(file)));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

/// One file as a part: its bytes base64-encoded under the name and type
/// it was attached with. Every part carries a Content-ID, which is what
/// the HTML body points at where it names the file.
fn file_part(file: &Attachment) -> String {
    let name = encoded_words(&quotable(&file.file_name));
    let mime_type = quotable(&file.mime_type);
    let mut out = format!(
        "Content-Type: {mime_type}; name=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         Content-ID: <{}>\r\n",
        content_id(&file.file_name)
    );
    let disposition = if file.inline { "inline" } else { "attachment" };
    out.push_str(&format!("Content-Disposition: {disposition}; filename=\"{name}\"\r\n\r\n"));
    out.push_str(&encoded_bytes(&file.bytes));
    out
}

/// The text as it can stand inside a quoted header parameter: the two
/// characters that would end it early, and the line breaks that would end
/// the header itself, taken out.
fn quotable(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n')).collect()
}

/// The Content-ID an inline file is addressed by, made of the file name
/// so the body can point at it by that name alone. Anything an addr-spec
/// would not carry becomes a hyphen.
fn content_id(file_name: &str) -> String {
    file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' })
        .collect()
}

fn text_part_headers(mime_type: &str) -> String {
    format!(
        "Content-Type: {mime_type}; charset=utf-8\r\n\
         Content-Transfer-Encoding: base64\r\n"
    )
}

/// Base64 in the 76-character lines the transfer encoding is written in.
fn encoded(text: &str) -> String {
    encoded_bytes(text.as_bytes())
}

fn encoded_bytes(bytes: &[u8]) -> String {
    let encoded = base64(bytes);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    let bytes = encoded.as_bytes();
    for line in bytes.chunks(76) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push_str("\r\n");
    }
    if bytes.is_empty() {
        out.push_str("\r\n");
    }
    out
}

fn is_recipient_header(name: &str) -> bool {
    RECIPIENT_HEADERS.iter().any(|header| header.eq_ignore_ascii_case(name.trim()))
}

/// True for the headers written as a list of mailboxes, which are folded
/// and encoded a display name at a time rather than whole.
fn is_address_header(name: &str) -> bool {
    is_recipient_header(name) || name.trim().eq_ignore_ascii_case("Reply-To")
}

/// A list of mailboxes as a header carries it: the addresses untouched,
/// each display name encoded where it is not plain ASCII.
fn address_header(list: &str) -> String {
    mailboxes(list)
        .into_iter()
        .map(|mailbox| match &mailbox.name {
            Some(name) => format!("{} <{}>", encoded_words(name), mailbox.address.0),
            None => mailbox.address.0.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The mailboxes a comma-separated field names, with the empty entries a
/// trailing comma leaves behind dropped.
fn mailboxes(list: &str) -> Vec<Mailbox> {
    list.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(Mailbox::parse)
        .collect()
}

/// The bare addresses of a comma-separated field.
fn addresses_in(list: &str) -> Vec<String> {
    mailboxes(list)
        .into_iter()
        .map(|mailbox| mailbox.address.0)
        .filter(|address| !address.is_empty())
        .collect()
}

/// The one address a field naming a single mailbox carries.
fn address_of(field: &str) -> Option<String> {
    addresses_in(field).into_iter().next()
}

/// Header text a header can carry: plain ASCII as it stands, anything else
/// as the RFC 2047 encoded words that survive a 7-bit hop. The words are
/// kept short enough that the header line stays inside the 78 characters
/// RFC 5322 asks for, which is why a long run of accented text becomes
/// several of them.
fn encoded_words(text: &str) -> String {
    if text.is_ascii() && !text.contains(['\r', '\n']) && !text.contains("=?") {
        return text.to_string();
    }
    // 45 bytes encode to 60 base64 characters, which leaves room for the
    // `=?UTF-8?B?` and `?=` around them inside a 75-character word.
    let mut words: Vec<String> = Vec::new();
    let mut chunk = String::new();
    for c in text.chars() {
        if chunk.len() + c.len_utf8() > 45 {
            words.push(format!("=?UTF-8?B?{}?=", base64(chunk.as_bytes())));
            chunk.clear();
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        words.push(format!("=?UTF-8?B?{}?=", base64(chunk.as_bytes())));
    }
    // A fold puts the continuing words on their own line; the space after
    // the fold is what joins them back together, and between two encoded
    // words it is not part of the text.
    words.join("\r\n ")
}

/// The current time as a Date header writes it.
/// The bytes of a saved draft as they go over the wire: dated `date`, and
/// without the header only a draft carries. The rest is what was saved,
/// byte for byte.
pub fn outgoing(draft: &[u8], date: &str) -> Vec<u8> {
    let head = draft.windows(4).position(|end| end == b"\r\n\r\n").map_or(draft.len(), |at| at + 2);
    let mut out = Vec::with_capacity(draft.len());
    // A folded header runs on over the lines that open with white space.
    let mut dropping = false;
    for line in draft[..head].split_inclusive(|&byte| byte == b'\n') {
        if !matches!(line.first(), Some(b' ' | b'\t')) {
            let name = line.split(|&byte| byte == b':').next().unwrap_or_default();
            let dated = name.eq_ignore_ascii_case(b"Date");
            dropping = dated || name.eq_ignore_ascii_case(QUOTE_HEADER.as_bytes());
            if dated {
                out.extend_from_slice(format!("Date: {date}\r\n").as_bytes());
            }
        }
        if !dropping {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(&draft[head..]);
    out
}

pub(crate) fn now_rfc2822() -> String {
    chrono::Local::now().to_rfc2822()
}

/// Something no other message this installation sends will repeat: the
/// clock to the nanosecond, and the process it was read in.
fn unique_stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    format!("{now:x}.{:x}", std::process::id())
}

/// Standard base64; hand-rolled because only `cid:` rewriting and HTTP Basic
/// credentials need it.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize] as char);
        out.push(ALPHABET[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Standard base64 read back; whitespace is skipped and the padding may be
/// left off. `None` when a character is outside the alphabet.
pub(crate) fn unbase64(text: &str) -> Option<Vec<u8>> {
    let value = |byte: u8| -> Option<u32> {
        Some(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let digits: Vec<u8> = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
    let digits = digits.strip_suffix(b"==").or_else(|| digits.strip_suffix(b"=")).unwrap_or(&digits);
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    let (mut held, mut bits) = (0u32, 0u32);
    for &byte in digits {
        held = held << 6 | value(byte)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_reads_back_what_it_wrote() {
        let mut seed = 0x9e37_79b9_u32;
        for length in 0..200 {
            let bytes: Vec<u8> = (0..length)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed as u8
                })
                .collect();
            let written = base64(&bytes);
            assert_eq!(unbase64(&written).as_deref(), Some(bytes.as_slice()), "{length}");
            assert_eq!(unbase64(written.trim_end_matches('=')).as_deref(), Some(bytes.as_slice()), "{length}");
        }
        assert_eq!(unbase64("aGVs\r\nbG8=").as_deref(), Some(&b"hello"[..]));
        assert!(unbase64("aGVs*").is_none());
    }

    /// A letter with everything but the rows a test adds itself.
    fn letter() -> Letter {
        Letter {
            from: "Jane Doe <jane@example.com>".to_string(),
            to: "ada@example.com".to_string(),
            subject: "Lunch".to_string(),
            extra: Vec::new(),
            in_reply_to: None,
            references: None,
            body: "One o'clock?".to_string(),
            quote: markdown::Quote::Markdown,
            format: Format::Html,
            attachments: Vec::new(),
        }
    }

    fn attached(file_name: &str, inline: bool) -> Attachment {
        Attachment {
            file_name: file_name.to_string(),
            mime_type: type_of_name(file_name),
            bytes: b"PNG".to_vec(),
            inline,
        }
    }

    fn rendered(letter: &Letter) -> String {
        String::from_utf8(letter.render_as("Tue, 1 Sep 2026 12:00:00 +0200", "<id@x>", "B", false))
            .expect("the message is UTF-8")
    }

    /// The body of a base64 part, decoded back.
    fn decoded(part: &str) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = Vec::new();
        for c in part.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
            let at = ALPHABET.iter().position(|a| *a == c).expect("base64 character");
            bits.push(at as u8);
        }
        let mut out = Vec::new();
        for quad in bits.chunks(4) {
            let mut n = 0u32;
            for (index, six) in quad.iter().enumerate() {
                n |= u32::from(*six) << (18 - 6 * index);
            }
            let bytes = quad.len() * 6 / 8;
            for index in 0..bytes {
                out.push((n >> (16 - 8 * index)) as u8);
            }
        }
        String::from_utf8(out).expect("the part is UTF-8")
    }

    #[test]
    fn the_envelope_collects_every_recipient_row_and_leaves_reply_to_out() {
        let mut letter = letter();
        letter.to = "ada@example.com, Bob <bob@shop.example>".to_string();
        letter.extra = vec![
            ("Cc".to_string(), "cc@example.com".to_string()),
            ("Bcc".to_string(), "archive@example.com".to_string()),
            ("Reply-To".to_string(), "team@example.com".to_string()),
            ("Organization".to_string(), "Acme".to_string()),
        ];
        let envelope = letter.envelope().expect("the letter is addressed");
        assert_eq!(envelope.sender, "jane@example.com");
        assert_eq!(
            envelope.recipients,
            ["ada@example.com", "bob@shop.example", "cc@example.com", "archive@example.com"]
        );
    }

    #[test]
    fn the_recipients_carry_the_names_they_were_written_under() {
        let mut letter = letter();
        letter.to = "ada@example.com, Bob <bob@shop.example>".to_string();
        letter.extra = vec![
            ("Cc".to_string(), "Bob Again <bob@shop.example>".to_string()),
            ("Reply-To".to_string(), "team@example.com".to_string()),
        ];
        assert_eq!(
            letter.recipient_mailboxes(),
            [
                (None, "ada@example.com".to_string()),
                (Some("Bob".to_string()), "bob@shop.example".to_string()),
            ]
        );
    }

    #[test]
    fn an_address_named_twice_is_one_recipient() {
        let mut letter = letter();
        letter.to = "ada@example.com, ada@example.com".to_string();
        letter.extra = vec![("Cc".to_string(), "ada@example.com".to_string())];
        assert_eq!(letter.envelope().unwrap().recipients, ["ada@example.com"]);
    }

    #[test]
    fn a_letter_with_nobody_to_send_to_or_from_says_so() {
        let mut letter = letter();
        letter.to = "  ,  ".to_string();
        assert_eq!(letter.envelope(), Err("Enter at least one recipient".to_string()));
        let mut letter = self::letter();
        letter.from = String::new();
        assert_eq!(letter.envelope(), Err("Enter a valid email address in From".to_string()));
    }

    #[test]
    fn a_blind_copy_is_an_envelope_recipient_and_not_a_header() {
        let mut letter = letter();
        letter.extra = vec![("Bcc".to_string(), "archive@example.com".to_string())];
        assert!(letter.envelope().unwrap().recipients.contains(&"archive@example.com".to_string()));
        assert!(!rendered(&letter).contains("archive@example.com"));
    }

    #[test]
    fn plain_prose_goes_out_as_one_text_part() {
        let message = rendered(&letter());
        assert!(message.contains("From: Jane Doe <jane@example.com>\r\n"));
        assert!(message.contains("To: ada@example.com\r\n"));
        assert!(message.contains("Subject: Lunch\r\n"));
        assert!(message.contains("Date: Tue, 1 Sep 2026 12:00:00 +0200\r\n"));
        assert!(message.contains("Message-ID: <id@x>\r\n"));
        assert!(message.contains("Content-Type: text/plain; charset=utf-8\r\n"));
        assert!(!message.contains("multipart"));
        let body = message.split("\r\n\r\n").nth(1).expect("a body under the headers");
        assert_eq!(decoded(body), "One o'clock?");
    }

    #[test]
    fn a_markdown_body_carries_the_source_and_the_html_it_renders_to() {
        let mut letter = letter();
        letter.body = "Ready when you are.\n\n- soup\n- bread\n".to_string();
        let message = rendered(&letter);
        assert!(message.contains("Content-Type: multipart/alternative; boundary=\"B\"\r\n"));
        let parts: Vec<&str> = message.split("--B").collect();
        assert!(parts[1].contains("Content-Type: text/plain; charset=utf-8"));
        assert!(parts[2].contains("Content-Type: text/html; charset=utf-8"));
        let plain = parts[1].split("\r\n\r\n").nth(1).unwrap();
        assert!(decoded(plain).contains("- soup"));
        let html = parts[2].split("\r\n\r\n").nth(1).unwrap();
        assert!(decoded(html).contains("<li>soup</li>"));
        assert!(message.ends_with("--B--\r\n"));
    }

#[test]
fn a_markdown_body_the_writer_wants_as_text_goes_out_as_text_alone() {
    let mut letter = letter();
    letter.format = Format::Text;
    letter.body = "Ready when you are.\n\n- soup\n- bread\n".to_string();
    let message = rendered(&letter);
    assert!(message.contains("Content-Type: text/plain; charset=utf-8"));
    assert!(!message.contains("multipart/alternative"));
    assert!(!message.contains("text/html"));
    let plain = decoded(message.split("\r\n\r\n").nth(1).unwrap());
    assert_eq!(plain, letter.body);
}

#[test]
fn a_text_body_with_a_named_picture_is_related_around_text_alone() {
    let mut letter = letter();
    letter.format = Format::Text;
    letter.body = "See ![shot.png](shot.png)\n".to_string();
    letter.attachments = vec![attached("shot.png", true)];
    let message = rendered(&letter);
    assert!(message.contains("related; type=\"text/plain\""), "{message}");
    assert!(!message.contains("text/html"));
}

    #[test]
    fn a_literal_quote_alone_is_sent_as_the_text_it_is() {
        let mut letter = letter();
        letter.quote = markdown::Quote::Literal;
        letter.body = "Looks green.\n\nOn Thursday, CI wrote:\n\n>   * Lint succeeded\n".to_string();
        let message = rendered(&letter);
        assert!(message.contains("Content-Type: text/plain; charset=utf-8"));
        assert!(!message.contains("multipart/alternative"));
        let plain = decoded(message.split("\r\n\r\n").nth(1).unwrap());
        assert_eq!(plain, letter.body);
    }

    #[test]
    fn a_literal_quote_stays_literal_when_the_writer_does_write_markdown() {
        let mut letter = letter();
        letter.quote = markdown::Quote::Literal;
        letter.body = "Two things:\n\n- merge it\n- tag it\n\n>   * Lint succeeded\n".to_string();
        let message = rendered(&letter);
        let parts: Vec<&str> = message.split("--B").collect();
        let plain = decoded(parts[1].split("\r\n\r\n").nth(1).unwrap());
        let html = decoded(parts[2].split("\r\n\r\n").nth(1).unwrap());
        // The writer's list renders; the quoted line is characters, and
        // the text part is the body exactly as it was written.
        assert!(html.contains("<li>merge it</li>"));
        assert!(!html.contains("<li>Lint succeeded</li>"));
        assert!(html.contains("* Lint succeeded"), "{html}");
        assert_eq!(plain, letter.body);
    }

    #[test]
    fn the_body_goes_over_the_wire_with_no_backslash_the_writer_did_not_type() {
        let mut letter = letter();
        letter.quote = markdown::Quote::Literal;
        letter.body = ">   * Lint succeeded\n> mail <ci@example.test> about it\n".to_string();
        let message = rendered(&letter);
        assert!(!decoded(message.split("\r\n\r\n").nth(1).unwrap()).contains('\\'));
    }

    #[test]
    fn a_saved_draft_says_what_its_quote_is_made_of() {
        let mut letter = letter();
        letter.quote = markdown::Quote::Literal;
        let draft = String::from_utf8(letter.render_draft()).expect("the draft is UTF-8");
        assert!(draft.contains(&format!("{QUOTE_HEADER}: literal\r\n")));
        // A quote that is Markdown says nothing, and neither does a
        // message on its way to somebody else.
        letter.quote = markdown::Quote::Markdown;
        let plain_draft = String::from_utf8(letter.render_draft()).expect("the draft is UTF-8");
        assert!(!plain_draft.contains(QUOTE_HEADER));
        letter.quote = markdown::Quote::Literal;
        assert!(!rendered(&letter).contains(QUOTE_HEADER));
    }

    #[test]
    fn an_outgoing_draft_takes_the_date_and_loses_the_quote_header_and_nothing_else() {
        let letter = Letter { quote: markdown::Quote::Literal, body: "Date: in the body\n".into(), ..letter() };
        let saved = |date: &str, draft| letter.render_as(date, "<id@example.test>", "b", draft);
        assert_eq!(outgoing(&saved("then", true), "now"), saved("now", false));
    }

    #[test]
    fn an_unfinished_header_row_is_not_sent_as_an_empty_one() {
        let mut letter = letter();
        letter.extra = vec![
            (String::new(), "nothing names this".to_string()),
            ("X-Empty".to_string(), "   ".to_string()),
            ("Organization".to_string(), "Acme Corp".to_string()),
        ];
        let message = rendered(&letter);
        assert!(!message.contains("X-Empty"));
        assert!(!message.contains("nothing names this"));
        assert!(message.contains("Organization: Acme Corp\r\n"));
    }

    #[test]
    fn a_display_name_outside_ascii_is_encoded_and_its_address_is_not() {
        let mut letter = letter();
        letter.to = "Zoë Płatek <zoe@example.com>, plain@example.com".to_string();
        let message = rendered(&letter);
        let to = message
            .lines()
            .find(|line| line.starts_with("To: "))
            .expect("a To header");
        assert!(to.contains("=?UTF-8?B?"));
        assert!(to.contains("<zoe@example.com>"));
        assert!(to.contains("plain@example.com"));
    }

    #[test]
    fn a_long_accented_subject_folds_into_several_words() {
        let mut letter = letter();
        letter.subject = "zażółć gęślą jaźń ".repeat(6).trim_end().to_string();
        let message = rendered(&letter);
        let subject: Vec<&str> = message
            .split("Subject: ")
            .nth(1)
            .expect("a Subject header")
            .split("\r\nUser-Agent:")
            .next()
            .expect("the header after Subject")
            .split("\r\n ")
            .collect();
        assert!(subject.len() > 1, "one word carried the whole subject");
        for word in &subject {
            assert!(word.starts_with("=?UTF-8?B?") && word.ends_with("?="));
            assert!(word.len() <= 75, "an encoded word is longer than a header line allows");
        }
    }

    #[test]
    fn the_threading_headers_go_out_when_the_message_answers_one() {
        let mut letter = letter();
        letter.in_reply_to = Some("<a@x>".to_string());
        letter.references = Some("<root@x> <a@x>".to_string());
        let message = rendered(&letter);
        assert!(message.contains("In-Reply-To: <a@x>\r\n"));
        assert!(message.contains("References: <root@x> <a@x>\r\n"));
    }

    #[test]
    fn a_long_body_is_broken_into_lines_smtp_accepts() {
        let mut letter = letter();
        letter.body = "x".repeat(5_000);
        let message = rendered(&letter);
        for line in message.split("\r\n") {
            assert!(line.len() <= 998, "a line is longer than RFC 5321 allows");
        }
    }

    #[test]
    fn an_attached_file_wraps_the_body_in_a_mixed_part() {
        let mut letter = letter();
        letter.attachments = vec![attached("invoice.pdf", false)];
        let message = rendered(&letter);
        assert!(message.contains("Content-Type: multipart/mixed; boundary=\"mix-B\"\r\n"));
        assert!(message.contains("Content-Type: application/pdf; name=\"invoice.pdf\"\r\n"));
        assert!(
            message.contains("Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n")
        );
        // The body is still the first part, and still the text it was.
        let parts: Vec<&str> = message.split("--mix-B").collect();
        assert!(parts[1].contains("Content-Type: text/plain; charset=utf-8"));
        assert_eq!(
            decoded(parts[2].split_once("\r\n\r\n").expect("the file's bytes").1),
            "PNG"
        );
        assert!(message.ends_with("--mix-B--\r\n"));
    }

    #[test]
    fn a_pasted_picture_travels_beside_the_body_it_is_named_in() {
        let mut letter = letter();
        letter.body = "Here it is:\n\n![shot.png](shot.png)".to_string();
        letter.attachments = vec![attached("shot.png", true)];
        let message = rendered(&letter);
        // A picture the body names is related to it, not mixed after it.
        assert!(message.contains(
            "Content-Type: multipart/related; type=\"multipart/alternative\"; \
             boundary=\"rel-B\"\r\n"
        ));
        assert!(!message.contains("multipart/mixed"));
        assert!(message.contains("Content-ID: <shot.png>\r\n"));
        assert!(message.contains("Content-Disposition: inline; filename=\"shot.png\"\r\n"));
        // The HTML points at the part; the text keeps the Markdown, which
        // is what the writer sees in the composer.
        let alternative = message
            .split_once("boundary=\"B\"\r\n\r\n")
            .expect("the alternative part")
            .1
            .split_once("--B--\r\n")
            .expect("the alternative part ends")
            .0;
        let parts: Vec<&str> = alternative.split("--B\r\n").collect();
        let plain = parts[1].split_once("\r\n\r\n").expect("the text part").1;
        let html = parts[2].split_once("\r\n\r\n").expect("the html part").1;
        assert!(decoded(plain).contains("![shot.png](shot.png)"));
        assert!(decoded(html).contains("src=\"cid:shot.png\""));
    }

    #[test]
    fn a_file_the_body_links_to_is_pointed_at_from_the_html() {
        let mut letter = letter();
        letter.body = "Read [the notes](notes.md) and [this](https://a.b/c).".to_string();
        letter.attachments = vec![attached("notes.md", false)];
        let message = rendered(&letter);
        assert!(message.contains("Content-ID: <notes.md>\r\n"));
        assert!(message.contains("Content-Disposition: attachment; filename=\"notes.md\"\r\n"));
        let html = message
            .split_once("Content-Type: text/html")
            .expect("the html part")
            .1
            .split_once("\r\n\r\n")
            .expect("the html body")
            .1
            .split_once("\r\n--")
            .expect("the html body ends")
            .0;
        let html = decoded(html);
        assert!(html.contains("href=\"cid:notes.md\""), "{html}");
        assert!(html.contains("href=\"https://a.b/c\""), "{html}");
    }

    #[test]
    fn a_file_named_with_a_space_is_still_pointed_at_from_the_html() {
        let mut letter = letter();
        letter.body = "![a](<Screen Shot.png>) and [b](<notes (2).md>)".to_string();
        letter.attachments = vec![attached("Screen Shot.png", true), attached("notes (2).md", false)];
        let message = rendered(&letter);
        let html = message
            .split_once("Content-Type: text/html")
            .expect("the html part")
            .1
            .split_once("\r\n\r\n")
            .expect("the html body")
            .1
            .split_once("\r\n--")
            .expect("the html body ends")
            .0;
        let html = decoded(html);
        assert!(html.contains(&format!("src=\"cid:{}\"", content_id("Screen Shot.png"))), "{html}");
        assert!(html.contains(&format!("href=\"cid:{}\"", content_id("notes (2).md"))), "{html}");
    }

    #[test]
    fn a_picture_and_a_file_together_nest_related_inside_mixed() {
        let mut letter = letter();
        letter.body = "![shot.png](shot.png)".to_string();
        letter.attachments = vec![attached("shot.png", true), attached("invoice.pdf", false)];
        let message = rendered(&letter);
        let mixed = message.find("multipart/mixed").expect("a mixed part");
        let related = message.find("multipart/related").expect("a related part");
        assert!(mixed < related, "the file is attached to the body and its picture together");
        assert!(message.ends_with("--mix-B--\r\n"));
    }

    #[test]
    fn a_file_name_is_recognized_by_what_it_ends_in() {
        assert_eq!(type_of_name("shot.PNG"), "image/png");
        assert_eq!(type_of_name("notes.md"), "text/markdown");
        assert_eq!(type_of_name("archive"), "application/octet-stream");
        assert_eq!(type_of_name("thing.unknown"), "application/octet-stream");
    }

    #[test]
    fn a_file_name_outside_ascii_is_encoded_and_a_quote_in_one_is_dropped() {
        let mut letter = letter();
        letter.attachments = vec![Attachment {
            file_name: "réunion\".pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            bytes: b"x".to_vec(),
            inline: false,
        }];
        let message = rendered(&letter);
        let name = message
            .split_once("filename=\"")
            .expect("a filename parameter")
            .1
            .split_once('"')
            .expect("the parameter ends")
            .0;
        assert!(name.starts_with("=?UTF-8?B?"), "the name went out raw: {name}");
    }
}
