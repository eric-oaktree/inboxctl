//! The text of the Message details view (`o d m`): what the store holds and
//! what the program works out about one message, one fact to a line.

use crate::content::email::{Account, MessageFlags};
use crate::labels::details as lb;
use crate::rules::display_rules::{BodyFormat, Rewrite};
use crate::store::{MessageDetails, TagOwner};

/// Which of the reader's own addresses a message involves.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recognized {
    /// The message's account is in the configuration.
    pub configured: bool,
    /// Each To or Cc address that is one of the reader's, as the identity
    /// or account that owns it.
    pub addressed: Vec<String>,
    /// The accounts that send as the From address.
    pub sent_by: Vec<String>,
    /// The identity a reply opens on.
    pub reply_as: Option<String>,
}

/// Matches the message's addresses against the configured accounts. The
/// message's own account is asked first, so an address two accounts share
/// is named by the one the message came through.
pub fn recognize(accounts: &[Account], account: &str, from: &str, recipients: &[String]) -> Recognized {
    let mut ordered: Vec<&Account> = accounts.iter().filter(|held| held.name == account).collect();
    ordered.extend(accounts.iter().filter(|held| held.name != account));
    let owner = |address: &str| {
        ordered.iter().find_map(|held| match held.identity_for(address) {
            Some(identity) => Some(format!("{} <{}> ({})", identity.name, identity.from.address.0, held.name)),
            None if held.sends_as(address) => Some(format!("{address} ({}, {})", held.name, lb::ALIAS)),
            None => None,
        })
    };
    let mut addressed: Vec<String> = Vec::new();
    for owned in recipients.iter().filter_map(|address| owner(address)) {
        if !addressed.contains(&owned) {
            addressed.push(owned);
        }
    }
    Recognized {
        configured: accounts.iter().any(|held| held.name == account),
        addressed,
        sent_by: owner(from).into_iter().collect(),
        reply_as: None,
    }
}

