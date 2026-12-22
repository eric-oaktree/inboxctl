//! Letters waiting for the outgoing server.
//!
//! Send puts a letter in the store's outbox and closes the composer. A
//! worker of its own submits what is due, one letter at a time, and keeps
//! what did not go for another attempt. A letter survives a restart: the
//! queue is in the store, and the worker reads it again when it starts.
//!
//! A failure the server will repeat — a 5xx to the envelope or the
//! message — holds the letter at once. Anything else is tried again later,
//! each wait twice the one before, until [`MAX_ATTEMPTS`] have failed. A
//! held letter stays in the Outbox folder; opening it and sending it again
//! queues it anew.

use std::error::Error;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::content::email::{Account, Protocol};
use crate::content::mime::Envelope;
use crate::store::{EmailStore, QueuedLetter};

/// The store's own folder queued letters list in.
pub const OUTBOX_FOLDER: &str = "Outbox";

/// Failed attempts after which a letter is held.
pub const MAX_ATTEMPTS: u32 = 10;

const FIRST_RETRY: Duration = Duration::from_secs(60);
const LONGEST_RETRY: Duration = Duration::from_secs(60 * 60);

/// How long the worker waits with nothing due. A command wakes it sooner.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// How long to wait after `failures` failed attempts, or `None` once the
/// letter should be held.
pub fn retry_delay(failures: u32) -> Option<Duration> {
    if failures >= MAX_ATTEMPTS {
        return None;
    }
    let doublings = failures.saturating_sub(1).min(16);
    Some((FIRST_RETRY * 2u32.pow(doublings)).min(LONGEST_RETRY))
}

/// The account that sends mail from `sender`, or why none does.
pub fn sending_account<'a>(accounts: &'a [Account], sender: &str) -> Result<&'a Account, String> {
    let account = accounts
        .iter()
        .filter(|account| account.enabled)
        .find(|account| account.sends_as(sender))
        .ok_or_else(|| crate::labels::gui::no_account_sends_as(sender))?;
    if account.outgoing.protocol != Protocol::Smtp {
        return Err(crate::labels::gui::account_has_no_smtp(&account.name, account.outgoing.protocol));
    }
    Ok(account)
}

/// What the window tells the worker.
#[derive(Debug)]
pub enum Command {
    /// A letter was queued: look at the outbox now.
    Wake,
    /// The configuration changed.
    Accounts(Vec<Account>),
}

/// What one delivery attempt came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Sent { message_id: i64, account: String },
    /// `retry_at` is Unix seconds, or `None` when the letter is held.
    Failed { message_id: i64, error: String, retry_at: Option<i64> },
    /// The outbox could not be read or written.
    Unavailable(String),
}

/// The network side of a delivery, apart so the queue can be tested. The
/// copy for the Sent folder is not here: it is owed in the store's event
/// log and appended by the push thread, so a submission never waits on
/// the incoming server.
pub trait Transport {
    fn submit(&self, account: &Account, envelope: &Envelope, raw: &[u8]) -> Result<(), Box<dyn Error>>;
}

/// SMTP for the submission.
pub struct Servers;

impl Transport for Servers {
    fn submit(&self, account: &Account, envelope: &Envelope, raw: &[u8]) -> Result<(), Box<dyn Error>> {
        crate::protocol::smtp_client::send(&account.outgoing, envelope, raw)
    }
}

