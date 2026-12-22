//! The per-account threads that keep the store in step with the servers.

use super::*;

/// Cancellation handle for a sync worker. Applying a saved configuration
/// bumps `current`; workers spawned under an older generation exit at their
/// next checkpoint and their late events are ignored by the handler.
#[derive(Clone)]
pub(crate) struct SyncEpoch {
    pub(crate) mine: u64,
    pub(crate) current: Arc<AtomicU64>,
}

impl SyncEpoch {
    pub(crate) fn cancelled(&self) -> bool {
        self.current.load(Ordering::Relaxed) != self.mine
    }
}

/// Whether an incoming protocol has a synchronization worker of its own.
/// SMTP is the only one that does not: it carries mail out, never in.
pub(crate) fn synchronizes(protocol: Protocol) -> bool {
    matches!(protocol, Protocol::Imap | Protocol::Jmap | Protocol::Pop3)
}

/// Whether an account is read by a second pass walking down through its
/// older mail. Only IMAP names a UID range to walk: POP3 has one mailbox it
/// downloads whole, and JMAP is read by a change stream that starts from
/// whatever state the store already holds.
pub(crate) fn backfills(protocol: Protocol) -> bool {
    matches!(protocol, Protocol::Imap)
}

/// Whether the server keeps per-message state a client may write: the read
/// and flagged marks, and the folder a message is filed under. POP3 keeps
/// none of it, so a POP3 account owes no push and has no worker to make one.
pub(crate) fn pushes_to_server(protocol: Protocol) -> bool {
    matches!(protocol, Protocol::Imap | Protocol::Jmap)
}

/// Whether the server has folders to list. A POP3 account has one mailbox
/// and it is the account's inbox, so it names no `move` target and offers a
/// rules file no folder to file into.
pub(crate) fn lists_folders(protocol: Protocol) -> bool {
    matches!(protocol, Protocol::Imap | Protocol::Jmap)
}

/// Spawns one worker per synchronized account under the epoch's current
/// generation. Applying a saved configuration bumps the generation and calls
/// this again: the retired workers exit at their next checkpoint (one may
/// linger blocked in IDLE/push for up to a poll interval, its events ignored)
/// while the new set runs with the new accounts and interval.
pub(crate) fn start_sync_workers(config: &Config, proxy: EventLoopProxy<UserEvent>, epoch: &Arc<AtomicU64>) {
    // An offline session has no workers to retire and none to start, so
    // saving a configuration that changes the accounts is a no-op here too.
    if sync::offline() {
        return;
    }
    let interval = Duration::from_secs(config.general.poll_interval_secs.max(1));
    let epoch = SyncEpoch {
        mine: epoch.load(Ordering::Relaxed),
        current: Arc::clone(epoch),
    };
    for account in config.accounts.iter()
        .filter(|account| account.enabled && synchronizes(account.incoming.protocol))
        .cloned()
    {
        // An IMAP account is read by two threads over two connections. The
        // latest pass keeps up with the server and is what a reader waits
        // on; the backfill pass walks down through older mail for as long
        // as that takes. On one thread the second starves the first, and a
        // message delivered now, or a mark just made, would not reach the
        // window until a download of years-old mail had finished.
        let scopes: &[SyncScope] = if backfills(account.incoming.protocol) {
            &[SyncScope::Latest, SyncScope::Backfill]
        } else {
            &[SyncScope::Latest]
        };
        for scope in scopes.iter().copied() {
            let account = account.clone();
            let proxy = proxy.clone();
            let epoch = epoch.clone();
            let name = worker_thread_name(&account, scope);
            thread::Builder::new()
                .name(name)
                .spawn(move || sync_worker(account, interval, proxy, epoch, scope))
                .expect("failed to start mail synchronization thread");
        }
    }
}

/// How long the backfill pass waits between stretches while it is still
/// bringing mail down. Short enough to keep walking, long enough that the
/// store and the connection are mostly free for the pass a reader waits on.
pub(crate) const BACKFILL_STRIDE_DELAY: Duration = Duration::from_secs(2);