/// The whole view, sections in the order a reader tracing a message asks
/// about it: what it is, where it lives, what it belongs to, what the
/// rules made of it, whose it is, and what is still owed to the server.
pub fn text(details: &MessageDetails, recognized: &Recognized, rewrite: Option<&Rewrite>) -> String {
    let mut out = Sheet::default();
    let none = || lb::NONE.to_string();
    let or_none = |value: &Option<String>| value.clone().unwrap_or_else(none);
    let list = |items: Vec<String>| if items.is_empty() { none() } else { items.join(", ") };
    let yes_no = |value: bool| if value { lb::YES } else { lb::NO }.to_string();

    out.section(lb::MESSAGE);
    out.row(lb::ID, details.id.to_string());
    out.row(lb::MESSAGE_ID, or_none(&details.rfc_message_id));
    out.row(lb::IN_REPLY_TO, or_none(&details.in_reply_to));
    out.row(lb::DATE, date(details.date));
    out.row(lb::SIZE, lb::bytes(details.size_bytes));
    out.row(lb::FLAGS, list(flags(details.flags)));
    out.row(lb::RAW_COPY, yes_no(details.has_raw));
    out.row(lb::ATTACHMENTS, details.attachments.to_string());
    if details.queued {
        out.row(lb::OUTBOX, yes_no(true));
    }

    out.section(lb::SERVER);
    out.row(lb::ACCOUNT, details.account.clone());
    let folder = match (&details.imap_folder, &details.folder_role) {
        (Some(folder), Some(role)) => lb::role(folder, role),
        (folder, _) => or_none(folder),
    };
    out.row(lb::FOLDER, folder);
    out.row(lb::UID, details.imap_uid.map_or_else(none, |uid| uid.to_string()));
    out.row(lb::UIDVALIDITY, details.uidvalidity.map_or_else(none, |value| value.to_string()));
    if let Some(server_id) = &details.server_id {
        out.row(lb::SERVER_ID, server_id.clone());
    }
    let copies = details
        .copies
        .iter()
        .map(|copy| format!("{} {}/{}", copy.id, copy.account, copy.folder.as_deref().unwrap_or("")))
        .collect();
    out.row(lb::COPIES, list(copies));

    out.section(lb::THREAD);
    let thread = match details.thread_id {
        Some(thread) => lb::thread(thread, details.thread_size),
        None => lb::not_threaded(details.id),
    };
    out.row(lb::THREAD_ID, thread);
    out.row(lb::PARENT, details.parent_id.map_or_else(none, |id| id.to_string()));
    out.row(lb::REPLIES, list(details.replies.iter().map(i64::to_string).collect()));
    out.row(lb::THREAD_KEYS, list(details.thread_keys.clone()));

    out.section(lb::RULES);
    out.row(lb::FILED_IN, list(details.filed.clone()));
    let tags = details
        .tags
        .iter()
        .map(|(tag, owner)| {
            let owner = match owner {
                TagOwner::Rules => lb::BY_RULES,
                TagOwner::Manual => lb::BY_HAND,
                TagOwner::Removed => lb::REMOVED,
            };
            format!("{tag} ({owner})")
        })
        .collect();
    out.row(lb::TAGS, list(tags));
    let mut display = Vec::new();
    if let Some(rewrite) = rewrite {
        match rewrite.show {
            Some(BodyFormat::Text) => display.push(lb::SHOW_TEXT.to_string()),
            Some(BodyFormat::Html) => display.push(lb::SHOW_HTML.to_string()),
            None => {}
        }
        if rewrite.safe {
            display.push(lb::SAFE.to_string());
        }
        if rewrite.code {
            display.push(lb::CODE.to_string());
        }
    }
    out.row(lb::DISPLAY, list(display));
    out.row(lb::PROGRAMS, list(rewrite.map(|rewrite| rewrite.actions().to_vec()).unwrap_or_default()));

    out.section(lb::IDENTITY);
    out.row(lb::CONFIGURED, yes_no(recognized.configured));
    out.row(lb::ADDRESSED_TO, list(recognized.addressed.clone()));
    out.row(lb::SENT_BY_ME, list(recognized.sent_by.clone()));
    out.row(lb::REPLY_AS, or_none(&recognized.reply_as));
    let sender = details.sender.as_ref().map(|entry| {
        let mut parts = Vec::new();
        if let Some(name) = &entry.name {
            parts.push(name.clone());
        }
        parts.push(lb::seen(entry.seen_count, entry.picked_count));
        if let Some(color) = &entry.color {
            parts.push(color.clone());
        }
        parts.join(", ")
    });
    out.row(lb::SENDER, or_none(&sender));

    out.section(lb::PENDING);
    if details.pending.is_empty() {
        out.line(none());
    }
    for event in &details.pending {
        let mut line = event.kind.clone();
        if let Some(value) = event.value {
            line.push_str(&format!(" = {value}"));
        }
        if let Some(target) = &event.target {
            line.push_str(&format!(" \u{2192} {target}"));
        }
        let mut notes = Vec::new();
        if event.owed {
            notes.push(lb::OWED.to_string());
        }
        if event.disputes > 0 {
            notes.push(lb::disputes(event.disputes));
        }
        if !notes.is_empty() {
            line.push_str(&format!(" ({})", notes.join(", ")));
        }
        out.line(line);
    }
    out.finish()
}

fn flags(flags: MessageFlags) -> Vec<String> {
    let mut out = Vec::new();
    for (set, name) in [
        (flags.seen, lb::SEEN),
        (flags.answered, lb::ANSWERED),
        (flags.flagged, lb::FLAGGED),
        (flags.draft, lb::DRAFT),
        (flags.deleted, lb::DELETED),
    ] {
        if set {
            out.push(name.to_string());
        }
    }
    if flags.flagged && flags.color != 0 {
        out.push(lb::color(flags.color));
    }
    out
}