/// Runs until the window hangs up: delivers what is due, then waits for
/// the next due letter or a command.
pub fn run(
    mut store: EmailStore,
    accounts: &mut Vec<Account>,
    commands: &Receiver<Command>,
    transport: &dyn Transport,
    mut report: impl FnMut(Report) -> bool,
) {
    // An empty Outbox is not listed, and neither is an empty MCP Send.
    for folder in [OUTBOX_FOLDER, super::mcp_send::FOLDER] {
        if let Err(error) = store.drop_folder_if_empty(folder)
            && !report(Report::Unavailable(error.to_string()))
        {
            return;
        }
    }
    loop {
        // An offline session keeps its letters queued.
        if !crate::sync::offline() && !deliver_due(&mut store, accounts, now(), transport, &mut report) {
            return;
        }
        let wait = match store.outbox_next_attempt() {
            Ok(Some(due)) => Duration::from_secs(due.saturating_sub(now()).max(0) as u64).min(IDLE),
            Ok(None) => IDLE,
            Err(error) => {
                if !report(Report::Unavailable(error.to_string())) {
                    return;
                }
                IDLE
            }
        };
        match commands.recv_timeout(wait) {
            Ok(Command::Wake) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Command::Accounts(next)) => *accounts = next,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Makes one attempt at every letter due at `now`, reporting each as it
/// settles. Returns false once `report` says nobody is listening.
pub fn deliver_due(
    store: &mut EmailStore,
    accounts: &[Account],
    now: i64,
    transport: &dyn Transport,
    report: &mut impl FnMut(Report) -> bool,
) -> bool {
    let due = match store.outbox_due(now) {
        Ok(due) => due,
        Err(error) => return report(Report::Unavailable(error.to_string())),
    };
    for letter in due {
        if !report(deliver(store, accounts, now, transport, letter)) {
            return false;
        }
    }
    true
}

fn deliver(
    store: &mut EmailStore,
    accounts: &[Account],
    now: i64,
    transport: &dyn Transport,
    letter: QueuedLetter,
) -> Report {
    let submitted = accounts
        .iter()
        .find(|account| account.enabled && account.name.eq_ignore_ascii_case(&letter.account))
        .ok_or_else(|| crate::labels::outbox::no_enabled_account(&letter.account).into())
        .and_then(|account| {
            if account.outgoing.protocol != Protocol::Smtp {
                return Err(crate::labels::gui::account_has_no_smtp(&account.name, account.outgoing.protocol).into());
            }
            crate::debug_log!("{}", crate::labels::diagnostics::outbox_sending(&account.name));
            submit_guarded(transport, account, &letter).map(|()| account)
        });
    match submitted {
        Ok(account) => {
            // The server has it. Losing the row now would only leave a
            // copy in the Outbox folder; sending it again would not.
            if let Err(error) = store.outbox_delivered(letter.message_id) {
                return Report::Unavailable(error.to_string());
            }
            // The copy for the Sent folder is owed to the incoming server,
            // not made here: a failed append stays owed and is tried with
            // the next push.
            if let Some(folder) = sent_folder(store, account)
                && let Err(error) = store.queue_append(&account.name, &folder, &letter.raw)
            {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_sent_copy_failed(&error));
            }
            Report::Sent { message_id: letter.message_id, account: account.name.clone() }
        }
        Err(error) => {
            let retry_at = if crate::protocol::smtp_client::undeliverable(&*error) {
                None
            } else {
                retry_delay(letter.attempts + 1).map(|wait| now + wait.as_secs() as i64)
            };
            let error = error.to_string();
            if let Err(stored) = store.outbox_failed(letter.message_id, &error, retry_at) {
                return Report::Unavailable(stored.to_string());
            }
            Report::Failed { message_id: letter.message_id, error, retry_at }
        }
    }
}

/// The submission, with a panic anywhere under it turned into a failed
/// attempt. A panic would otherwise end the outbox thread, and every
/// letter queued after it would wait, unsent and unreported.
fn submit_guarded(transport: &dyn Transport, account: &Account, letter: &QueuedLetter) -> Result<(), Box<dyn Error>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        transport.submit(account, &letter.envelope, &letter.raw)
    }))
    .unwrap_or_else(|panic| Err(crate::labels::diagnostics::outbox_submission_stopped(panic_text(&*panic)).into()))
}

