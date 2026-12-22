//! `inboxctl://` URLs: what one names, read from its text. The platform
//! hands the text over (`platform::links`); `App::open_link` acts on it.
//!
//! - `inboxctl://message/<id>`: a stored message by its row id, or by its
//!   Message-ID with or without the angle brackets.
//! - `inboxctl://folder/<account>`: an account's mail.
//! - `inboxctl://folder/<account>/<path>`: one of its folders. The path
//!   runs to the end, slashes included.
//! - `inboxctl://search/<query>`: the list on a query.
//!
//! Each part is percent-decoded after the split, so `%2F` keeps a slash in
//! an account name.

/// The scheme the bundle registers.
pub(crate) const SCHEME: &str = "inboxctl";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Message(MessageRef),
    Folder { account: String, path: Option<String> },
    Search(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MessageRef {
    Row(i64),
    MessageId(String),
}

/// What the URL names, or `None` when it is not an `inboxctl://` URL or
/// names nothing this build opens.
pub(crate) fn parse(url: &str) -> Option<Link> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    let rest = rest.split_once('#').map_or(rest, |(head, _)| head);
    let (kind, value) = rest.split_once('/').unwrap_or((rest, ""));
    let value = value.trim_end_matches('/');
    match kind.to_ascii_lowercase().as_str() {
        "message" => {
            let id = decode(value);
            let id = id.trim();
            if id.is_empty() {
                return None;
            }
            Some(Link::Message(match id.parse::<i64>() {
                Ok(row) => MessageRef::Row(row),
                Err(_) => MessageRef::MessageId(id.to_string()),
            }))
        }
        "folder" => {
            let (account, path) = value.split_once('/').map_or((value, None), |(a, p)| (a, Some(p)));
            let account = decode(account);
            if account.is_empty() {
                return None;
            }
            let path = path.map(decode).filter(|path| !path.is_empty());
            Some(Link::Folder { account, path })
        }
        "search" => {
            let query = decode(value);
            (!query.trim().is_empty()).then_some(Link::Search(query))
        }
        _ => None,
    }
}

fn decode(text: &str) -> String {
    crate::gui::webview::percent_decode(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes every byte, so any text survives the trip.
    fn encode(text: &str) -> String {
        text.bytes().map(|byte| format!("%{byte:02X}")).collect()
    }

    #[test]
    fn any_folder_survives_encoding_in_a_url() {
        let names = ["Work", "a/b", "ünï cödé", "100%", "x#y", " "];
        let paths = ["INBOX", "Archive/2024/Q1", "INBOX.Sent", "Ä%20/", "a#b"];
        for account in names.iter().filter(|name| !name.trim().is_empty()) {
            for path in paths {
                let url = format!("{SCHEME}://folder/{}/{}", encode(account), encode(path));
                assert_eq!(
                    parse(&url),
                    Some(Link::Folder { account: account.to_string(), path: Some(path.to_string()) }),
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn a_folder_path_keeps_its_slashes_unencoded() {
        assert_eq!(
            parse("inboxctl://folder/Work/Archive/2024"),
            Some(Link::Folder { account: "Work".into(), path: Some("Archive/2024".into()) })
        );
        assert_eq!(parse("inboxctl://folder/Work/"), Some(Link::Folder { account: "Work".into(), path: None }));
    }

    #[test]
    fn a_message_is_a_row_id_or_a_message_id() {
        assert_eq!(parse("inboxctl://message/42"), Some(Link::Message(MessageRef::Row(42))));
        assert_eq!(
            parse("INBOXCTL://Message/%3Cabc%40example.com%3E"),
            Some(Link::Message(MessageRef::MessageId("<abc@example.com>".into())))
        );
        assert_eq!(
            parse("inboxctl://message/abc@example.com"),
            Some(Link::Message(MessageRef::MessageId("abc@example.com".into())))
        );
    }

    #[test]
    fn a_search_keeps_the_whole_query() {
        let query = "from:anna subject:\"q1 / q2\" is:unread #x";
        assert_eq!(
            parse(&format!("inboxctl://search/{}", encode(query))),
            Some(Link::Search(query.into()))
        );
    }

    #[test]
    fn urls_that_name_nothing_open_nothing() {
        for url in [
            "",
            "inboxctl:",
            "inboxctl://",
            "inboxctl://message/",
            "inboxctl://folder/",
            "inboxctl://search/%20",
            "inboxctl://compose/x",
            "mailto://folder/Work",
            "https://message/1",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }
}
