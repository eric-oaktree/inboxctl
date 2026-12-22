//! Drafts an agent asked to send, waiting for the reader.
//!
//! The MCP server's `send_drafts` puts drafts in a folder of the store's
//! own and sends nothing. The reader looks them over there, deletes what
//! should not go, and presses Send Drafts, which hands the rest to the
//! outbox.

use std::error::Error;

use crate::content::email::Account;
use crate::content::markdown::Quote;
use crate::content::mime::{Envelope, Format, Letter};
use crate::store::{EmailStore, ShownMessage};

/// The store's own folder the drafts wait in.
pub const FOLDER: &str = "MCP Send";

/// What [`queue`] did with the drafts it was given.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Queued {
    /// How many went to the outbox.
    pub letters: usize,
    /// Subject and reason of each draft that stayed in [`FOLDER`].
    pub refused: Vec<(String, String)>,
}

/// Puts the draft `id` in [`FOLDER`]. The error is why it cannot be sent,
/// and leaves the draft where it was.
pub fn file(store: &mut EmailStore, accounts: &[Account], id: i64) -> Result<(), Box<dyn Error>> {
    let message = store.get_message(id)?.ok_or(crate::labels::mcp_send::NOT_READABLE)?;
    let (account, _) = route(accounts, &message)?;
    if message.imap_folder.as_deref() == Some(FOLDER) {
        return Ok(());
    }
    let raw = store.raw_message(id)?.ok_or(crate::labels::mcp_send::NOT_READABLE)?;
    store.save_draft(&account.name, FOLDER, &raw, Some(id))?;
    Ok(())
}

/// Moves the drafts `ids` names from [`FOLDER`] to the outbox, each dated
/// `date`. An id that no longer names a draft there is passed over. A
/// draft that cannot be sent stays and does not hold up the rest.
pub fn queue(store: &mut EmailStore, accounts: &[Account], ids: &[i64], date: &str) -> Result<Queued, Box<dyn Error>> {
    let mut queued = Queued::default();
    for id in store.local_drafts_in(FOLDER)? {
        if !ids.contains(&id) {
            continue;
        }
        let Some(message) = store.get_message(id)? else { continue };
        match send(store, accounts, &message, date) {
            Ok(()) => queued.letters += 1,
            Err(error) => queued.refused.push((message.subject, error.to_string())),
        }
    }
    store.drop_folder_if_empty(FOLDER)?;
    Ok(queued)
}

fn send(store: &mut EmailStore, accounts: &[Account], message: &ShownMessage, date: &str) -> Result<(), Box<dyn Error>> {
    let (account, envelope) = route(accounts, message)?;
    let draft = store.raw_message(message.id)?.ok_or(crate::labels::mcp_send::NOT_READABLE)?;
    let raw = crate::content::mime::outgoing(&draft, date);
    store.enqueue_outbox(&account.name, super::outbox::OUTBOX_FOLDER, &envelope, &raw, Some(message.id))?;
    Ok(())
}

/// The account a draft goes out through and the addresses it goes to.
fn route<'a>(accounts: &'a [Account], message: &ShownMessage) -> Result<(&'a Account, Envelope), String> {
    let letter = Letter {
        from: message.from_addr.clone(),
        to: message.to_addrs.clone(),
        subject: String::new(),
        extra: vec![("Cc".to_string(), message.cc_addrs.clone())],
        in_reply_to: None,
        references: None,
        body: String::new(),
        quote: Quote::Markdown,
        format: Format::default(),
        attachments: Vec::new(),
    };
    let envelope = letter.envelope().map_err(|reason| format!("{reason}."))?;
    let account = super::outbox::sending_account(accounts, &envelope.sender)?;
    Ok((account, envelope))
}