/// What a caught panic said, where it said anything.
pub fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| text.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// The folder a sent letter is copied into, or `None` when no copy is
/// kept: the account switched it off, its incoming server is not IMAP, or
/// it has no sent folder.
fn sent_folder(store: &EmailStore, account: &Account) -> Option<String> {
    if !account.copy_to_sent || account.incoming.protocol != Protocol::Imap {
        return None;
    }
    match store.sent_folder(&account.name) {
        Ok(Some(folder)) => Some(folder),
        Ok(None) => {
            crate::debug_log!("{}", crate::labels::diagnostics::compose_no_sent_folder(&account.name));
            None
        }
        Err(error) => {
            crate::debug_log!("{}", crate::labels::diagnostics::compose_sent_copy_failed(&error));
            None
        }
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A transport answering from a script, keeping what it was handed.
    #[derive(Default)]
    struct Scripted {
        answers: RefCell<Vec<Result<(), Box<dyn Error>>>>,
        submitted: RefCell<Vec<Vec<u8>>>,
    }

    impl Scripted {
        fn answering(answers: Vec<Result<(), Box<dyn Error>>>) -> Self {
            Scripted { answers: RefCell::new(answers), ..Scripted::default() }
        }
    }

    impl Transport for Scripted {
        fn submit(&self, _: &Account, _: &Envelope, raw: &[u8]) -> Result<(), Box<dyn Error>> {
            self.submitted.borrow_mut().push(raw.to_vec());
            self.answers.borrow_mut().remove(0)
        }

    }

    fn temp_store(name: &str) -> EmailStore {
        let path = std::env::temp_dir()
            .join(format!("inboxctl-outbox-{}-{}.db", std::process::id(), name));
        let _ = std::fs::remove_file(&path);
        EmailStore::open(&path).expect("open temp store")
    }

    fn account(name: &str, outgoing: &str) -> Account {
        account_copying(name, outgoing, false)
    }

    /// The same account, with the copy to its Sent folder switched on.
    fn account_copying(name: &str, outgoing: &str, copy_to_sent: bool) -> Account {
        let server = |protocol: &str| {
            format!(
                "protocol = \"{protocol}\"\nhost = \"h\"\nport = 587\n\
                 security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n"
            )
        };
        toml::from_str(&format!(
            "name = \"{name}\"\nemail_address = \"me@example.test\"\ncopy_to_sent = {copy_to_sent}\n\
             [incoming]\n{}[outgoing]\n{}",
            server("imap"),
            server(outgoing)
        ))
        .expect("account should parse")
    }

    fn queue(store: &mut EmailStore, account: &str, subject: &str) -> i64 {
        let raw = format!(
            "From: me@example.test\r\nTo: anna@example.test\r\nSubject: {subject}\r\n\r\nHello"
        );
        let envelope = Envelope {
            sender: "me@example.test".into(),
            recipients: vec!["anna@example.test".into()],
        };
        store.enqueue_outbox(account, OUTBOX_FOLDER, &envelope, raw.as_bytes(), None).unwrap()
    }

    fn deliver(store: &mut EmailStore, accounts: &[Account], now: i64, transport: &Scripted) -> Vec<Report> {
        let mut reports = Vec::new();
        assert!(deliver_due(store, accounts, now, transport, &mut |report| {
            reports.push(report);
            true
        }));
        reports
    }

    #[test]
    fn a_sent_letter_leaves_the_outbox() {
        let mut store = temp_store("sent");
        let id = queue(&mut store, "Work", "Hi");
        let transport = Scripted::answering(vec![Ok(())]);

        let reports = deliver(&mut store, &[account("Work", "smtp")], 100, &transport);

        assert_eq!(reports, [Report::Sent { message_id: id, account: "Work".into() }]);
        assert_eq!(transport.submitted.borrow().len(), 1);
        assert!(store.outbox_status().unwrap().is_empty());
    }

    #[test]
    fn a_sent_letter_owes_its_copy_to_the_sent_folder_and_waits_on_no_server_for_it() {
        use crate::store::AccountEventKind;
        let mut store = temp_store("sent-copy");
        store.replace_imap_folders("Work", &["INBOX".to_string(), "Sent".to_string()], &[], &[]).unwrap();
        let id = queue(&mut store, "Work", "Hi");
        let transport = Scripted::answering(vec![Ok(())]);

        let reports = deliver(&mut store, &[account_copying("Work", "smtp", true)], 100, &transport);

        assert_eq!(reports, [Report::Sent { message_id: id, account: "Work".into() }]);
        let owed = store.owed_account_events("Work").unwrap();
        assert_eq!(owed.len(), 1);
        assert_eq!(owed[0].kind, AccountEventKind::Append);
        assert_eq!(owed[0].path, "Sent");
        assert!(owed[0].payload.as_deref().is_some_and(|raw| raw.starts_with(b"From: me@example.test")));
    }

    #[test]
    fn an_account_with_no_sent_folder_owes_no_copy() {
        let mut store = temp_store("no-sent");
        queue(&mut store, "Work", "Hi");
        let transport = Scripted::answering(vec![Ok(())]);
        deliver(&mut store, &[account_copying("Work", "smtp", true)], 100, &transport);
        assert!(store.owed_account_events("Work").unwrap().is_empty());
    }

    #[test]
    fn a_passing_failure_is_retried_after_the_first_wait() {
        let mut store = temp_store("retry");
        let id = queue(&mut store, "Work", "Hi");
        let transport = Scripted::answering(vec![Err("connection timed out".into()), Ok(())]);
        let accounts = [account("Work", "smtp")];

        let reports = deliver(&mut store, &accounts, 100, &transport);
        let retry_at = 100 + FIRST_RETRY.as_secs() as i64;
        assert_eq!(
            reports,
            [Report::Failed { message_id: id, error: "connection timed out".into(), retry_at: Some(retry_at) }]
        );
        // Not due before its time.
        assert!(deliver(&mut store, &accounts, retry_at - 1, &transport).is_empty());
        assert_eq!(
            deliver(&mut store, &accounts, retry_at, &transport),
            [Report::Sent { message_id: id, account: "Work".into() }]
        );
    }

    #[test]
    fn a_permanent_refusal_holds_the_letter_at_once() {
        let mut store = temp_store("refused");
        let id = queue(&mut store, "Work", "Hi");
        let refusal = crate::protocol::smtp_client::refused_message(550, "RCPT: SMTP error 550: no such user");
        let transport = Scripted::answering(vec![Err(refusal)]);

        let reports = deliver(&mut store, &[account("Work", "smtp")], 100, &transport);

        assert!(matches!(&reports[..], [Report::Failed { message_id, retry_at: None, .. }] if *message_id == id));
        assert!(store.outbox_status().unwrap()[0].held);
        assert!(deliver(&mut store, &[account("Work", "smtp")], i64::MAX, &transport).is_empty());
    }

    #[test]
    fn a_letter_is_held_after_the_last_allowed_attempt() {
        let mut store = temp_store("exhausted");
        queue(&mut store, "Work", "Hi");
        let answers = (0..MAX_ATTEMPTS).map(|_| Err("connection refused".into())).collect();
        let transport = Scripted::answering(answers);
        let accounts = [account("Work", "smtp")];

        // Each attempt an hour after the last: past the longest wait.
        for attempt in 0..MAX_ATTEMPTS {
            let now = 100 + i64::from(attempt) * LONGEST_RETRY.as_secs() as i64;
            assert_eq!(deliver(&mut store, &accounts, now, &transport).len(), 1);
        }

        let status = &store.outbox_status().unwrap()[0];
        assert_eq!(status.attempts, MAX_ATTEMPTS);
        assert!(status.held);
    }

    #[test]
    fn a_letter_whose_account_is_gone_or_not_smtp_is_not_submitted_but_kept() {
        let mut store = temp_store("no-account");
        queue(&mut store, "Gone", "Hi");
        queue(&mut store, "Jmap", "Hi");
        let transport = Scripted::default();

        let reports = deliver(&mut store, &[account("Jmap", "jmap")], 100, &transport);

        assert_eq!(reports.len(), 2);
        assert!(reports.iter().all(|report| matches!(report, Report::Failed { retry_at: Some(_), .. })));
        assert!(transport.submitted.borrow().is_empty());
    }

    #[test]
    fn a_transport_that_panics_keeps_the_letter_for_another_attempt() {
        struct Panicking;
        impl Transport for Panicking {
            fn submit(&self, _: &Account, _: &Envelope, _: &[u8]) -> Result<(), Box<dyn Error>> {
                panic!("the transport broke")
            }
        }
        let mut store = temp_store("panic");
        let id = queue(&mut store, "Work", "Hi");
        let mut reports = Vec::new();
        assert!(deliver_due(&mut store, &[account("Work", "smtp")], 100, &Panicking, &mut |report| {
            reports.push(report);
            true
        }));
        assert!(matches!(&reports[..], [Report::Failed { message_id, retry_at: Some(_), .. }] if *message_id == id));
        assert_eq!(store.outbox_status().unwrap()[0].attempts, 1);
    }
    
    #[test]
    fn waits_double_up_to_the_cap_and_stop_at_the_limit() {
        assert_eq!(retry_delay(1), Some(FIRST_RETRY));
        assert_eq!(retry_delay(2), Some(FIRST_RETRY * 2));
        assert_eq!(retry_delay(3), Some(FIRST_RETRY * 4));
        assert_eq!(retry_delay(MAX_ATTEMPTS - 1), Some(LONGEST_RETRY));
        assert_eq!(retry_delay(MAX_ATTEMPTS), None);
    }
}
