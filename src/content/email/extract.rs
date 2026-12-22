//! What a reader sees of a raw message: its bodies, inline pictures and attachments.

/// `raw` parsed as an RFC 5322 message, repaired where `mailparse` refuses it.
///
/// `mailparse` rejects a header line that opens with a CR no LF follows.
/// Mailers that convert line endings twice write `\r\r\n`, and the blank line
/// closing the headers becomes exactly that. Such a message is parsed again
/// from a copy in `repaired` with every lone CR dropped; `raw` itself is
/// left as the server sent it.
pub fn parse_mail<'a>(
    raw: &'a [u8],
    repaired: &'a mut Vec<u8>,
) -> Result<mailparse::ParsedMail<'a>, mailparse::MailParseError> {
    let error = match mailparse::parse_mail(raw) {
        Ok(mail) => return Ok(mail),
        Err(error) => error,
    };
    *repaired = without_lone_crs(raw);
    if repaired.len() == raw.len() {
        return Err(error);
    }
    let repaired: &'a Vec<u8> = repaired;
    mailparse::parse_mail(repaired)
}

/// `raw` without the CRs that no LF follows.
fn without_lone_crs(raw: &[u8]) -> Vec<u8> {
    raw.iter()
        .enumerate()
        .filter(|&(at, &byte)| byte != b'\r' || raw.get(at + 1) == Some(&b'\n'))
        .map(|(_, &byte)| byte)
        .collect()
}

/// The decoded `text/plain` and `text/html` alternatives of a raw RFC 5322
/// message. `cid:` references in HTML are rewritten to `data:` URIs from the
/// message's own inline parts, so embedded images render without network access.
/// A link (`href`) to a part keeps its `cid:`: a click on it saves the
/// part, and the address is what names the part to save.
pub fn extract_bodies(raw: &[u8]) -> (Option<String>, Option<String>) {
    let mut repaired = Vec::new();
    let Ok(mail) = parse_mail(raw, &mut repaired) else {
        return (None, None);
    };
    let mut plain = None;
    let mut html = None;
    let mut inline = Vec::new();
    collect_bodies(&mail, &mut plain, &mut html, &mut inline);
    if let Some(html) = &mut html {
        for (cid, mime_type, bytes) in &inline {
            let reference = format!("cid:{cid}");
            if html.contains(&reference) {
                let uri = crate::labels::accounts::data_base(mime_type, crate::content::mime::base64(bytes));
                *html = inline_references(html, &reference, &uri);
            }
        }
    }
    if html.is_some() {
        plain = plain.as_deref().map(trim_alternative);
    }
    (plain, html)
}

/// The text alternative of an HTML message, with the whitespace its
/// generator left behind removed: nothing at the ends of a line, no blank
/// lines before the first word or after the last. Indentation is part of
/// the layout in a hand-written plain message, so a message without an
/// HTML part is shown as sent.
pub(crate) fn trim_alternative(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().map(str::trim).collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    lines[first..].join("\n")
}

/// One attached file with its bytes, decoded from the raw message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentPayload {
    pub file_name: String,
    pub mime_type: String,
    pub content: Vec<u8>,
}

/// The attributes whose value the renderer fetches as a picture.
const IMAGE_SOURCES: [&str; 4] = ["src", "srcset", "background", "poster"];

/// The lowercased name of the attribute whose value `before` ends inside:
/// `<img width=3 src="` gives `src`.
fn attribute_named(before: &str) -> String {
    let before = before.trim_end_matches(['"', '\'']).trim_end();
    let Some(before) = before.strip_suffix('=') else {
        return String::new();
    };
    let before = before.trim_end();
    let start = before
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_'))
        .map_or(0, |at| at + 1);
    before[start..].to_ascii_lowercase()
}

/// `html` with every `reference` the renderer fetches as a picture replaced
/// by `uri`. An `<img src="cid:…">` is shown in place and wants the bytes.
/// An `<a href="cid:…">` is followed, and the address it keeps is what a
/// click looks the part up by. Any other attribute is text: Outlook writes
/// `alt="cid:image001.png@…"`, and the bytes there would be megabytes of
/// base64 quoted wherever the alt text is.
///
/// A reference in the text rather than in a tag is a picture the sender's
/// mailer wrote out by name — Outlook leaves `[cid:image001.png@…]` in the
/// body. Swapped for its address it would be megabytes of base64 shown as
/// text, so it becomes the picture instead, brackets and all.
pub(crate) fn inline_references(html: &str, reference: &str, uri: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut done = 0;
    while let Some(found) = html[done..].find(reference) {
        let at = done + found;
        let before = &html[..at];
        let mut end = at + reference.len();
        let in_tag = match (before.rfind('<'), before.rfind('>')) {
            (Some(open), Some(close)) => open > close,
            (open, _) => open.is_some(),
        };
        // A stylesheet's `url(cid:…)` is an address too, in a tag or not.
        let in_css = ["url(", "url(\"", "url('"]
            .iter()
            .any(|prefix| {
                let before = before.as_bytes();
                before.len() >= prefix.len()
                    && before[before.len() - prefix.len()..].eq_ignore_ascii_case(prefix.as_bytes())
            });
        if in_tag || in_css {
            out.push_str(&html[done..at]);
            let fetched = in_css || IMAGE_SOURCES.contains(&attribute_named(before).as_str());
            out.push_str(if fetched { uri } else { reference });
        } else {
            let bracketed = before.ends_with('[') && html[end..].starts_with(']');
            let start = if bracketed { at - 1 } else { at };
            if bracketed {
                end += 1;
            }
            out.push_str(&html[done..start]);
            out.push_str(&format!("<img src=\"{uri}\" alt=\"\">"));
        }
        done = end;
    }
    out.push_str(&html[done..]);
    out
}

