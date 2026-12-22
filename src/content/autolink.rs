//! Bare addresses in Markdown text become links, as GitHub renders them:
//! `https://example.com/x`, `www.example.com` and `who@example.com`
//! written with no brackets around them. CommonMark leaves those as text,
//! and a mail whose addresses do not click is a mail the reader copies
//! from by hand.
//!
//! The rules are GitHub's: an address starts the text or follows
//! whitespace, `*`, `_`, `~` or `(`; it runs to the next whitespace or
//! `<`; and the punctuation a sentence hangs on it — a closing period, a
//! comma, an unbalanced `)` — is left outside the link.

use pulldown_cmark::{CowStr, Event, LinkType, Tag, TagEnd};

/// The events with every bare address in ordinary text wrapped in a link.
/// Text already inside a link or an image, and the text of a code block,
/// is left as it is. Adjacent text events are joined first, so an address
/// the parser split at a `_` or an entity is seen whole.
pub fn linked<'a>(events: impl IntoIterator<Item = Event<'a>>) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut pending = String::new();
    let mut held = 0usize;
    for event in events {
        if let Event::Text(text) = &event {
            pending.push_str(text);
            continue;
        }
        flush(&mut out, &mut pending, held == 0);
        match &event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => held += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => {
                held = held.saturating_sub(1);
            }
            _ => {}
        }
        out.push(event);
    }
    flush(&mut out, &mut pending, held == 0);
    out
}

/// Pushes the joined text, split around its addresses when `link` is on.
fn flush<'a>(out: &mut Vec<Event<'a>>, pending: &mut String, link: bool) {
    if pending.is_empty() {
        return;
    }
    let text = std::mem::take(pending);
    if !link {
        out.push(Event::Text(text.into()));
        return;
    }
    let mut rest = text.as_str();
    while let Some(found) = find(rest) {
        if found.start > 0 {
            out.push(Event::Text(owned(&rest[..found.start])));
        }
        let shown = &rest[found.start..found.end];
        out.push(Event::Start(Tag::Link {
            link_type: LinkType::Autolink,
            dest_url: found.destination.into(),
            title: CowStr::Borrowed(""),
            id: CowStr::Borrowed(""),
        }));
        out.push(Event::Text(owned(shown)));
        out.push(Event::End(TagEnd::Link));
        rest = &rest[found.end..];
    }
    if !rest.is_empty() {
        out.push(Event::Text(owned(rest)));
    }
}

fn owned<'a>(text: &str) -> CowStr<'a> {
    CowStr::Boxed(text.into())
}

/// An address found in a run of text: its byte span, and where the link
/// points — the text itself, or `http://` and `mailto:` put in front of
/// what was written without a scheme.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    start: usize,
    end: usize,
    destination: String,
}

/// The first address in `text`, if any.
fn find(text: &str) -> Option<Found> {
    let mut previous: Option<char> = None;
    for (start, c) in text.char_indices() {
        let opens =
            previous.is_none_or(|p| p.is_whitespace() || matches!(p, '*' | '_' | '~' | '('));
        previous = Some(c);
        if !opens {
            continue;
        }
        let rest = &text[start..];
        if let Some(found) = web(rest, start).or_else(|| mail(rest, start)) {
            return Some(found);
        }
    }
    None
}

/// A `http://`, `https://` or `www.` address at the start of `rest`.
fn web(rest: &str, start: usize) -> Option<Found> {
    let scheme = ["http://", "https://", "www."].into_iter().find(|scheme| {
        rest.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    })?;
    let after = if scheme == "www." { 0 } else { scheme.len() };
    let run = rest
        .find(|c: char| c.is_whitespace() || c == '<')
        .unwrap_or(rest.len());
    let end = trimmed(&rest[..run]);
    let body = &rest[after..end];
    let domain = &body[..body.find(['/', '?', '#']).unwrap_or(body.len())];
    if !is_domain(domain) {
        return None;
    }
    let shown = &rest[..end];
    let destination = if after == 0 {
        format!("http://{shown}")
    } else {
        shown.to_string()
    };
    Some(Found {
        start,
        end: start + end,
        destination,
    })
}

/// A `who@example.com` address at the start of `rest`.
fn mail(rest: &str, start: usize) -> Option<Found> {
    let local = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c)))
        .filter(|&at| at > 0)?;
    if !rest[local..].starts_with('@') {
        return None;
    }
    let domain_start = local + 1;
    let domain_run = rest[domain_start..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .unwrap_or(rest.len() - domain_start);
    let domain = rest[domain_start..domain_start + domain_run].trim_end_matches(['.', '-', '_']);
    if domain.is_empty() || !domain.contains('.') || !is_domain(domain) {
        return None;
    }
    let end = domain_start + domain.len();
    let shown = &rest[..end];
    Some(Found {
        start,
        end: start + end,
        destination: format!("mailto:{shown}"),
    })
}

