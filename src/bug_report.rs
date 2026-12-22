//! The bug report `? B` opens: a message to the maintainers with the
//! facts a report needs and nobody remembers to include. Everything in
//! it is a count, a version or a setting; no address, subject, folder
//! name or rule text leaves the machine.
//!
//! The facts are gathered by the window, which holds the store and the
//! settings, and rendered here so the text can be checked without either.

use std::fmt::Write;

/// Where a report goes.
pub const ADDRESS: &str = "hello@inboxctl.com";

/// The subject every report opens with.
pub const SUBJECT: &str = "Bug Report";

/// What a report says about the copy that sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub version: String,
    /// `macos`, `linux`, `windows`: what the build was made for.
    pub os: String,
    pub arch: String,
    /// The operating system's own release number, when it can be read.
    pub os_version: Option<String>,
    pub accounts: usize,
    pub accounts_enabled: usize,
    /// How many accounts fetch mail by each protocol, spelled as the
    /// settings spell it, in the order the accounts are listed.
    pub protocols: Vec<(String, usize)>,
    pub identities: usize,
    /// The store's counts, or the error that stopped them being read.
    pub messages: Result<u64, String>,
    pub folders: Result<usize, String>,
    pub tags: Result<usize, String>,
    /// The store file's size in bytes, when the file can be measured.
    pub store_bytes: Option<u64>,
    /// The rule count, or the parse error that stopped it being counted.
    pub message_rules: Result<usize, String>,
    pub display_rules: usize,
    pub address_lists: usize,
    pub keymap: String,
    /// The `editor` key as written, `None` for the built-in editor.
    pub editor: Option<String>,
    /// Whether the process was barred from the network at startup.
    pub offline: bool,
}

/// The body the composer opens with: room for the report at the top, the
/// facts under a rule below it.
pub fn body(facts: &Facts) -> String {
    let mut text = String::new();
    text.push_str("What happened:\n\n\n");
    text.push_str("What was expected:\n\n\n");
    text.push_str("Steps that lead to it:\n\n\n");
    text.push_str("---\n\n");
    text.push_str("## About this copy\n\n");
    text.push_str(&facts_markdown(facts));
    text
}

/// The facts as a Markdown list, one line each.
pub fn facts_markdown(facts: &Facts) -> String {
    let mut lines = Vec::new();
    let mut line = |name: &str, value: String| lines.push(format!("- {name}: {value}"));
    line("version", facts.version.clone());
    let os = match &facts.os_version {
        Some(release) => format!("{} {} ({})", facts.os, release, facts.arch),
        None => format!("{} ({})", facts.os, facts.arch),
    };
    line("system", os);
    let mut accounts = format!("{}, {} enabled", facts.accounts, facts.accounts_enabled);
    if !facts.protocols.is_empty() {
        let by_protocol: Vec<String> = facts
            .protocols
            .iter()
            .map(|(protocol, count)| format!("{count} {protocol}"))
            .collect();
        let _ = write!(accounts, " ({})", by_protocol.join(", "));
    }
    line("accounts", accounts);
    line("identities", facts.identities.to_string());
    let mut store = format!(
        "{} messages, {} folders, {} tags",
        counted(&facts.messages),
        counted(&facts.folders),
        counted(&facts.tags)
    );
    if let Some(bytes) = facts.store_bytes {
        let _ = write!(store, ", {} MB", bytes / 1_000_000);
    }
    line("store", store);
    line(
        "rules",
        format!(
            "{} message, {} display, {} address lists",
            counted(&facts.message_rules),
            facts.display_rules,
            facts.address_lists
        ),
    );
    line("keymap", facts.keymap.clone());
    line("editor", facts.editor.clone().unwrap_or_else(|| "built-in".to_string()));
    if facts.offline {
        line("network", "offline".to_string());
    }
    lines.join("\n") + "\n"
}

/// A count, or what stopped it: a store that would not open is itself
/// something the report should say.
fn counted<N: std::fmt::Display>(result: &Result<N, String>) -> String {
    match result {
        Ok(count) => count.to_string(),
        Err(error) => format!("not counted ({error})"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Facts, body, facts_markdown};

    fn facts() -> Facts {
        Facts {
            version: "1.2.3".to_string(),
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
            os_version: Some("15.6".to_string()),
            accounts: 3,
            accounts_enabled: 2,
            protocols: vec![("imap".to_string(), 2), ("jmap".to_string(), 1)],
            identities: 4,
            messages: Ok(12_345),
            folders: Ok(21),
            tags: Ok(3),
            store_bytes: Some(734_003_200),
            message_rules: Ok(17),
            display_rules: 5,
            address_lists: 2,
            keymap: "vim".to_string(),
            editor: None,
            offline: false,
        }
    }

    #[test]
    fn every_fact_is_on_a_line_of_its_own() {
        let markdown = facts_markdown(&facts());
        for expected in [
            "- version: 1.2.3",
            "- system: macos 15.6 (aarch64)",
            "- accounts: 3, 2 enabled (2 imap, 1 jmap)",
            "- identities: 4",
            "- store: 12345 messages, 21 folders, 3 tags, 734 MB",
            "- rules: 17 message, 5 display, 2 address lists",
            "- keymap: vim",
            "- editor: built-in",
        ] {
            assert!(markdown.lines().any(|line| line == expected), "{expected:?} missing from\n{markdown}");
        }
        assert!(!markdown.contains("network"), "an online copy says nothing about the network");
    }

    #[test]
    fn what_could_not_be_read_says_so_instead_of_vanishing() {
        let facts = Facts {
            os_version: None,
            messages: Err("database is locked".to_string()),
            message_rules: Err("line 3: unknown action".to_string()),
            store_bytes: None,
            editor: Some("nvim".to_string()),
            offline: true,
            ..facts()
        };
        let markdown = facts_markdown(&facts);
        assert!(markdown.contains("- system: macos (aarch64)\n"));
        assert!(markdown.contains("- store: not counted (database is locked) messages, 21 folders, 3 tags\n"));
        assert!(markdown.contains("- rules: not counted (line 3: unknown action) message, 5 display, 2 address lists\n"));
        assert!(markdown.contains("- editor: nvim\n"));
        assert!(markdown.contains("- network: offline\n"));
    }

    #[test]
    fn the_body_leaves_room_for_the_report_above_the_facts() {
        let body = body(&facts());
        let rule = body.find("\n---\n").expect("a rule separates the report from the facts");
        let facts_at = body.find("- version: 1.2.3").expect("the facts are in the body");
        assert!(rule < facts_at, "the facts sit under the rule");
        assert!(body.starts_with("What happened:\n\n"), "the report opens on the first question");
    }
}
