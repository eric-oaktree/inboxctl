//! Asking an account's two servers whether they answer, before the account
//! is written to the settings file.
//!
//! The Connection Wizard collects a host, a port, a security setting and a
//! password, and every one of them is something a provider's help page can
//! be wrong about. Opening both conversations and stopping after the login
//! is what turns "it does not work" into a line naming the half that
//! refused and what it said.
//!
//! This runs on a thread of its own: it opens sockets and waits on them,
//! and the window has frames to draw meanwhile.

use crate::content::email::{Account, Protocol};

/// What both halves said. `Ok` carries the line to show for a pair that
/// answered; `Err` the one that did not, named.
pub fn check(account: &Account) -> Result<String, String> {
    check_incoming(account)
        .map_err(|reason| format!("Incoming ({}): {reason}", account.incoming.host))?;
    check_outgoing(account)
        .map_err(|reason| format!("Outgoing ({}): {reason}", account.outgoing.host))?;
    Ok(crate::labels::connection_check::CONNECTION_TEST_PASSED.to_string())
}

fn check_incoming(account: &Account) -> Result<String, String> {
    match account.incoming.protocol {
        Protocol::Imap => {
            crate::protocol::imap_client::connect(account)
                .map(|_| "IMAP".to_string())
                .map_err(|error| crate::protocol::imap_client::describe_error(error.as_ref()))
        }
        Protocol::Jmap => crate::protocol::jmap_client::connect(account)
            .map(|_| "JMAP".to_string())
            .map_err(|error| error.to_string()),
        Protocol::Pop3 => crate::protocol::pop3_client::connect(account)
            .map(|_| "POP3".to_string())
            .map_err(|error| error.to_string()),
        Protocol::Smtp => Err(crate::labels::connection_check::SELECT_IMAP_JMAP_OR_POP_INCOMING.to_string()),
    }
}

fn check_outgoing(account: &Account) -> Result<(), String> {
    crate::protocol::smtp_client::check(&account.outgoing).map_err(|error| error.to_string())
}