fn date(seconds: i64) -> String {
    match chrono::DateTime::from_timestamp(seconds, 0) {
        Some(utc) => format!("{} ({seconds})", utc.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %:z")),
        None => seconds.to_string(),
    }
}

/// Sections of `label  value` rows, the labels of each section padded to
/// one width.
#[derive(Default)]
struct Sheet {
    sections: Vec<(String, Rows)>,
}

/// A section's rows: a label, or none for a line of its own, and the value.
type Rows = Vec<(Option<String>, String)>;

impl Sheet {
    fn section(&mut self, title: &str) {
        self.sections.push((title.to_string(), Vec::new()));
    }

    fn row(&mut self, label: &str, value: String) {
        self.rows().push((Some(label.to_string()), value));
    }

    fn line(&mut self, value: String) {
        self.rows().push((None, value));
    }

    fn rows(&mut self) -> &mut Rows {
        &mut self.sections.last_mut().expect("a section is opened first").1
    }

    fn finish(self) -> String {
        let width = self
            .sections
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter_map(|(label, _)| label.as_ref().map(|label| label.chars().count()))
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for (index, (title, rows)) in self.sections.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(title);
            out.push('\n');
            for (label, value) in rows {
                match label {
                    Some(label) => out.push_str(&format!("  {label:<width$}  {value}\n")),
                    None => out.push_str(&format!("  {value}\n")),
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{PendingEvent, StoredCopy};

fn account(name: &str, extra: &str) -> Account {
    let server = "protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
         security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n";
    toml::from_str(&format!(
        "name = \"{name}\"\nemail_address = \"me@{name}.example\"\n{extra}\n\
         [incoming]\n{server}[outgoing]\n{server}"
    ))
    .expect("account should parse")
}

fn accounts() -> Vec<Account> {
    vec![
        account(
            "work",
            "aliases = [\"desk@work.example\"]\n\
             [[identities]]\nname = \"Work\"\nfrom = \"Me <me@work.example>\"\n",
        ),
        account("home", ""),
    ]
}

    fn details() -> MessageDetails {
        MessageDetails {
            id: 7,
            account: "work".into(),
            imap_folder: Some("INBOX".into()),
            folder_role: None,
            imap_uid: Some(42),
            uidvalidity: Some(3),
            server_id: None,
            rfc_message_id: Some("<a@test>".into()),
            in_reply_to: None,
            date: 1_760_000_000,
            flags: MessageFlags { seen: true, flagged: true, color: 2, ..MessageFlags::default() },
            size_bytes: 1000,
            thread_id: Some(5),
            thread_size: 3,
            parent_id: Some(5),
            replies: vec![9],
            thread_keys: vec![],
            filed: vec!["Lists/rust".into()],
            tags: vec![("todo".into(), TagOwner::Manual), ("spam".into(), TagOwner::Removed)],
            copies: vec![StoredCopy { id: 8, account: "work".into(), folder: Some("Archive".into()) }],
            pending: vec![PendingEvent {
                kind: "move".into(),
                value: None,
                target: Some("Archive".into()),
                owed: true,
                disputes: 1,
            }],
            attachments: 0,
            has_raw: true,
            queued: false,
            sender: None,
        }
    }

    #[test]
    fn an_identity_names_the_address_it_owns_and_an_alias_names_its_account() {
        let seen = recognize(
            &accounts(),
            "work",
            "friend@elsewhere.example",
            &["ME@work.example".into(), "desk@work.example".into(), "stranger@x.example".into()],
        );
        assert!(seen.configured);
        assert_eq!(seen.addressed.len(), 2, "{:?}", seen.addressed);
        assert!(seen.addressed[0].starts_with("Work <me@work.example>"), "{:?}", seen.addressed);
        assert!(seen.addressed[1].contains("desk@work.example") && seen.addressed[1].contains("work"));
        assert!(seen.sent_by.is_empty());
    }

    #[test]
    fn a_message_from_one_of_the_readers_addresses_is_sent_by_them() {
        let seen = recognize(&accounts(), "gone", "me@home.example", &[]);
        assert!(!seen.configured, "the message's account is no longer configured");
        assert_eq!(seen.sent_by.len(), 1);
        assert!(seen.sent_by[0].contains("home"), "{:?}", seen.sent_by);
    }

    #[test]
    fn every_label_lines_up_and_every_fact_is_on_its_own_line() {
        let text = text(&details(), &Recognized::default(), None);
        let line_of = |needle: &str| text.lines().find(|line| line.contains(needle)).unwrap_or_default().to_string();
        let column = |needle: &str| line_of(needle).find(needle);
        assert_eq!(column("Lists/rust"), column("<a@test>"), "{text}");
        assert!(line_of("Lists/rust").contains(lb::FILED_IN));
        assert!(line_of("todo").contains("spam"), "tags share a line");
        assert!(line_of("8 work/Archive").contains(lb::COPIES));
        let pending = line_of("\u{2192} Archive");
        assert!(pending.contains(lb::OWED) && pending.starts_with("  move"), "{pending}");
    }

    #[test]
    fn a_message_the_thread_rebuild_has_not_reached_says_so() {
        let mut unthreaded = details();
        unthreaded.thread_id = None;
        let text = text(&unthreaded, &Recognized::default(), None);
        assert!(text.contains(&lb::not_threaded(7)), "{text}");
    }
}
