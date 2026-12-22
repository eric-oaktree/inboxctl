use super::*;

/// How long the outbox thread waits before it starts again after a panic.
const RESTART_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Puts a message the outgoing server took into the account's Sent
/// folder. The send stands whatever happens here: the recipients have
/// the message, and a copy that failed is a line in the log, not a
/// composer reopened over a message that went.
/// Delivers the outbox on a thread of its own, with its own connection:
/// a submission is a whole conversation with a server, and nothing else
/// should queue behind one.
pub(crate) fn spawn_outbox_worker(
    proxy: EventLoopProxy<UserEvent>,
    accounts: Vec<Account>,
) -> mpsc::Sender<crate::sync::outbox::Command> {
    let (sender, receiver) = mpsc::channel();
    let unspawned = proxy.clone();
    let spawned = thread::Builder::new()
        .name("outbox".to_string())
        .spawn(move || {
            // A panic the delivery did not catch starts the loop again on
            // a fresh store connection: the queue is in the store, so
            // nothing queued is lost, and the thread never ends early.
            let mut accounts = accounts;
            loop {
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match EmailStore::open_default() {
                    Ok(store) => {
                        crate::sync::outbox::run(store, &mut accounts, &receiver, &crate::sync::outbox::Servers, |report| {
                            proxy.send_event(UserEvent::Outbox(report)).is_ok()
                        });
                    }
                    Err(error) => {
                        let _ = proxy.send_event(UserEvent::Outbox(crate::sync::outbox::Report::Unavailable(error.to_string())));
                    }
                }));
                let Err(panic) = ran else { return };
                let stopped = crate::labels::diagnostics::outbox_worker_restarted(crate::sync::outbox::panic_text(&*panic));
                if proxy.send_event(UserEvent::Outbox(crate::sync::outbox::Report::Unavailable(stopped))).is_err() {
                    return;
                }
                // A panic that comes back at once must not spin: wait a
                // minute, or for the next command.
                match receiver.recv_timeout(RESTART_WAIT) {
                    Ok(crate::sync::outbox::Command::Accounts(next)) => accounts = next,
                    Ok(crate::sync::outbox::Command::Wake) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
    if let Err(error) = spawned {
        let _ = unspawned.send_event(UserEvent::Outbox(crate::sync::outbox::Report::Unavailable(error.to_string())));
    }
    sender
}