/// How long it waits once every folder is complete. Nothing is left to walk
/// down to until new mail has been read and left a window below it, which is
/// rare enough to be worth waiting on.
pub(crate) const BACKFILL_COMPLETE_DELAY: Duration = Duration::from_secs(600);

/// What an account's synchronization thread is called. A crash report and a
/// debugger both name the thread, so the protocol it speaks belongs in it
/// beside the account.
pub(crate) fn worker_thread_name(account: &Account, scope: SyncScope) -> String {
    let protocol = match account.incoming.protocol {
        Protocol::Jmap => "jmap",
        Protocol::Pop3 => "pop3",
        _ => "imap",
    };
    match scope {
        SyncScope::Latest => format!("{protocol}-{}", account.name),
        SyncScope::Backfill => format!("{protocol}-backfill-{}", account.name),
    }
}

/// One sync worker's line to the window: where it has got to, how far a
/// pass has come, and that it is done.
pub(crate) struct SyncReporter<'a> {
    pub(crate) proxy: &'a EventLoopProxy<UserEvent>,
    pub(crate) epoch: &'a SyncEpoch,
    pub(crate) account: &'a str,
    pub(crate) scope: SyncScope,
}

impl SyncReporter<'_> {
    /// Whether a settings apply has retired the worker this reports for.
    pub(crate) fn cancelled(&self) -> bool {
        self.epoch.cancelled()
    }

    /// Tells the window where the worker has got to. Every step reported
    /// this way happens once per pass, so the event costs no frames.
    pub(crate) fn stage(&self, stage: SyncStage) {
        let _ = self.proxy.send_event(UserEvent::SyncStaged {
            generation: self.epoch.mine,
            account_name: self.account.to_string(),
            scope: self.scope,
            stage,
        });
    }

    fn updated(&self, summary: SyncSummary) -> Result<(), Box<dyn Error>> {
        self.proxy
            .send_event(UserEvent::SyncUpdated {
                generation: self.epoch.mine,
                account_name: self.account.to_string(),
                scope: self.scope,
                summary,
            })
            .map_err(|_| "application event loop closed".into())
    }

    /// The callback a pass reports its batches through. Batches commit far
    /// faster than the window draws, so progress is held to a per-frame
    /// budget and input events never sit behind a sync-event flood. A
    /// retired worker's pass is stopped here.
    pub(crate) fn progress(&self) -> impl FnMut(SyncSummary) -> Result<(), Box<dyn Error>> + '_ {
        let mut throttle = ProgressThrottle::per_frame_budget();
        move |summary| {
            if self.cancelled() {
                return Err("sync worker retired by a configuration change".into());
            }
            if throttle.admit(Instant::now()) {
                self.updated(summary)?;
            }
            Ok(())
        }
    }

    /// Ends a pass: the throttled callback may have omitted the final
    /// batch, so the whole summary is sent before the worker goes idle.
    pub(crate) fn finished(&self, summary: SyncSummary) -> Result<(), Box<dyn Error>> {
        self.updated(summary)?;
        self.stage(SyncStage::Idle);
        Ok(())
    }
}

pub(crate) fn sync_worker(
    account: Account,
    interval: Duration,
    proxy: EventLoopProxy<UserEvent>,
    epoch: SyncEpoch,
    scope: SyncScope,
) {
    let retry_delay = interval.min(Duration::from_secs(30));

    loop {
        if epoch.cancelled() {
            return;
        }
        let reporter = SyncReporter { proxy: &proxy, epoch: &epoch, account: &account.name, scope };
        let result = match EmailStore::open_default() {
            Ok(mut store) => match (scope, account.incoming.protocol) {
                (SyncScope::Backfill, _) => {
                    backfill_connection(&account, &mut store, &reporter)
                }
                (_, Protocol::Jmap) => {
                    jmap_sync_connection(&account, &mut store, interval, &reporter)
                }
                (_, Protocol::Pop3) => {
                    pop3_sync_connection(&account, &mut store, interval, &reporter)
                }
                _ => sync_connection(&account, &mut store, interval, &reporter),
            },
            Err(error) => Err(error),
        };
        let message = match result {
            // A connection function only returns Ok when this worker's
            // generation was retired; leave without reporting.
            Ok(()) => return,
            Err(error) => crate::protocol::imap_client::describe_error(&*error),
        };
        if epoch.cancelled() {
            return;
        }
        let event = UserEvent::SyncError {
            generation: epoch.mine,
            account_name: account.name.clone(),
            scope,
            message,
        };
        if proxy.send_event(event).is_err() {
            return;
        }
        thread::sleep(retry_delay);
    }
}