/// The part of a raw RFC 5322 message that the Content-ID `cid` names,
/// bytes and all, whatever its disposition: a linked file and a pasted
/// picture are both reached this way. It is named the way an attachment
/// is, and by its Content-ID when the part carries no name.
pub fn extract_part(raw: &[u8], cid: &str) -> Option<AttachmentPayload> {
    let mut repaired = Vec::new();
    let mail = parse_mail(raw, &mut repaired).ok()?;
    let part = find_part(&mail, cid)?;
    let content = part.get_body_raw().ok()?;
    let file_name = attachment_file_name(part, &part.get_content_disposition())
        .unwrap_or_else(|| cid.to_string());
    Some(AttachmentPayload { file_name, mime_type: part.ctype.mimetype.clone(), content })
}

pub(crate) fn find_part<'a>(
    part: &'a mailparse::ParsedMail<'a>,
    cid: &str,
) -> Option<&'a mailparse::ParsedMail<'a>> {
    if part.subparts.is_empty() {
        return (content_id_of(part).as_deref() == Some(cid)).then_some(part);
    }
    part.subparts.iter().find_map(|sub| find_part(sub, cid))
}

/// The part's Content-ID without its angle brackets.
pub(crate) fn content_id_of(part: &mailparse::ParsedMail) -> Option<String> {
    part.headers
        .iter()
        .find(|h| h.get_key_ref().eq_ignore_ascii_case("content-id"))
        .map(|h| h.get_value().trim().trim_start_matches('<').trim_end_matches('>').to_string())
}

/// The named attached files of a raw RFC 5322 message, bytes and all, in the
/// order the MIME tree gives them — the same walk and the same order
/// `EmailStore::attachments_of` records the metadata in, so one index names
/// the same file in both. An unparseable message carries nothing.
pub fn extract_attachments(raw: &[u8]) -> Vec<AttachmentPayload> {
    let mut repaired = Vec::new();
    let Ok(mail) = parse_mail(raw, &mut repaired) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_attachments(&mail, &mut out);
    out
}

/// The name an attached part goes by. RFC 2183 puts it on the
/// `Content-Disposition` as `filename`, and that is where it is read from
/// first; a sender that writes the disposition bare leaves the name on the
/// `Content-Type` as `name`, which is where RFC 2045 had it and where a fair
/// number of mailers still write it.
pub(crate) fn attachment_file_name(
    part: &mailparse::ParsedMail,
    disposition: &mailparse::ParsedContentDisposition,
) -> Option<String> {
    disposition
        .params
        .get("filename")
        .or_else(|| part.ctype.params.get("name"))
        .filter(|name| !name.is_empty())
        .cloned()
}

/// Whether a part is a file the message carries, as opposed to body content.
/// `Content-Disposition: attachment` always is. Apple Mail marks a PDF put
/// in the flow of the text `inline`, and no body view shows one, so a named
/// inline leaf is a file too — unless it is text, which is body, or an image
/// with a Content-ID, which the HTML shows in place.
pub(crate) fn is_attached_file(
    part: &mailparse::ParsedMail,
    disposition: &mailparse::ParsedContentDisposition,
) -> bool {
    use mailparse::DispositionType;

    match disposition.disposition {
        DispositionType::Attachment => true,
        DispositionType::Inline => {
            let mime = part.ctype.mimetype.to_ascii_lowercase();
            part.subparts.is_empty()
                && !mime.starts_with("text/")
                && !mime.starts_with("multipart/")
                && !(mime.starts_with("image/") && content_id_of(part).is_some())
                && attachment_file_name(part, disposition).is_some()
        }
        _ => false,
    }
}