/// Segments of letters, digits, `_` and `-` joined by periods, with at
/// least one period and no `_` in the last two segments.
fn is_domain(domain: &str) -> bool {
    let segments: Vec<&str> = domain.split('.').collect();
    segments.len() >= 2
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        })
        && segments[segments.len() - 2..]
            .iter()
            .all(|segment| !segment.contains('_'))
}

/// Where the address ends once the punctuation a sentence hangs on it is
/// taken off: trailing `?!.,:*_~`, a `)` with no `(` to match it, and an
/// entity such as `&amp;` that the text's own escaping left at the end.
fn trimmed(candidate: &str) -> usize {
    let mut end = candidate.len();
    loop {
        let so_far = &candidate[..end];
        let Some(last) = so_far.chars().next_back() else {
            return 0;
        };
        match last {
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' => end -= 1,
            ')' if so_far.matches(')').count() > so_far.matches('(').count() => end -= 1,
            ';' => match so_far.rfind('&') {
                Some(amp)
                    if amp + 1 < end - 1
                        && so_far[amp + 1..end - 1]
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric()) =>
                {
                    end = amp;
                }
                _ => return end,
            },
            _ => return end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Option<(&str, String)> {
        find(text).map(|f| (&text[f.start..f.end], f.destination))
    }

    #[test]
    fn a_scheme_address_links_to_itself_and_a_www_address_gets_a_scheme() {
        assert_eq!(
            found("see https://example.com/a_b?x=1&y=2#top now"),
            Some((
                "https://example.com/a_b?x=1&y=2#top",
                "https://example.com/a_b?x=1&y=2#top".into()
            ))
        );
        assert_eq!(
            found("www.example.com/x"),
            Some(("www.example.com/x", "http://www.example.com/x".into()))
        );
    }

    #[test]
    fn sentence_punctuation_stays_outside_the_link() {
        assert_eq!(
            found("(https://example.com/a).").map(|f| f.0),
            Some("https://example.com/a")
        );
        assert_eq!(
            found("https://example.com/a_(b)").map(|f| f.0),
            Some("https://example.com/a_(b)")
        );
        assert_eq!(
            found("https://example.com/a_(b)),").map(|f| f.0),
            Some("https://example.com/a_(b)")
        );
        assert_eq!(
            found("https://example.com/?q=1&amp;").map(|f| f.0),
            Some("https://example.com/?q=1")
        );
        assert_eq!(
            found("Read https://example.com?").map(|f| f.0),
            Some("https://example.com")
        );
    }

    #[test]
    fn an_address_needs_a_domain_and_a_free_start() {
        assert_eq!(found("https://localhost/x"), None);
        assert_eq!(found("xhttps://example.com"), None);
        assert_eq!(found("http://"), None);
        assert_eq!(found("www.a_b.com"), None);
        assert_eq!(
            found("*https://example.com*").map(|f| f.0),
            Some("https://example.com")
        );
    }

    #[test]
    fn a_mail_address_links_with_mailto() {
        assert_eq!(
            found("write who.me+x@example.co.uk."),
            Some((
                "who.me+x@example.co.uk",
                "mailto:who.me+x@example.co.uk".into()
            ))
        );
        assert_eq!(found("@example.com"), None);
        assert_eq!(found("who@example"), None);
        assert_eq!(
            found("who@example.com-").map(|f| f.0),
            Some("who@example.com")
        );
    }

    #[test]
    fn text_with_multibyte_letters_near_a_word_start_is_scanned_without_panic() {
        for text in [
            "Wysłano",
            "Pozdrawiam, Przemysław",
            "łódź",
            "ww€",
            "httł",
            "who@ł.pl",
            "[h]( ł",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
        assert_eq!(
            found("zażółć https://example.com/ł").map(|f| f.0),
            Some("https://example.com/ł")
        );
    }

    #[test]
    fn the_first_address_wins_and_scanning_goes_on_after_it() {
        let text = "a https://one.example b www.two.example c";
        let first = find(text).unwrap();
        assert_eq!(&text[first.start..first.end], "https://one.example");
        assert_eq!(
            found(&text[first.end..]).map(|f| f.0),
            Some("www.two.example")
        );
    }
}