/// Synchronizes a JMAP account until its generation is retired (Ok) or the
/// connection fails (Err): one `Email/changes`-driven pass, then blocking on
/// the server's push stream (or the poll interval where the server offers
/// none) before the next pass.
pub(crate) fn jmap_sync_connection(
    account: &Account,
    store: &mut EmailStore,
    interval: Duration,
    reporter: &SyncReporter,
) -> Result<(), Box<dyn Error>> {
    let client = crate::protocol::jmap_client::connect_reporting(account, |stage| reporter.stage(stage))?;

    loop {
        if reporter.cancelled() {
            return Ok(());
        }
        crate::sync::jmap::push_events(store, account, &client)?;

        let summary = crate::sync::jmap::sync_account(store, account, &client, reporter.progress())?;
        reporter.finished(summary)?;

        wait_for_jmap_change(&client, store, account, interval);
    }
}

/// Blocks until the server pushes a new Email state, the poll interval
/// elapses, or the push stream drops. Every outcome simply returns: the next
/// `Email/changes` pass picks up whatever happened, so a lost push event can
/// delay a message by at most one interval, never lose it.
pub(crate) fn wait_for_jmap_change(
    client: &crate::protocol::jmap_client::JmapClient,
    store: &EmailStore,
    account: &Account,
    interval: Duration,
) {
    let known_state = store.jmap_state(&account.name).ok().flatten();
    match client.open_event_stream(interval) {
        Ok(Some(stream)) => {
            // The server re-announces the current state on connect; waking on
            // that would busy-loop, so only a state unlike ours counts.
            // Err is the wake-up (a changed state aborts the read); Ok means
            // the stream ended, and the read timeout doubles as the keepalive
            // poll tick — all of them fall through to the next pass.
            let _ = crate::protocol::jmap_client::read_sse_events(stream, |event, data| {
                let changed = event == "state"
                    && crate::protocol::jmap_client::state_event_email_state(data, &client.account)
                        .is_some_and(|state| Some(&state) != known_state.as_ref());
                if changed { Err("server state changed".into()) } else { Ok(()) }
            });
        }
        Ok(None) => thread::sleep(interval),
        Err(error) => {
            crate::debug_log!("{}", crate::labels::diagnostics::jmap_push_stream_unavailable_polling_instead(&account.name, &error));
            thread::sleep(interval);
        }
    }
}

/// Synchronizes a POP3 account until its generation is retired (Ok) or a
/// pass fails (Err): connect, download what the store is missing, quit, then
/// wait out the poll interval before doing it again.
///
/// Every pass is its own connection, and deliberately so. POP3 offers no
/// IDLE and no second channel to hear a change on, the maildrop is locked
/// for the length of a session, and a DELE is committed by the QUIT that
/// ends one. Holding a session open between passes would keep every other
/// client out of the mailbox and leave the deletions uncommitted, and would
/// buy nothing: the interval is the whole story of when the next pass runs.
pub(crate) fn pop3_sync_connection(
    account: &Account,
    store: &mut EmailStore,
    interval: Duration,
    reporter: &SyncReporter,
) -> Result<(), Box<dyn Error>> {
    loop {
        if reporter.cancelled() {
            return Ok(());
        }
        let summary = crate::sync::pop3::sync_account_reporting(
            store,
            account,
            |stage| reporter.stage(stage),
            reporter.progress(),
        )?;
        reporter.finished(summary)?;

        thread::sleep(interval);
    }
}