/// Walks the MIME tree for the parts [`is_attached_file`] accepts,
/// decoding each one's transfer encoding.
pub(crate) fn collect_attachments(part: &mailparse::ParsedMail, out: &mut Vec<AttachmentPayload>) {
    let disposition = part.get_content_disposition();
    if is_attached_file(part, &disposition) {
        if let (Some(file_name), Ok(content)) =
            (attachment_file_name(part, &disposition), part.get_body_raw())
        {
            out.push(AttachmentPayload {
                file_name,
                mime_type: part.ctype.mimetype.clone(),
                content,
            });
        }
        return;
    }
    for sub in &part.subparts {
        collect_attachments(sub, out);
    }
}

/// The decoded `text/html` part of a raw RFC 5322 message, if it has one.
pub fn extract_html(raw: &[u8]) -> Option<String> {
    extract_bodies(raw).1
}

/// Walks the MIME tree for the first plain and HTML leaves and every part with
/// a Content-ID (candidates for `cid:` image references).
pub(crate) fn collect_bodies(
    part: &mailparse::ParsedMail,
    plain: &mut Option<String>,
    html: &mut Option<String>,
    inline: &mut Vec<(String, String, Vec<u8>)>,
) {
    if part.subparts.is_empty() {
        if part.ctype.mimetype.eq_ignore_ascii_case("text/plain") {
            if plain.is_none() {
                *plain = part.get_body().ok();
            }
        } else if part.ctype.mimetype.eq_ignore_ascii_case("text/html") {
            if html.is_none() {
                *html = part.get_body().ok();
            }
        } else if let Some(cid) = content_id_of(part)
            && let Ok(bytes) = part.get_body_raw() {
                inline.push((cid, part.ctype.mimetype.clone(), bytes));
            }
        return;
    }
    for sub in &part.subparts {
        collect_bodies(sub, plain, html, inline);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_with_doubled_line_endings_shows_its_body() {
        let raw = b"From: a@example.com\r\r\nContent-Type: text/plain\r\r\n\r\r\nhello\r\r\n";
        assert!(mailparse::parse_mail(raw).is_err(), "mailparse alone refuses it");
        let (plain, _) = extract_bodies(raw);
        assert_eq!(plain.as_deref().map(str::trim_end), Some("hello"));
    }

    #[test]
    fn a_message_with_no_lone_cr_is_refused_as_mailparse_refuses_it() {
        let mut repaired = Vec::new();
        assert!(parse_mail(b" folded with nothing above\r\n\r\nbody\r\n", &mut repaired).is_err());
    }

    #[test]
    fn html_part_wins_and_cid_images_become_data_uris() {
        let raw = b"From: a@example.com\r\n\
            Subject: t\r\n\
            MIME-Version: 1.0\r\n\
            Content-Type: multipart/related; boundary=\"outer\"\r\n\r\n\
            --outer\r\n\
            Content-Type: multipart/alternative; boundary=\"inner\"\r\n\r\n\
            --inner\r\n\
            Content-Type: text/plain\r\n\r\n\
            plain body\r\n\
            --inner\r\n\
            Content-Type: text/html\r\n\r\n\
            <p>hi <img src=\"cid:logo@x\"></p>\r\n\
            --inner--\r\n\
            --outer\r\n\
            Content-Type: image/png\r\n\
            Content-ID: <logo@x>\r\n\
            Content-Transfer-Encoding: base64\r\n\r\n\
            iVBORw0K\r\n\
            --outer--\r\n";
        let (plain, html) = extract_bodies(raw);
        assert_eq!(plain.as_deref(), Some("plain body"));
        let html = html.expect("html part");
        assert!(html.contains("<p>hi"));
        assert!(html.contains("data:image/png;base64,iVBORw0K"));
        assert!(!html.contains("cid:"));
    }

    /// A message the composer wrote links a file by its part. The picture
    /// is drawn from its bytes; the link keeps the address a click saves
    /// the file by, and both are the same part when the link points at
    /// the picture.
    #[test]
    fn an_outlook_picture_takes_the_bytes_in_its_source_alone() {
        // Outlook names the part in `alt` as well as in `src`, across
        // quoted-printable soft breaks.
        let raw = b"Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
            --b\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n\
            <p>Hi<img width=3D378 height=3D359 id=3D\"_x0000_i1025\" =\r\n\
            src=3D\"cid:image001.png@01DD\" =\r\n\
            alt=3D\"cid:image001.png@01DD\">bye</p>\r\n\
            --b\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
            Content-ID: <image001.png@01DD>\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
        let (_, html) = extract_bodies(raw);
        let html = html.expect("html part");
        assert!(html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""), "{html}");
        assert!(html.contains("alt=\"cid:image001.png@01DD\""), "{html}");
        let quoted = crate::content::markdown::from_html(&html);
        assert!(!quoted.contains("base64") && !quoted.contains("cid:"), "{quoted:?}");
        assert!(quoted.contains("Hibye"), "{quoted:?}");
    }

    #[test]
    fn only_a_fetched_attribute_takes_the_bytes() {
        let uri = "data:image/png;base64,AAAA";
        for (tag, expected) in [
            ("<img src=cid:x>", format!("<img src={uri}>")),
            ("<td BACKGROUND = 'cid:x'>", format!("<td BACKGROUND = '{uri}'>")),
            ("<img title=\"cid:x\" alt='cid:x'>", "<img title=\"cid:x\" alt='cid:x'>".to_string()),
            ("<a href=\"cid:x\">", "<a href=\"cid:x\">".to_string()),
        ] {
            assert_eq!(inline_references(tag, "cid:x", uri), expected);
        }
    }

    #[test]
    fn a_part_named_in_the_text_is_shown_as_the_picture() {
        let uri = "data:image/png;base64,AAAA";
        let html = inline_references("<p>Logo: [cid:logo@x] end</p>", "cid:logo@x", uri);
        assert_eq!(html, format!("<p>Logo: <img src=\"{uri}\" alt=\"\"> end</p>"));
        let markdown = crate::content::markdown::from_html(&html);
        assert!(!markdown.contains("AAAA"), "{markdown:?}");
    }

    #[test]
    fn a_stylesheet_reference_takes_the_bytes_in_place() {
        let uri = "data:image/png;base64,AAAA";
        let html = inline_references(
            "<style>p{background:URL('cid:bg@x')}</style><td style=\"background:url(cid:bg@x)\">",
            "cid:bg@x",
            uri,
        );
        assert_eq!(
            html,
            format!("<style>p{{background:URL('{uri}')}}</style><td style=\"background:url({uri})\">")
        );
    }

    #[test]
    fn a_link_to_a_part_keeps_its_cid_while_the_picture_takes_the_bytes() {
        let raw = b"Content-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
            --outer\r\n\
            Content-Type: text/html\r\n\r\n\
            <p><a href=\"cid:notes.md\">notes</a> <a href='cid:logo@x'><img src=\"cid:logo@x\"></a></p>\r\n\
            --outer\r\n\
            Content-Type: image/png\r\n\
            Content-ID: <logo@x>\r\n\
            Content-Transfer-Encoding: base64\r\n\r\n\
            iVBORw0K\r\n\
            --outer\r\n\
            Content-Type: text/markdown; name=\"notes.md\"\r\n\
            Content-ID: <notes.md>\r\n\
            Content-Disposition: attachment; filename=\"notes.md\"\r\n\r\n\
            # notes\r\n\
            --outer--\r\n";
        let html = extract_html(raw).expect("html part");
        assert!(html.contains("href=\"cid:notes.md\""), "{html}");
        assert!(html.contains("href='cid:logo@x'"), "{html}");
        assert!(html.contains("src=\"data:image/png;base64,iVBORw0K\""), "{html}");
        assert!(!html.contains("src=\"cid:"), "{html}");

        let notes = extract_part(raw, "notes.md").expect("the linked file");
        assert_eq!(notes.file_name, "notes.md");
        assert_eq!(notes.mime_type, "text/markdown");
        assert_eq!(notes.content, b"# notes");
        // A part without a name is named by the address that reached it.
        let logo = extract_part(raw, "logo@x").expect("the picture");
        assert_eq!(logo.file_name, "logo@x");
        assert_eq!(logo.mime_type, "image/png");
        assert_eq!(extract_part(raw, "missing"), None);
    }

    #[test]
    fn text_alternative_of_html_mail_loses_its_padding() {
        let raw = concat!(
            "Content-Type: multipart/alternative; boundary=b\r\n\r\n",
            "--b\r\nContent-Type: text/plain\r\n\r\n",
            "\r\n   \r\n  Hello there,   \r\n\r\n    second line \t\r\n\r\n   \r\n",
            "--b\r\nContent-Type: text/html\r\n\r\n<p>Hello there,</p>\r\n",
            "--b--\r\n",
        )
        .as_bytes();
        let (plain, html) = extract_bodies(raw);
        assert!(html.is_some());
        assert_eq!(plain.as_deref(), Some("Hello there,\n\nsecond line"));
    }

    #[test]
    fn plain_only_message_keeps_its_whitespace() {
        let raw = b"Content-Type: text/plain\r\n\r\n  indented\r\n\r\n";
        let (plain, html) = extract_bodies(raw);
        assert_eq!(html, None);
        assert_eq!(plain.as_deref(), Some("  indented\r\n\r\n"));
    }

    #[test]
    fn plain_only_message_has_no_html() {
        let raw = b"From: a@example.com\r\nContent-Type: text/plain\r\n\r\nhello\r\n";
        assert_eq!(extract_html(raw), None);
    }
}
