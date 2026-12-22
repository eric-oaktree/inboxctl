//! A message as the window and the store speak of it: folders, headers, mailboxes, parts.

use super::*;

/// The role a server gives one of its folders, as RFC 6154 SPECIAL-USE
/// names it in a LIST reply. Gmail's `[Gmail]/All Mail` carries `\\All`,
/// its trash `\\Trash`, and a localized install spells both in its own
/// language, where only the flag identifies them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialUse {
    /// Every message of the account, Gmail's "All Mail".
    All,
    Archive,
    Drafts,
    /// The server's own flagged-mail view.
    Flagged,
    Junk,
    Sent,
    Trash,
}

impl SpecialUse {
    /// The attribute as a LIST reply spells it, backslash included.
    pub fn attribute(self) -> &'static str {
        match self {
            SpecialUse::All => "\\All",
            SpecialUse::Archive => "\\Archive",
            SpecialUse::Drafts => "\\Drafts",
            SpecialUse::Flagged => "\\Flagged",
            SpecialUse::Junk => "\\Junk",
            SpecialUse::Sent => "\\Sent",
            SpecialUse::Trash => "\\Trash",
        }
    }

    /// How the role is written in the store.
    pub fn as_str(self) -> &'static str {
        self.attribute().trim_start_matches('\\')
    }

    /// Reads one LIST name attribute, with or without its leading
    /// backslash. Case is the server's to choose. Anything else is a
    /// folder with no declared role.
    pub fn parse(attribute: &str) -> Option<Self> {
        let name = attribute.trim_start_matches('\\');
        [
            SpecialUse::All,
            SpecialUse::Archive,
            SpecialUse::Drafts,
            SpecialUse::Flagged,
            SpecialUse::Junk,
            SpecialUse::Sent,
            SpecialUse::Trash,
        ]
        .into_iter()
        .find(|role| role.as_str().eq_ignore_ascii_case(name))
    }
}

/// A display name paired with an address, as in `Jane Doe <jane@example.com>`.
///
/// The config file writes one either way round: as the string a mail
/// header carries it in, or as a table naming the two parts. The string
/// form is what the reader would type into a To field, so it is the one
/// the examples use; the table form is there for a display name holding
/// the angle brackets the string form reads as punctuation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub name: Option<String>,
    pub address: EmailAddress,
}

impl Mailbox {
    /// Reads `Jane Doe <jane@example.com>`, `<jane@example.com>` or a bare
    /// address. Nothing is validated beyond the shape: an address the
    /// server rejects is the server's to reject.
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        match (text.rfind('<'), text.ends_with('>')) {
            (Some(open), true) => {
                let name = text[..open].trim().trim_matches('"').trim();
                let address = text[open + 1..text.len() - 1].trim();
                Mailbox {
                    name: (!name.is_empty()).then(|| name.to_string()),
                    address: EmailAddress(address.to_string()),
                }
            }
            _ => Mailbox { name: None, address: EmailAddress(text.to_string()) },
        }
    }
}

impl<'de> Deserialize<'de> for Mailbox {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Parts {
            #[serde(default)]
            name: Option<String>,
            address: EmailAddress,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Header(String),
            Parts(Parts),
        }
        Ok(match Written::deserialize(deserializer)? {
            Written::Header(text) => Mailbox::parse(&text),
            Written::Parts(parts) => Mailbox { name: parts.name, address: parts.address },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
pub struct EmailAddress(pub String);