/// Walks an account's older mail down into the store, on a connection of its
/// own, for as long as there is anything left below the stored window.
///
/// It never idles and never pushes: waking for a server change and carrying
/// the reader's marks both belong to [`sync_connection`], whose pass this one
/// must not be able to hold up. Between stretches it sleeps, so a mailbox
/// coming down over hours leaves the connection and the store mostly free.
pub(crate) fn backfill_connection(
    account: &Account,
    store: &mut EmailStore,
    reporter: &SyncReporter,
) -> Result<(), Box<dyn Error>> {
    let (mut session, _socket) =
        crate::protocol::imap_client::connect_with_control_reporting(account, |_| {})?;

    loop {
        if reporter.cancelled() {
            let _ = session.logout();
            return Ok(());
        }
        let summary = sync::sync_all_folders_with_progress(
            store,
            account,
            &mut session,
            SyncScope::Backfill,
            reporter.progress(),
        )?;
        reporter.finished(summary)?;

        let delay = if summary.new_messages > 0 {
            BACKFILL_STRIDE_DELAY
        } else {
            BACKFILL_COMPLETE_DELAY
        };
        // A long wait must still let a settings apply retire this worker
        // promptly, so it is slept in short steps.
        let mut slept = Duration::ZERO;
        while slept < delay {
            if reporter.cancelled() {
                let _ = session.logout();
                return Ok(());
            }
            let step = BACKFILL_STRIDE_DELAY.min(delay - slept);
            thread::sleep(step);
            slept += step;
        }
        // The session has been silent for the wait; a NOOP proves it is
        // still there before the next stretch asks it for mail.
        session.noop()?;
    }
}

/// Passes run back to back, without a wait between them, while INBOX keeps
/// changing under each one.
const MAX_IMMEDIATE_RERUNS: u32 = 3;

