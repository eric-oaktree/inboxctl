//! Markdown for outgoing messages. A compose body that reads as Markdown
//! is converted to HTML; plain prose stays plain text and gets no HTML
//! form at all. The detection is what decides — it opens the compose
//! preview and picks the sent format — so it leans conservative: only
//! constructs people write on purpose count, not characters that happen
//! to appear in ordinary mail.
//!
//! A quoted original is the one thing in a compose body that nobody
//! typed, and [`Quote`] says which kind it is. An HTML original arrives as
//! Markdown and has to render. A plain-text original is characters — its
//! `* ` bullets and `<...>` addresses are what the sender wrote, not
//! markup — and [`source`] makes those lines literal at the moment the
//! body is read. Nothing is written into the body to do it: the composer
//! holds the text the writer typed and the text that was sent, and a
//! backslash they did not type belongs in neither.
//!
//! [`from_html`] is the other direction, and exists for one reason: a
//! reply to an HTML message has to put that message in the composer, and
//! the composer edits text. Markdown is what makes the quoted original
//! both readable and editable there — and, since the body is then
//! detected as Markdown, what sends the reply back out as HTML.

use htmd::HtmlToMarkdown;
use htmd::options::{BulletListMarker, HrStyle, Options as HtmlOptions};
use super::autolink;
use pulldown_cmark::{Event, Options, Parser, Tag, html};

/// Which kind of quoted original a compose body carries, and so how its
/// quoted lines are read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    /// The quote came from an HTML original, which [`from_html`] wrote as
    /// Markdown: it is markup and renders. A message with no quote at all
    /// is this too — there is nothing to hold back.
    #[default]
    Markdown,
    /// The quote came from a plain-text original: characters, whatever
    /// they look like.
    Literal,
}

/// The body as the Markdown it stands for. A literal quote's lines are
/// escaped here — where the body is read, never in the composer — so the
/// writer edits and sends their text and nothing else.
pub fn source(body: &str, quote: Quote) -> String {
    match quote {
        Quote::Markdown => body.to_string(),
        Quote::Literal => with_literal_quotes(body),
    }
}

/// Every quoted line escaped, keeping the `> ` that makes the run a
/// blockquote. One marker comes off each line — the one the reply put
/// there — and everything under it is the sender's own text, the quote
/// markers of the thread they were answering included.
///
/// What is escaped is the inverse of what [`to_html`] renders, not of what
/// [`looks_like_markdown`] detects — the detection is deliberately
/// narrower than the renderer, and a quote left literal only where the
/// detection would have noticed it would come apart as soon as the writer
/// put something Markdown beside it.
fn with_literal_quotes(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut after_blank = true;
    for (index, line) in body.lines().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match split_quote(line) {
            Some((marker, quoted)) => {
                out.push_str(marker);
                out.push_str(&escaped_with_indent(quoted, after_blank));
                after_blank = quoted.trim().is_empty();
            }
            None => {
                out.push_str(line);
                // What the writer typed is nothing to the quote under it:
                // a run of quoted lines opens as its own document.
                after_blank = true;
            }
        }
    }
    if body.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A quoted line split into the one marker the reply added and the text
/// under it.
fn split_quote(line: &str) -> Option<(&str, &str)> {
    let body = line.trim_start();
    if !body.starts_with('>') {
        return None;
    }
    let marker = line.len() - body.len() + 1 + usize::from(body[1..].starts_with(' '));
    Some(line.split_at(marker))
}

/// Whether the composer's Markdown toggle is up: what the body renders
/// with, and the format the message is sent in.
///
/// `opened` is the body the composer opened on — a quoted original and
/// nothing else. Only the difference between it and `body` is read as the
/// writer's own Markdown, so nothing a quoted message contains can turn
/// the toggle up; a reply to a plain-text mail therefore starts with it
/// down and stays there until something is written that means it.
///
/// The opened body itself counts only where it is Markdown by definition:
/// a quote of an HTML original, which [`from_html`] wrote as Markdown and
/// which has to render for the quote to read as the message it was.
///
/// A draft taken up again opens on nothing — everything in it was written
/// by whoever saved it — and `quote` is what keeps the difference there:
/// its quoted lines are read the way they were when the reply began.
pub fn renders(opened: &str, body: &str, quote: Quote) -> bool {
    looks_like_markdown(opened, quote) || looks_like_markdown(written(opened, body), quote)
}

/// What is in `body` that was not in `opened`: the text between the two
/// ends they still have in common. Editing inside the quote leaves the
/// edited lines here — the writer touched them, so they are theirs.
fn written<'a>(opened: &str, body: &'a str) -> &'a str {
    let head = opened
        .bytes()
        .zip(body.bytes())
        .take_while(|(a, b)| a == b)
        .count()
        .min(body.len());
    let tail = opened.bytes().rev()
        .zip(body.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(body.len() - head);
    let (start, end) = (floor_boundary(body, head), floor_boundary(body, body.len() - tail));
    &body[start..end.max(start)]
}

/// The nearest character boundary at or before `at`, so a body cut
/// between the bytes of one character is still a string.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// True when the text carries Markdown constructs: an ATX heading, a fenced
/// code block, a list item, a table's delimiter row, a footnote definition,
/// a `[text](url)` link, `**strong**` emphasis, `~~strikethrough~~`, or an
/// inline code span.
///
/// Every construct [`to_html`] renders has to be recognized here, or a body
/// written with it is sent as text and its markers arrive as the characters
/// they are made of.
///
/// A quoted plain-text original is held out of the decision: [`source`]
/// escapes it and an escaped marker renders as the character it escapes,
/// so it is dropped before the body is judged. What the writer typed is
/// what decides.
pub fn looks_like_markdown(text: &str, quote: Quote) -> bool {
    let text = &without_escapes(&source(text, quote));
    text.lines().any(line_is_markdown)
        || text.matches("**").count() >= 2
        || text.matches("~~").count() >= 2
        || text.matches('`').count() >= 2
        || has_inline_link(text)
        || carries_a_picture(text)
}

/// The text with every `\` escape and the character it escapes taken out,
/// which is what is left for the detection to read. Taking both out rather
/// than unescaping keeps `\*\*` from reading as the `**` it stands for.
fn without_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(escaped) if escaped.is_ascii_punctuation() => {}
                Some(other) => {
                    out.push(c);
                    out.push(other);
                }
                None => out.push(c),
            },
            _ => out.push(c),
        }
    }
    out
}

/// A quoted picture is markup, so the body holding it has to leave as
/// HTML — sent as text the tag would be read as the characters it is made
/// of. Only the `<img ` [`from_html`] writes counts: an angle bracket on
/// its own is how ordinary mail writes an address.
fn carries_a_picture(text: &str) -> bool {
    text.contains("<img ")
}