pub(crate) fn sync_connection(
    account: &Account,
    store: &mut EmailStore,
    interval: Duration,
    reporter: &SyncReporter,
) -> Result<(), Box<dyn Error>> {
    let (mut session, socket) =
        crate::protocol::imap_client::connect_with_control_reporting(account, |stage| reporter.stage(stage))?;
    let capabilities = session.capabilities()?;
    let supports_idle = capabilities.has_str("IDLE");
    let supports_notify = capabilities.has_str("NOTIFY");
    let mut notify_attempted = false;
    let mut reruns = 0;

    loop {
        if reporter.cancelled() {
            let _ = session.logout();
            return Ok(());
        }
        // A push the client cannot route — a NOTIFY event landing inside
        // another command's response — fails that command without harming
        // the connection, and the response is consumed on the way out. One
        // retry over the same session absorbs it; dropping the connection
        // for it would mean a reconnect every time a mark is pushed.
        let mut retried = false;
        let summary = loop {
            let pass = sync::sync_all_folders_with_progress(
                store,
                account,
                &mut session,
                SyncScope::Latest,
                reporter.progress(),
            );
            match pass {
                Ok(summary) => break summary,
                Err(error)
                    if !retried && crate::protocol::imap_client::is_unroutable_response(&*error) =>
                {
                    retried = true;
                    crate::debug_log!("{}", crate::labels::diagnostics::retrying_pass(&account.name, crate::protocol::imap_client::describe_error(&*error)));
                }
                Err(error) => return Err(error),
            }
        };
        reporter.finished(summary)?;
        let rerun = summary.inbox_changed && reruns < MAX_IMMEDIATE_RERUNS;

        if supports_notify && !notify_attempted {
            notify_attempted = true;
            match crate::protocol::imap_client::enable_push_notifications(&mut session) {
                Ok(()) => crate::debug_log!("{}", crate::labels::diagnostics::listening_changes_all_personal_mailboxes(&account.name)),
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::server_advertised_notify_but_rejected_using(&account.name, &error)),
            }
        }

        // INBOX changed after the pass read it: waiting would sit on the
        // change until the next wake-up, so read it now. The cap keeps a
        // mailbox that never stops changing from starving the wait.
        if rerun {
            reruns += 1;
            continue;
        }
        reruns = 0;

        if supports_idle {
            session.idle()?.wait_with_timeout(interval)?;
            // The wait sets its own read timeout and clears it again on the
            // way out, so the next pass would otherwise read unbounded.
            socket.restore_timeouts()?;
        } else {
            // Keep the authenticated connection alive for servers without
            // IDLE, using the configured interval as a polling fallback.
            thread::sleep(interval);
            session.noop()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incoming(protocol: &str) -> Account {
        let toml = format!(
            "name = \"Mail\"\nemail_address = \"jane@example.com\"\n\
             [incoming]\nprotocol = \"{protocol}\"\nhost = \"in.example.com\"\n\
             port = 995\nsecurity = \"tls\"\nusername = \"jane\"\nauth = \"password\"\n\
             [outgoing]\nprotocol = \"smtp\"\nhost = \"smtp.example.com\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"jane\"\nauth = \"password\"\n"
        );
        toml::from_str(&toml).expect("an account")
    }

    #[test]
    fn a_pop3_account_gets_a_synchronization_worker() {
        assert!(synchronizes(Protocol::Pop3));
        assert!(synchronizes(Protocol::Imap));
        assert!(synchronizes(Protocol::Jmap));
        // Outgoing only: nothing arrives over it, so there is no pass to run.
        assert!(!synchronizes(Protocol::Smtp));
    }

    #[test]
    fn a_pop3_account_owes_the_server_no_flag_or_move_push() {
        assert!(!pushes_to_server(Protocol::Pop3));
        assert!(pushes_to_server(Protocol::Imap));
        assert!(pushes_to_server(Protocol::Jmap));
    }

    /// Only IMAP is read by two passes; the other two protocols have no
    /// older half to walk down to and get one thread each.
    #[test]
    fn only_an_imap_account_is_read_by_a_second_pass() {
        assert!(backfills(Protocol::Imap));
        assert!(!backfills(Protocol::Pop3));
        assert!(!backfills(Protocol::Jmap));
    }

    #[test]
    fn a_pop3_account_offers_no_folder_to_move_into_or_file_by() {
        assert!(!lists_folders(Protocol::Pop3));
        assert!(lists_folders(Protocol::Imap));
        assert!(lists_folders(Protocol::Jmap));
    }

    #[test]
    fn a_workers_thread_is_named_for_the_protocol_it_speaks() {
        let pop3 = worker_thread_name(&incoming("pop3"), SyncScope::Latest);
        let imap = worker_thread_name(&incoming("imap"), SyncScope::Latest);
        let jmap = worker_thread_name(&incoming("jmap"), SyncScope::Latest);
        assert!(pop3.starts_with("pop3-"), "{pop3}");
        assert_eq!([&pop3, &imap, &jmap].iter().collect::<std::collections::HashSet<_>>().len(), 3);
        for name in [&pop3, &imap, &jmap] {
            assert!(name.ends_with("-Mail"), "{name}");
        }
    }

    /// An account is read by two threads, and a crash report or a debugger
    /// naming one of them has to say which pass it was in.
    #[test]
    fn the_two_passes_over_an_account_are_named_apart() {
        let account = incoming("imap");
        let latest = worker_thread_name(&account, SyncScope::Latest);
        let backfill = worker_thread_name(&account, SyncScope::Backfill);
        assert_ne!(latest, backfill);
        assert!(backfill.contains("backfill"), "{backfill}");
        for name in [&latest, &backfill] {
            assert!(name.ends_with("-Mail"), "{name}");
        }
    }

    #[test]
    fn retired_sync_epochs_report_cancelled() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        let current = Arc::new(AtomicU64::new(0));
        let epoch = crate::gui::SyncEpoch { mine: 0, current: Arc::clone(&current) };
        assert!(!epoch.cancelled());
        current.fetch_add(1, Ordering::Relaxed);
        assert!(epoch.cancelled());
    }
}