/// A `> ` prefix is not one of the constructs. Every reply quotes the
/// message it answers, so a blockquote is what ordinary mail looks like
/// rather than a sign the writer meant Markdown — but what stands inside
/// the quote still counts, so the markers come off before the line is
/// judged.
fn line_is_markdown(line: &str) -> bool {
    let trimmed = unquote(line);
    let heading = trimmed
        .strip_prefix('#')
        .map(|rest| rest.trim_start_matches('#'))
        .is_some_and(|rest| rest.starts_with(' ') && trimmed.len() - rest.len() <= 6);
    heading
        || trimmed.starts_with("```")
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || is_ordered_item(trimmed)
        || is_table_delimiter(trimmed)
        || is_footnote_definition(trimmed)
}

/// A `| --- | :-: |` row, the one line a Markdown table cannot be written
/// without. The delimiter is what is keyed on rather than any line carrying
/// a pipe, because a pipe is also how prose writes an alternative and how a
/// pasted command line separates its stages.
fn is_table_delimiter(line: &str) -> bool {
    if !line.contains('|') {
        return false;
    }
    line.trim().trim_matches('|').split('|').all(|cell| {
        let dashes = cell.trim().trim_matches(':');
        !dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-')
    })
}

/// A `[^id]: ` definition, which is what a footnote cannot be written
/// without. The `[^id]` reference on its own does not count: with no
/// definition to point at, the parser leaves it as written.
fn is_footnote_definition(line: &str) -> bool {
    line.strip_prefix("[^")
        .and_then(|rest| rest.split_once("]:"))
        .is_some_and(|(id, _)| !id.is_empty() && !id.contains(char::is_whitespace))
}

/// The line without its leading whitespace and quote markers, however
/// many levels deep the reply is quoted.
fn unquote(line: &str) -> &str {
    let mut rest = line.trim_start();
    while let Some(inner) = rest.strip_prefix('>') {
        rest = inner.trim_start();
    }
    rest
}

fn is_ordered_item(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

/// `[text](url)` with no newline between the brackets and the parens.
fn has_inline_link(text: &str) -> bool {
    text.match_indices("](").any(|(index, _)| {
        text[..index].rfind('[').is_some_and(|open| !text[open..index].contains('\n'))
    })
}

/// One line, escaped where it stands: its indentation is left as it is,
/// and what follows is judged as the line it makes.
fn escaped_with_indent(line: &str, after_blank: bool) -> String {
    let body = line.trim_start();
    format!("{}{}", &line[..line.len() - body.len()], escaped_line(body, after_blank))
}

/// One line without its indentation: what it opens with escaped where
/// that opens a block, and its own markers escaped inside it.
fn escaped_line(line: &str, after_blank: bool) -> String {
    if is_table_delimiter(line) {
        return line.replace('|', "\\|");
    }
    let escaped = escaped_inline(line);
    if opens_a_block(line, after_blank) {
        return format!("\\{escaped}");
    }
    match ordered_marker(line) {
        Some(at) => format!("{}\\{}", &escaped[..at], &escaped[at..]),
        None => escaped,
    }
}

/// True where the line's first character is what makes the line a block:
/// a heading's `#`, a bullet's `-` or `+`, a quote's `>`, or the run of
/// `-`/`=` that draws a rule or underlines a heading. A bullet's `*` and a
/// rule's `_` are escaped as characters instead, wherever they stand.
fn opens_a_block(line: &str, after_blank: bool) -> bool {
    let heading = line
        .strip_prefix('#')
        .map(|rest| rest.trim_start_matches('#'))
        .is_some_and(|rest| {
            (rest.is_empty() || rest.starts_with(' ')) && line.len() - rest.len() <= 6
        });
    heading
        || line.starts_with("> ")
        || line == ">"
        || bullet_marker(line, '-')
        || bullet_marker(line, '+')
        || draws_a_rule(line, after_blank)
}

fn bullet_marker(line: &str, marker: char) -> bool {
    line.strip_prefix(marker).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// A line of nothing but `-` or `=`: three dashes or more are a rule
/// wherever they stand, and a shorter run of either underlines the
/// paragraph above it, so it only draws anything when a paragraph is
/// there to underline.
fn draws_a_rule(line: &str, after_blank: bool) -> bool {
    let run = line.trim_end();
    if run.len() < 2 {
        return false;
    }
    if run.bytes().all(|byte| byte == b'-') {
        return run.len() >= 3 || !after_blank;
    }
    run.bytes().all(|byte| byte == b'=') && !after_blank
}

/// Where an ordered item's `.` or `)` sits, which is the character that
/// makes the line a list rather than the digits before it.
fn ordered_marker(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let follows = rest.strip_prefix(['.', ')'])?;
    (follows.is_empty() || follows.starts_with(' ')).then_some(digits)
}

/// The markers that mean something wherever they appear in a line. A `_`
/// inside a word is left alone — it opens nothing there, and escaping it
/// would put backslashes through every identifier and every tracking URL
/// a notification carries.
fn escaped_inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    for (index, &c) in chars.iter().enumerate() {
        let escape = match c {
            '\\' | '*' | '`' | '~' | '<' => true,
            '_' => !is_inside_a_word(&chars, index),
            '[' => opens_a_link(&chars, index),
            '&' => names_an_entity(&chars, index),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn is_inside_a_word(chars: &[char], index: usize) -> bool {
    let before = index.checked_sub(1).and_then(|before| chars.get(before));
    let after = chars.get(index + 1);
    matches!((before, after), (Some(before), Some(after))
        if before.is_alphanumeric() && after.is_alphanumeric())
}

/// True where the `[` opens a link, an image, a footnote definition or a
/// reference definition — the cases where the brackets are markup. A pair
/// that points at nothing is left as it is: Markdown prints it as written,
/// so `[example/widgets-api-go]` needs no backslash.
fn opens_a_link(chars: &[char], index: usize) -> bool {
    let close = chars[index + 1..].iter().position(|&c| c == ']');
    matches!(close.and_then(|close| chars.get(index + close + 2)), Some('(' | '[' | ':'))
}

/// True where the `&` opens an entity reference — `&amp;`, `&#8212;` — the
/// only shape in which an ampersand becomes something else. The bare `&`
/// that joins a URL's parameters is left alone.
fn names_an_entity(chars: &[char], index: usize) -> bool {
    let rest = &chars[index + 1..];
    let (start, is_digit): (usize, fn(&char) -> bool) = match (rest.first(), rest.get(1)) {
        (Some('#'), Some('x' | 'X')) => (2, |c| c.is_ascii_hexdigit()),
        (Some('#'), _) => (1, |c| c.is_ascii_digit()),
        (Some(first), _) if first.is_ascii_alphabetic() => {
            (0, |c| c.is_ascii_alphanumeric())
        }
        _ => return false,
    };
    let length = rest[start..].iter().take_while(|c| is_digit(c)).count();
    length > 0 && matches!(rest.get(start + length), Some(';'))
}

/// An `src` worth keeping in the Markdown. A message's inline images have
/// already been turned into `data:` URIs by `email::extract_bodies`, and
/// one of those pasted into the composer is megabytes of base64 in place
/// of a picture, so an image that isn't fetchable by URL is quoted as its
/// alt text alone.
fn image_source_is_addressable(src: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| src.len() > scheme.len() && src[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// What an `<img>` becomes in the quote: its own tag, kept whole.
///
/// `![alt](src)` would be the Markdown for it, and it loses the picture:
/// Markdown has nowhere to put `width`, `height` or `style`, so a chart
/// the sender sized to 600 points comes back out at whatever its natural
/// pixel size is and bursts the reply open. A 1×1 tracking pixel has the
/// opposite problem — stripped of its size it stops being invisible and
/// becomes a broken-image icon in the middle of the quote.
///
/// So the tag survives verbatim instead. Raw HTML passes through the
/// Markdown leg untouched, inline or as its own block, and comes out the
/// other side as the same element the sender wrote.
fn image_markdown(attributes: &[(String, String)]) -> Option<String> {
    if image_source_is_addressable(attribute(attributes, "src")) {
        return Some(image_tag(attributes));
    }
    // A `data:`/`cid:` picture cannot be carried this way — its source is
    // the picture, and the editor would hold megabytes of base64.
    // Outlook fills `alt` with the picture's `cid:`, which says nothing to
    // whoever reads the quote.
    let alt = attribute(attributes, "alt").trim();
    let addressed = alt.get(..4).is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:")) || is_data_uri(alt);
    (!alt.is_empty() && !addressed).then(|| alt.to_string())
}

fn is_data_uri(address: &str) -> bool {
    address.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

/// `text` with every base64 `data:` URI taken out, and the brackets one
/// stood alone in with it. A mailer writing the text alternative of an
/// HTML message spells an inline picture out as its address —
/// `[data:image/png;base64,iVBOR…]` — and quoted, that is megabytes of
/// base64 in the composer where the sender saw a picture.
pub fn without_data_uris(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find_data_uri(rest) {
        let length = data_uri_length(&rest[at..]).expect("find_data_uri checked it");
        let (mut start, mut end) = (at, at + length);
        let enclosing = [('[', ']'), ('<', '>'), ('(', ')')];
        if let (Some(open), Some(close)) = (rest[..start].chars().next_back(), rest[end..].chars().next())
            && enclosing.contains(&(open, close))
        {
            start -= open.len_utf8();
            end += close.len_utf8();
        }
        out.push_str(&rest[..start]);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Where the first base64 `data:` URI in `text` starts. One that runs on
/// from a word (`metadata:`) is not one.
fn find_data_uri(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find("data:") {
        let at = from + found;
        let in_word = text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
        if !in_word && data_uri_length(&text[at..]).is_some() {
            return Some(at);
        }
        from = at + "data:".len();
    }
    None
}

/// The length of the base64 `data:` URI `text` starts with: the scheme, a
/// media type, its parameters, `;base64,`, and the payload up to the first
/// character base64 does not use.
fn data_uri_length(text: &str) -> Option<usize> {
    let header_end = text.find(',')?;
    let header = &text[..header_end];
    let media = header.get(5..)?;
    let well_formed = media.to_ascii_lowercase().ends_with(";base64")
        && media.contains('/')
        && media.chars().all(|c| c.is_ascii_alphanumeric() || "/;=.+-_".contains(c));
    if !well_formed {
        return None;
    }
    // Markdown made from HTML escapes some of the payload: ``, `\_`.
    let bytes = &text.as_bytes()[header_end + 1..];
    let is_base64 = |b: u8| b.is_ascii_alphanumeric() || b"+/=".contains(&b);
    let mut payload = 0;
    while payload < bytes.len() {
        if is_base64(bytes[payload]) {
            payload += 1;
        } else if bytes[payload] == b'\\' && bytes.get(payload + 1).is_some_and(|&b| is_base64(b) || b == b'_') {
            payload += 2;
        } else {
            break;
        }
    }
    (payload > 0).then_some(header_end + 1 + payload)
}

fn attribute<'a>(attributes: &'a [(String, String)], wanted: &str) -> &'a str {
    attributes
        .iter()
        .find(|(name, _)| name == wanted)
        .map_or("", |(_, value)| value.as_str())
}

/// The tag rebuilt from its attributes, in the order they were written,
/// on a single line — a quoted body puts `> ` in front of every line, so
/// a tag broken across two of them would be broken by the quoting.
fn image_tag(attributes: &[(String, String)]) -> String {
    let mut tag = String::from("<img");
    for (name, value) in attributes {
        tag.push(' ');
        tag.push_str(name);
        tag.push_str("=\"");
        tag.push_str(&escaped_attribute(value));
        tag.push('"');
    }
    tag.push('>');
    tag
}

/// An attribute value as it goes back into markup: the parser handed it
/// over decoded, so `&` and `"` have to be written as entities again, and
/// any newline inside it collapses to a space to keep the tag on one line.
fn escaped_attribute(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('&', "&amp;")
        .replace('"', "&quot;")
}

/// Renders an HTML message body as Markdown, for quoting it in a reply.
///
/// Bullets and ordered markers come out as `- ` and `1. `, matching what
/// [`looks_like_markdown`] recognizes, and `script`/`style` are dropped
/// rather than quoted as text. Layout tables — the nested `<table>` a
/// newsletter is built from — unwrap to their content, because only a
/// table with a header row is turned into a Markdown table. Pictures keep
/// their own tag rather than becoming Markdown images; see
/// [`image_markdown`] for why.
pub fn from_html(html: &str) -> String {
    let converter = HtmlToMarkdown::builder()
        .options(HtmlOptions {
            bullet_list_marker: BulletListMarker::Dash,
            hr_style: HrStyle::Dashes,
            ul_bullet_spacing: 1,
            ol_number_spacing: 1,
            ..HtmlOptions::default()
        })
        .skip_tags(vec!["script", "style", "head"])
        .add_handler(vec!["img"], |_: &dyn htmd::element_handler::Handlers, element: htmd::Element| {
            let attributes: Vec<(String, String)> = element
                .attrs
                .iter()
                .map(|attr| (attr.name.local.to_string(), attr.value.to_string()))
                .collect();
            image_markdown(&attributes).map(Into::into)
        })
        // A link to a `data:` URI carries its target in the address, so
        // the link would paste the whole file into the composer. Its text
        // is what is quoted.
        .add_handler(vec!["a"], |handlers: &dyn htmd::element_handler::Handlers, element: htmd::Element| {
            let href = element
                .attrs
                .iter()
                .find(|attr| &*attr.name.local == "href")
                .map(|attr| attr.value.trim_start().to_string())
                .unwrap_or_default();
            if is_data_uri(&href) {
                Some(handlers.walk_children(element.node))
            } else {
                handlers.fallback(element)
            }
        })
        .build();
    single_gaps(&converter.convert(html).unwrap_or_default())
}

/// The Markdown with every run of blank lines cut to one.
///
/// Mail editors space paragraphs with empty blocks — `<div><br></div>`,
/// `<p>&nbsp;</p>` — and each comes out of the converter as a line of
/// spaces between two paragraph gaps. Quoted, that is three or four bare
/// `>` lines where the sender saw one blank line. A line holding only
/// whitespace, `&nbsp;` included, counts as blank. A fenced code block is
/// the sender's own spacing and keeps it.
fn single_gaps(markdown: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut fenced = false;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        }
        if !fenced && line.trim().is_empty() {
            if out.last().is_some_and(|last| !last.is_empty()) {
                out.push("");
            }
            continue;
        }
        out.push(line);
    }
    while out.last() == Some(&"") {
        out.pop();
    }
    out.join("\n")
}

/// Renders the text as Markdown, with tables, strikethrough, tasklists,
/// footnotes and bare addresses made into links.
///
/// A footnote becomes a numbered link to a definition list at the end of the
/// body, so the note travels with the message rather than being dropped;
/// [`looks_like_markdown`] recognizes the definition that carries it.
///
/// A newline inside a paragraph is a line break, as GitHub renders a
/// comment: a mail is written line by line, and the lines are meant.
pub fn to_html(text: &str, quote: Quote) -> String {
    let (text, _) = closed_quotes(&source(text, quote));
    let text = &text;
    let mut out = String::new();
    let events = Parser::new_ext(text, parser_options()).map(hard_break);
    html::push_html(&mut out, autolink::linked(events).into_iter());
    out
}

/// The text with a blank line wherever an unquoted line follows a quoted
/// one, and the lines those blank lines stand on.
///
/// CommonMark reads such a line as a lazy continuation of the quoted
/// paragraph, so a reply written under a quote would render inside it. In
/// a mail the `>` is what says who wrote a line, and a line without it is
/// the writer's own. A fenced block is left as it was written.
fn closed_quotes(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut inserted = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut after_quote = false;
    let mut lines = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let quoted = trimmed.starts_with('>');
        if fence.is_none() && after_quote && !quoted && !trimmed.is_empty() {
            inserted.push(lines);
            out.push('\n');
            lines += 1;
        }
        if !quoted {
            fence = toggled_fence(fence, trimmed);
        }
        after_quote = fence.is_none() && quoted;
        out.push_str(line);
        lines += 1;
    }
    (out, inserted)
}

/// The fence open after a line outside the quotes: opened by a run of
/// three or more backticks or tildes, closed by a bare run of the same
/// character at least as long.
fn toggled_fence(fence: Option<(char, usize)>, trimmed: &str) -> Option<(char, usize)> {
    let Some(marker) = trimmed.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return fence;
    };
    let run = trimmed.chars().take_while(|c| *c == marker).count();
    match fence {
        _ if run < 3 => fence,
        None => Some((marker, run)),
        Some((open, length)) if open == marker && run >= length && trimmed[run..].trim().is_empty() => None,
        open => open,
    }
}

/// The body line a line of the [`closed_quotes`] text came from.
fn body_line(inserted: &[usize], line: usize) -> usize {
    line - inserted.partition_point(|at| *at < line)
}

/// The extensions both renderings parse with.
fn parser_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

/// The event with a soft break made hard, so a newline in a paragraph
/// renders as `<br />`.
fn hard_break(event: Event<'_>) -> Event<'_> {
    match event {
        Event::SoftBreak => Event::HardBreak,
        event => event,
    }
}

/// A file name as a link destination: bare where it can be, and in
/// angle brackets where a space or a parenthesis would otherwise end the
/// link early — `[notes](<notes (2).md>)`.
pub fn destination(name: &str) -> String {
    if name.chars().any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>')) {
        format!("<{name}>")
    } else {
        name.to_string()
    }
}

/// The `href` or `src` the rendered HTML carries for a link whose
/// destination is `name`: what [`to_html`] writes, percent-escaped, so a
/// caller rewriting the attribute knows what to look for.
pub fn href(name: &str) -> String {
    let mut out = String::new();
    pulldown_cmark_escape::escape_href(&mut out, name).expect("writing to a String");
    out
}

/// What every line marker's `id` starts with. The compose preview looks
/// its scroll target up by this name; nothing else in the page uses it.
pub const LINE_ID_PREFIX: &str = "md-line-";

/// The `id` the marker for a body line carries. Lines are counted from
/// zero, the way the editor counts its rows.
pub fn line_id(line: usize) -> String {
    format!("{LINE_ID_PREFIX}{line}")
}

/// The page [`to_html`] renders, with an empty anchor marking the body
/// line each block — and each line of a paragraph — came from.
///
/// This is the compose preview's document, and the markers are how it
/// keeps the line being typed in view: the preview reloads on every
/// keystroke, and a page loaded without them starts back at the top. A
/// sent message goes through [`to_html`] and carries none of this.
///
/// A line that opens nothing gets no marker — a blank line, a line inside
/// a fenced block — so whoever scrolls by them walks back to the nearest
/// marked line at or above the one they want.
pub fn to_html_traced(text: &str, quote: Quote) -> String {
    let (text, inserted) = closed_quotes(&source(text, quote));
    let text = &text;
    let starts = line_starts(text);
    // A line closed_quotes inserted is blank and opens nothing, so every
    // marker names a line the writer has.
    let line_at = |starts: &[usize], offset: usize| body_line(&inserted, line_at(starts, offset));
    let mut traced: Vec<Event<'_>> = Vec::new();
    let mut marked: Option<usize> = None;
    // One entry per open tag. A marker goes where an anchor is markup in
    // its own right: between blocks, inside a paragraph, and at the head
    // of a list item or a quote; anywhere else — between a table and its
    // head, between a list and its first item — the browser would hoist
    // it back out and take it past the text it marks.
    let mut open: Vec<Holds> = Vec::new();
    for (event, range) in Parser::new_ext(text, parser_options()).into_offset_iter() {
        let event = hard_break(event);
        match &event {
            Event::Start(tag) => {
                let line = line_at(&starts, range.start);
                let takes_anchor = open.last().is_none_or(|holds| *holds == Holds::Blocks);
                // A list item's marker goes inside it, as its first child:
                // ahead of it is the list, which holds nothing but items.
                let inside = matches!(tag, Tag::Item);
                open.push(Holds::of(tag));
                let mark = (takes_anchor || inside) && marked != Some(line);
                if mark {
                    marked = Some(line);
                }
                if inside {
                    traced.push(event);
                    if mark {
                        traced.push(Event::Html(marker(line).into()));
                    }
                } else {
                    if mark {
                        traced.push(Event::Html(marker(line).into()));
                    }
                    traced.push(event);
                }
            }
            Event::End(_) => {
                open.pop();
                traced.push(event);
            }
            Event::SoftBreak | Event::HardBreak => {
                // The break spans the newline, so the line under it starts
                // where the break ends.
                let line = line_at(&starts, range.end);
                let in_paragraph = open.last() == Some(&Holds::Text);
                traced.push(event);
                if in_paragraph && marked != Some(line) {
                    marked = Some(line);
                    traced.push(Event::Html(marker(line).into()));
                }
            }
            _ => traced.push(event),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, autolink::linked(traced).into_iter());
    out
}

/// What an open tag holds, for deciding whether a marker may be written
/// inside it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// Blocks of its own, each of which an anchor may stand ahead of: a
    /// list item, a quote. A tight list item holds bare text instead, and
    /// an anchor ahead of the text is just as welcome.
    Blocks,
    /// Running text, where an anchor is one more inline: a paragraph.
    Text,
    /// Children the browser keeps to a strict shape: a list, a table, a
    /// heading, a code block. Nothing goes between them and their rows.
    Shape,
}

impl Holds {
    fn of(tag: &Tag<'_>) -> Self {
        match tag {
            Tag::Paragraph => Holds::Text,
            Tag::Item | Tag::BlockQuote(_) => Holds::Blocks,
            _ => Holds::Shape,
        }
    }
}

/// The empty anchor a line is found by. It draws nothing: an `<a>` with no
/// href and no text takes no space and takes no link styling.
fn marker(line: usize) -> String {
    format!("<a id=\"{}\"></a>", line_id(line))
}

/// The byte offset each line begins at, for reading an offset back as a
/// line number without counting the newlines before it every time.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    starts
}

/// Which line an offset falls on, counting from zero.
fn line_at(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|start| *start <= offset).saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_with_a_space_is_a_destination_in_brackets_and_renders_as_a_link() {
        assert_eq!(destination("shot.png"), "shot.png");
        assert_eq!(destination("Screen Shot.png"), "<Screen Shot.png>");
        assert_eq!(destination("notes (2).md"), "<notes (2).md>");
        let html = to_html(&format!("![a]({})", destination("Screen Shot.png")), Quote::Markdown);
        assert!(html.contains(&format!("src=\"{}\"", href("Screen Shot.png"))), "{html}");
        assert_ne!(href("Screen Shot.png"), "Screen Shot.png");
        assert_eq!(href("shot.png"), "shot.png");
    }

    #[test]
    fn a_newline_inside_a_paragraph_is_a_line_break_in_both_renderings() {
        let text = "first line\nsecond line\n\nnext paragraph";
        for html in [to_html(text, Quote::Markdown), to_html_traced(text, Quote::Markdown)] {
            let paragraph = &html[..html.find("</p>").expect("a paragraph")];
            let first = paragraph.find("first line").expect("first line");
            let br = paragraph.find("<br").expect("a break inside the paragraph");
            let second = paragraph.find("second line").expect("second line");
            assert!(first < br && br < second, "{html}");
            assert_eq!(html.matches("<br").count(), 1, "{html}");
        }
    }

#[test]
fn a_bare_address_renders_as_a_link_in_both_renderings_and_a_written_one_is_left_alone() {
    let text = "see https://example.com/a_b?x=1&y=2, or www.example.org.\nmail who@example.com\n\n`https://example.com/code`\n\n[x](https://example.com/x) <https://example.com/y>";
    for html in [to_html(text, Quote::Markdown), to_html_traced(text, Quote::Markdown)] {
        assert!(html.contains("<a href=\"https://example.com/a_b?x=1&amp;y=2\">https://example.com/a_b?x=1&amp;y=2</a>,"), "{html}");
        assert!(html.contains("<a href=\"http://www.example.org\">www.example.org</a>."), "{html}");
        assert!(html.contains("<a href=\"mailto:who@example.com\">who@example.com</a>"), "{html}");
        assert!(html.contains("<code>https://example.com/code</code>"), "{html}");
        assert_eq!(html.matches("<a href=\"https://example.com/x\"").count(), 1, "{html}");
        assert_eq!(html.matches("<a href=\"https://example.com/y\"").count(), 1, "{html}");
        assert_eq!(html.matches("<a href=").count(), 5, "{html}");
    }
}

#[test]
fn an_address_in_a_literal_quote_still_links() {
    let html = to_html("> https://example.com/a_/b_c\n", Quote::Literal);
    assert!(html.contains("<a href=\"https://example.com/a_/b_c\">https://example.com/a_/b_c</a>"), "{html}");
}

    /// Where in a traced page a line's marker sits, or `None` for a line
    /// that got none.
    fn marker_at(page: &str, line: usize) -> Option<usize> {
        page.find(&format!("id=\"{}\"", line_id(line)))
    }

    #[test]
    fn every_block_carries_the_line_it_was_written_on() {
        let body = "# Heading\n\nA paragraph.\n\n- one\n- two\n";
        let page = to_html_traced(body, Quote::Markdown);
        let heading = marker_at(&page, 0).expect("heading");
        let paragraph = marker_at(&page, 2).expect("paragraph");
        let list = marker_at(&page, 4).expect("list");
        assert!(heading < paragraph && paragraph < list);
        // The blank lines between them open nothing of their own.
        assert_eq!(marker_at(&page, 1), None);
        assert_eq!(marker_at(&page, 3), None);
    }

    #[test]
    fn a_paragraphs_later_lines_are_marked_too() {
        let body = "first\nsecond\nthird\n";
        let page = to_html_traced(body, Quote::Markdown);
        let first = marker_at(&page, 0).expect("first");
        let second = marker_at(&page, 1).expect("second");
        let third = marker_at(&page, 2).expect("third");
        assert!(first < second && second < third);
        // All three lines are the one paragraph, and the markers sit
        // inside it rather than ahead of it.
        assert!(page.find("<p>").unwrap() < second);
        assert!(third < page.find("</p>").unwrap());
    }

    #[test]
    fn every_list_item_and_every_quoted_line_is_marked_where_it_sits() {
        let body = "- one\n- two\n- three\n\n> first\n> second\n";
        let page = to_html_traced(body, Quote::Markdown);
        let one = marker_at(&page, 0).expect("first item");
        let two = marker_at(&page, 1).expect("second item");
        let three = marker_at(&page, 2).expect("third item");
        let first = marker_at(&page, 4).expect("first quoted line");
        let second = marker_at(&page, 5).expect("second quoted line");
        assert!(one < two && two < three && three < first && first < second, "{page}");
        // An item's marker sits inside its own `<li>`, never between the
        // list and an item.
        let items: Vec<usize> = page.match_indices("<li>").map(|(at, _)| at).collect();
        assert_eq!(items.len(), 3, "{page}");
        assert!(items[1] < two && two < items[2] && items[2] < three, "{page}");
        assert_eq!(marker_at(&page, 3), None);
    }

    #[test]
    fn a_table_is_marked_ahead_of_itself_and_nowhere_inside() {
        let body = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let page = to_html_traced(body, Quote::Markdown);
        let table = page.find("<table>").expect("table");
        assert!(marker_at(&page, 0).expect("the table's own line") < table);
        // A marker between the table and its rows would be hoisted out of
        // the table by the browser, taking it past the text it marks.
        assert!(!page[table..].contains(LINE_ID_PREFIX));
    }

    #[test]
    fn a_quoted_original_is_marked_by_the_line_the_writer_sees() {
        let body = "Sounds good.\n\n> * not a bullet\n";
        let page = to_html_traced(body, Quote::Literal);
        assert!(marker_at(&page, 0).unwrap() < marker_at(&page, 2).unwrap());
    }

    #[test]
    fn a_sent_message_carries_no_markers() {
        let body = "# Heading\n\nA paragraph.\n";
        assert!(!to_html(body, Quote::Markdown).contains(LINE_ID_PREFIX));
    }

    /// The attribute list an `<img>` hands the converter.
    fn attributes(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }


    /// The body of a GitHub Actions notification, and the reply a reader
    /// opens on it: the attribution and the original quoted under it.
    fn a_notification() -> &'static str {
        "[example/widgets-api-go] Run tests workflow run\n\
         \n\
         Jobs:\n\
         \x20 * Test shard 2 succeeded (1 annotation)\n\
         \x20 * Lint succeeded (1 annotation)\n\
         \n\
         --\n\
         Manage your notifications: https://github.test/s?email_source=notifications"
    }

    fn a_reply_to_it() -> String {
        let quoted: Vec<String> =
            a_notification().lines().map(|line| format!("> {line}").trim_end().to_string()).collect();
        format!("\nOn 2026-09-03 15:38, CI wrote:\n{}", quoted.join("\n"))
    }

    #[test]
    fn the_toggle_starts_down_on_a_reply_to_a_plain_text_message() {
        let opened = a_reply_to_it();
        assert!(!renders(&opened, &opened, Quote::Literal));
    }

    #[test]
    fn the_toggle_starts_up_on_a_reply_to_an_html_message() {
        // What from_html writes: Markdown, and the quote reads as the
        // message it was only if it renders.
        let opened = "\nOn Thursday, Anna wrote:\n> - soup\n> - **bread**";
        assert!(renders(opened, opened, Quote::Markdown));
    }

    #[test]
    fn only_what_the_writer_adds_can_put_the_toggle_up() {
        let opened = a_reply_to_it();
        let plain = format!("Looks green, thanks.{opened}");
        assert!(!renders(&opened, &plain, Quote::Literal));
        let written = format!("Two things:\n\n- merge it\n- tag it\n{opened}");
        assert!(renders(&opened, &written, Quote::Literal));
    }

    #[test]
    fn the_writing_is_what_is_left_between_the_ends_the_two_bodies_share() {
        assert_eq!(written("\n> quoted", "Answer.\n> quoted"), "Answer.");
        // Editing inside the quote is the writer's own text.
        assert_eq!(written("> a\n> b", "> a\n> **b**"), "**b**");
        assert_eq!(written("> a", "> a"), "");
        // A body cut between the bytes of one character is still a string.
        assert_eq!(written("> ä", "> ö"), "ö");
    }

    #[test]
    fn a_literal_quote_renders_as_the_characters_the_sender_wrote() {
        let body = format!("Two things:\n\n- merge it\n- tag it\n{}", a_reply_to_it());
        let rendered = to_html(&body, Quote::Literal);
        // The writer's list is a list; the quoted one is text.
        assert!(rendered.contains("<li>merge it</li>"));
        assert!(rendered.contains("* Test shard 2 succeeded (1 annotation)"));
        assert!(!rendered.contains("<li>Test shard 2 succeeded (1 annotation)</li>"));
        assert!(!rendered.contains("<hr"));
    }

    #[test]
    fn a_markdown_quote_still_renders() {
        let rendered = to_html("> - soup\n> - **bread**", Quote::Markdown);
        assert!(rendered.contains("<li>soup</li>"));
        assert!(rendered.contains("<strong>bread</strong>"));
    }

    #[test]
    fn the_body_the_composer_holds_is_never_touched() {
        let body = format!("Looks green.\n{}", a_reply_to_it());
        // source() is what the detector and the renderer read; the editor
        // and the text/plain part keep the body itself.
        assert_eq!(source(&body, Quote::Markdown), body);
        assert!(source(&body, Quote::Literal).contains("\\*"));
        assert!(!body.contains('\\'));
    }

    #[test]
    fn a_literal_quote_keeps_the_marker_that_makes_it_a_quote() {
        // The reply's own `> ` stays; the one the sender had typed under
        // it is text like the rest of the line.
        assert_eq!(source("> > older\n> - not a bullet", Quote::Literal), "> \\> older\n> \\- not a bullet");
        // What the writer typed beside it is left alone.
        assert_eq!(source("- mine\n> - theirs", Quote::Literal), "- mine\n> \\- theirs");
    }

    #[test]
    fn the_markers_a_text_original_carries_are_escaped() {
        let lines = [
            ("# not a heading", "\\# not a heading"),
            ("- not a bullet", "\\- not a bullet"),
            ("+ not a bullet", "\\+ not a bullet"),
            ("* not a bullet", "\\* not a bullet"),
            ("1. not a list", "1\\. not a list"),
            ("2) not a list", "2\\) not a list"),
            ("```not a fence", "\\`\\`\\`not a fence"),
            // The opening angle is what would make an autolink or a tag;
            // the one that closes it is a character like any other.
            ("mail alex <alex@example.test> today", "mail alex \\<alex@example.test> today"),
            ("2 * 3 * 4 is not emphasis", "2 \\* 3 \\* 4 is not emphasis"),
            ("~~not struck~~", "\\~\\~not struck\\~\\~"),
            ("see [the docs](https://example.test)", "see \\[the docs](https://example.test)"),
            ("[^1]: not a footnote", "\\[^1]: not a footnote"),
            ("| --- | :-: |", "\\| --- \\| :-: \\|"),
            ("a backslash \\ stays", "a backslash \\\\ stays"),
            ("_emphasis_ is not", "\\_emphasis\\_ is not"),
            ("&amp; is an entity", "\\&amp; is an entity"),
        ];
        for (original, escaped) in lines {
            assert_eq!(source(&format!("> {original}"), Quote::Literal), format!("> {escaped}"));
            // Escaped or not, the line renders as the characters it is
            // made of and adds nothing to the format decision.
            let rendered = to_html(&format!("> {original}"), Quote::Literal);
            assert!(rendered.contains("<blockquote>"), "{original:?} -> {rendered}");
            assert!(!looks_like_markdown(&format!("> {original}"), Quote::Literal), "{original:?}");
        }
    }

    #[test]
    fn what_is_not_a_marker_keeps_its_characters() {
        let kept = [
            // An identifier and a tracking URL: `_` inside a word opens
            // nothing, and `&` joins parameters.
            "https://example.test/a?email_source=notifications&email_token=AAZZ",
            // Brackets that point at nothing are printed as written.
            "[example/widgets-api-go] built",
            // A signature delimiter under a blank line underlines nothing.
            "--",
        ];
        for line in kept {
            assert_eq!(source(&format!(">\n> {line}"), Quote::Literal), format!(">\n> {line}"));
        }
        // Under a paragraph the same run underlines it, and three of them
        // draw a rule wherever they stand.
        assert_eq!(source("> A title\n> --", Quote::Literal), "> A title\n> \\--");
        assert_eq!(source(">\n> ---", Quote::Literal), ">\n> \\---");
    }

    #[test]
    fn indentation_and_blank_lines_survive() {
        assert_eq!(source(">   * one\n>\n>   * two\n", Quote::Literal), ">   \\* one\n>\n>   \\* two\n");
    }

    #[test]
    fn plain_prose_is_not_markdown() {
        assert!(!looks_like_markdown(
            "Hi Anna,\n\nthe invoice arrived - thanks. 3 + 4 * 5 still applies.\n\nBest,\nAlex"
        , Quote::Markdown));
    }

    #[test]
    fn a_signature_delimiter_is_not_a_list() {
        assert!(!looks_like_markdown("See you there.\n\n-- \nAlex", Quote::Markdown));
    }

    #[test]
    fn headings_fences_lists_and_links_are_markdown() {
        assert!(looks_like_markdown("# Agenda\n\nitems follow", Quote::Markdown));
        assert!(looks_like_markdown("```\ncode\n```", Quote::Markdown));
        assert!(looks_like_markdown("- milk\n- eggs", Quote::Markdown));
        assert!(looks_like_markdown("1. first\n2. second", Quote::Markdown));
        assert!(looks_like_markdown("see [the docs](https://example.test)", Quote::Markdown));
        assert!(looks_like_markdown("this is **important** to me", Quote::Markdown));
        assert!(looks_like_markdown("run `cargo test` first", Quote::Markdown));
    }

    #[test]
    fn a_quoted_reply_is_not_markdown_by_its_quoting() {
        assert!(!looks_like_markdown("> quoted reply", Quote::Markdown));
        assert!(!looks_like_markdown(
            "Sounds good.\n\nOn Tuesday, Anna wrote:\n\n> the invoice arrived\n>> and the note\n"
        , Quote::Markdown));
    }

    #[test]
    fn markdown_inside_a_quote_still_counts() {
        assert!(looks_like_markdown("> # Agenda\n> \n> items follow", Quote::Markdown));
        assert!(looks_like_markdown("> - milk\n> - eggs", Quote::Markdown));
    }

    #[test]
    fn a_table_is_markdown_by_its_delimiter_row() {
        assert!(looks_like_markdown(
            "| Env | Host |\n| --- | --- |\n| prod | a.example.test |\n"
        , Quote::Markdown));
        assert!(looks_like_markdown("| Env | Host |\n|:--|--:|\n| prod | a |\n", Quote::Markdown));
    }

    #[test]
    fn a_pipe_in_prose_is_not_a_table() {
        assert!(!looks_like_markdown("take the train | bus to the office", Quote::Markdown));
        assert!(!looks_like_markdown("we ran ps aux | wc -l on the box", Quote::Markdown));
        // A thematic break carries no pipe, so it is not a delimiter row.
        assert!(!looks_like_markdown("above\n---\nbelow", Quote::Markdown));
    }

    #[test]
    fn a_footnote_is_markdown_by_its_definition() {
        assert!(looks_like_markdown("See the note[^1] here.\n\n[^1]: The note text.\n", Quote::Markdown));
        // The reference alone renders as written, so it is not enough.
        assert!(!looks_like_markdown("See the note[^1] here.", Quote::Markdown));
        assert!(!looks_like_markdown("the array a[^b]: still prose", Quote::Markdown));
    }

    #[test]
    fn strikethrough_is_markdown() {
        assert!(looks_like_markdown("the ~~old~~ new address", Quote::Markdown));
        assert!(!looks_like_markdown("roughly ~40 people", Quote::Markdown));
    }

    #[test]
    fn a_table_renders_to_html() {
        let html = to_html("| Env | Host |\n| --- | --- |\n| prod | a.example.test |\n", Quote::Markdown);
        assert!(html.contains("<th>Env</th>"));
        assert!(html.contains("<td>prod</td>"));
    }

    #[test]
    fn a_footnote_renders_with_its_definition() {
        let html = to_html("See the note[^1] here.\n\n[^1]: The note text.\n", Quote::Markdown);
        assert!(html.contains("footnote-reference"));
        assert!(html.contains("The note text."));
    }

    #[test]
    fn bracket_and_paren_prose_is_not_a_link() {
        assert!(!looks_like_markdown("the array a[i]\n(see appendix) explains it", Quote::Markdown));
    }

    #[test]
    fn seven_hashes_do_not_make_a_heading() {
        assert!(!looks_like_markdown("####### not a heading", Quote::Markdown));
    }

    #[test]
    fn markdown_renders_to_html() {
        let html = to_html("# Hi\n\nsome **bold** text", Quote::Markdown);
        assert!(html.contains("<h1>Hi</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
    }

    #[test]
    fn html_becomes_markdown_the_detector_recognizes() {
        let markdown = from_html(
            "<h1>Agenda</h1><p>Please read <strong>this</strong> \
             <a href=\"https://example.test/notes\">note</a>.</p>\
             <ul><li>first</li><li>second</li></ul>",
        );
        assert!(markdown.contains("# Agenda"));
        assert!(markdown.contains("**this**"));
        assert!(markdown.contains("[note](https://example.test/notes)"));
        assert!(markdown.contains("- first"));
        assert!(looks_like_markdown(&markdown, Quote::Markdown));
    }

    #[test]
    fn a_layout_table_unwraps_to_its_content() {
        // What a newsletter is built from: nested tables, no header row.
        let markdown = from_html(
            "<table><tr><td><table><tr><td><p>Release 4.2</p>\
             <p>The scheduler retries.</p></td></tr></table></td></tr></table>",
        );
        assert!(markdown.contains("Release 4.2"));
        assert!(markdown.contains("The scheduler retries."));
        assert!(!markdown.contains('|'));
    }

    #[test]
    fn a_table_with_headers_stays_a_table() {
        let markdown =
            from_html("<table><thead><tr><th>Env</th></tr></thead><tbody><tr><td>prod</td></tr></tbody></table>");
        assert!(markdown.contains("| Env"));
        assert!(markdown.contains("| prod"));
    }

    #[test]
    fn scripts_and_styles_are_dropped_rather_than_quoted() {
        let markdown =
            from_html("<style>p{color:red}</style><p>Hi</p><script>alert(1)</script>");
        assert_eq!(markdown.trim(), "Hi");
    }

    #[test]
    fn an_empty_spacer_block_is_one_paragraph_gap() {
        for html in [
            "<div>Line</div><div><br></div><div>Second line</div><div><br></div><div>Third line</div>",
            "<p>Line</p>\n<p>&nbsp;</p>\n<p>Second line</p>\n<p>&nbsp;</p>\n<p>Third line</p>",
            "<p>Line<br></p><p><br></p><p>Second line<br></p><p><br></p><p>Third line</p>",
        ] {
            let markdown = from_html(html);
            let lines: Vec<&str> = markdown.lines().map(str::trim_end).collect();
            assert_eq!(lines, ["Line", "", "Second line", "", "Third line"], "{html}");
        }
    }

    #[test]
    fn a_code_block_keeps_its_blank_lines() {
        let markdown = from_html("<p>Before</p><pre><code>a\n\n\n\nb</code></pre>");
        assert!(markdown.contains("a\n\n\n\nb"), "{markdown:?}");
    }

    #[test]
    fn an_inlined_image_is_quoted_as_its_alt_text() {
        // `extract_bodies` turns a cid: image into a data: URI; quoting the
        // URI itself would paste the whole picture into the composer.
        let inlined = attributes(&[("src", "data:image/png;base64,AAAA"), ("alt", "Q3 chart")]);
        assert_eq!(image_markdown(&inlined), Some("Q3 chart".to_string()));

        let unnamed = attributes(&[("src", "data:image/png;base64,AAAA")]);
        assert_eq!(image_markdown(&unnamed), None);

        let referenced = attributes(&[("src", "cid:part1"), ("alt", "logo")]);
        assert_eq!(image_markdown(&referenced), Some("logo".to_string()));

        for address in ["cid:image001.png@01DD5660.E4B32DE0", "data:image/png;base64,AAAA"] {
            let outlook = attributes(&[("src", "data:image/png;base64,AAAA"), ("alt", address)]);
            assert_eq!(image_markdown(&outlook), None, "{address}");
        }
    }

    #[test]
    fn a_link_to_a_data_uri_is_quoted_as_its_text() {
        let markdown = from_html(
            "<p>See <a href=\"data:image/png;base64,AAAA\">the chart</a> and \
             <a href=\"https://example.test/x\">the page</a>.</p>",
        );
        assert!(!markdown.contains("data:"), "{markdown:?}");
        assert!(markdown.contains("See the chart and [the page](https://example.test/x)."), "{markdown:?}");
    }

    #[test]
    fn a_data_uri_spelled_out_in_text_is_dropped_with_its_brackets() {
        let text = "Hi,\n[data:image/png;base64,iVBORw0KGgo+/A==]\nchart: data:image/jpeg;name=a.jpg;base64,QUJD done\n\
                    <DATA:image/gif;base64,R0lG>";
        assert_eq!(without_data_uris(text), "Hi,\n\nchart:  done\n");
    }

    #[test]
    fn a_data_uri_written_as_html_text_leaves_no_base64_behind() {
        let markdown = from_html("<p>before</p><p>data:image/png;base64,iVBOR+w0/K_Gg==</p><p>after</p>");
        let stripped = without_data_uris(&markdown);
        assert!(!stripped.contains("iVBOR") && !stripped.contains("Gg=="), "{markdown:?} -> {stripped:?}");
        assert!(stripped.contains("before") && stripped.contains("after"), "{stripped:?}");
    }

    #[test]
    fn text_that_only_mentions_data_is_left_alone() {
        for text in [
            "metadata:image/png;base64,AAAA",
            "data: see below",
            "data:text/plain,hello",
            "data:image/png;base64,",
            "the data:, all of it",
        ] {
            assert_eq!(without_data_uris(text), text);
        }
    }

    #[test]
    fn a_picture_keeps_the_size_the_sender_gave_it() {
        let sized = attributes(&[
            ("src", "https://example.test/chart.png"),
            ("alt", "Q3 chart"),
            ("width", "600"),
            ("height", "180"),
            ("style", "border:1px solid #ccc"),
        ]);
        assert_eq!(
            image_markdown(&sized),
            Some(
                "<img src=\"https://example.test/chart.png\" alt=\"Q3 chart\" \
                 width=\"600\" height=\"180\" style=\"border:1px solid #ccc\">"
                    .to_string()
            )
        );
        assert!(image_source_is_addressable("HTTPS://example.test/a.png"));
        assert!(!image_source_is_addressable("https:/"));
    }

    #[test]
    fn a_body_carrying_a_picture_leaves_as_html() {
        // Otherwise the reply is sent as text and the tag arrives as the
        // characters it is written with.
        let quoted = from_html("<p>Chart:</p><img src=\"https://example.test/c.png\" width=\"600\">");
        assert!(looks_like_markdown(&quoted, Quote::Markdown));
        // An address in angle brackets is not markup.
        assert!(!looks_like_markdown("write to Anna <anna@example.test> about it", Quote::Markdown));
    }

    #[test]
    fn a_picture_survives_the_whole_round_trip_at_its_own_size() {
        let original = "<p>Chart:</p><img src=\"https://example.test/chart.png\" \
                        alt=\"Q3 chart\" width=\"600\" height=\"180\">";
        let sent = to_html(&from_html(original), Quote::Markdown);
        assert!(sent.contains("src=\"https://example.test/chart.png\""));
        assert!(sent.contains("width=\"600\""));
        assert!(sent.contains("height=\"180\""));
    }

    #[test]
    fn a_one_pixel_image_stays_one_pixel() {
        // Stripped of its size a tracking pixel stops being invisible and
        // becomes a broken-image icon in the middle of the quote.
        let pixel = attributes(&[
            ("src", "https://track.example.test/o.gif"),
            ("width", "1"),
            ("height", "1"),
            ("alt", ""),
        ]);
        let tag = image_markdown(&pixel).expect("the tag is kept");
        assert!(tag.contains("width=\"1\"") && tag.contains("height=\"1\""));
    }

    #[test]
    fn a_kept_tag_is_one_line_and_written_back_as_markup() {
        // The quote puts `> ` in front of every line, so a tag split over
        // two of them would be split by the quoting; and the parser handed
        // the values over decoded, so they have to be re-escaped.
        let awkward = attributes(&[
            ("src", "https://example.test/a.png?x=1&y=2"),
            ("alt", "a\nb"),
            ("title", "he said \"hi\""),
        ]);
        let tag = image_markdown(&awkward).expect("the tag is kept");
        assert!(!tag.contains('\n'));
        assert!(tag.contains("x=1&amp;y=2"));
        assert!(tag.contains("alt=\"a b\""));
        assert!(tag.contains("title=\"he said &quot;hi&quot;\""));
    }

    #[test]
    fn html_a_message_cannot_be_parsed_from_yields_no_markdown() {
        assert_eq!(from_html("").trim(), "");
    }

    #[test]
    fn an_unquoted_line_under_a_quote_renders_outside_it() {
        for quote in [Quote::Markdown, Quote::Literal] {
            let html = to_html("> quoted\nreply", quote);
            let reply = html.find("reply").expect("reply");
            let closed = html.find("</blockquote>").expect("quote");
            assert!(closed < reply, "{quote:?}: {html}");
        }
    }

    #[test]
    fn quoted_lines_in_a_row_stay_one_quote() {
        let html = to_html("> one\n> two\nreply", Quote::Markdown);
        assert_eq!(html.matches("<blockquote>").count(), 1, "{html}");
        assert!(html.contains("one<br />\ntwo"), "{html}");
    }

    #[test]
    fn a_fenced_block_keeps_its_quote_marks_and_lines() {
        let html = to_html("```\n> quoted\ncode\n```", Quote::Markdown);
        assert!(html.contains("&gt; quoted\ncode\n</code>"), "{html}");
    }

    #[test]
    fn a_reply_under_a_quote_keeps_its_line_marker() {
        let page = to_html_traced("> quoted\nreply\nmore", Quote::Markdown);
        let reply = marker_at(&page, 1).expect("reply");
        let more = marker_at(&page, 2).expect("more");
        assert!(page.find("</blockquote>").expect("quote") < reply);
        assert!(reply < page.find("reply").unwrap() && page.find("reply").unwrap() < more);
    }
}

