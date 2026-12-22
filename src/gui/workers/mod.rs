//! The threads the window hands its slow work to, one module per thread.
//! Each takes jobs over a channel and answers through the event loop.

use super::*;

mod actions;
mod badge;
mod capture;
mod clock_ticker;
mod codes;
mod collection;
mod file_watch;
mod folder;
mod mark;
mod message;
mod outbox;
mod rewrite;
mod rules;
mod search;
mod store_write;

pub(crate) use actions::*;
pub(crate) use badge::*;
pub(crate) use capture::*;
pub(crate) use clock_ticker::*;
pub(crate) use codes::*;
pub(crate) use collection::*;
pub(crate) use file_watch::*;
pub(crate) use folder::*;
pub(crate) use mark::*;
pub(crate) use message::*;
pub(crate) use outbox::*;
pub(crate) use rewrite::*;
pub(crate) use rules::*;
pub(crate) use search::*;
pub(crate) use store_write::*;
/// The sending end of every worker thread. Nothing slow runs on the
/// event-loop thread: it is handed over here and answered as a `UserEvent`.
pub(crate) struct Workers {
    pub(crate) store_write: mpsc::Sender<StoreWrite>,
    pub(crate) outbox: mpsc::Sender<crate::sync::outbox::Command>,
    /// Folder commands reach the server on a thread of their own.
    pub(crate) folder: mpsc::Sender<FolderJob>,
    /// Jobs are evaluated by the dedicated search thread.
    pub(crate) search: mpsc::Sender<SearchJob>,
    /// Folder/tag/recent reads never run on the event-loop thread.
    pub(crate) collection: mpsc::Sender<CollectionCommand>,
    /// Message body reads and MIME parsing never run on the event-loop thread.
    pub(crate) message: mpsc::Sender<MessageJob>,
    /// Flag mutations wait for SQLite writers on a dedicated thread.
    pub(crate) mark: MarkWorker,
    /// Saved rulesets are reclassified on a dedicated thread; the UI keeps
    /// painting while threads/tags/outcomes rebuild.
    pub(crate) rules: mpsc::Sender<RulesJob>,
    /// The display-rule `dot`/`count` rules are answered over the whole
    /// corpus on a dedicated thread; the Dock badge follows its answers.
    pub(crate) badge: mpsc::Sender<BadgeRules>,
    /// Row restyling is evaluated on a dedicated thread; the pane paints the
    /// rows the moment they arrive and takes the styling when it follows.
    pub(crate) rewrite: mpsc::Sender<RewriteCommand>,
    /// The programs a message's rules name are asked on their own thread,
    /// so opening a message never waits on one.
    pub(crate) action: mpsc::Sender<ActionCommand>,
    /// A pressed button's command runs on a second thread, so a slow one
    /// does not hold up the next message's programs.
    pub(crate) action_command: mpsc::Sender<ActionCommandJob>,
    /// Mail that arrives is read for verification codes on a thread of
    /// its own: the reader is at the browser, not at this window.
    pub(crate) code: mpsc::Sender<CodeCommand>,
}


/// The workers, and the two counters the window shares with them.
pub(crate) struct Spawned {
    pub(crate) workers: Workers,
    /// Moved past a collection job to make its worker abandon the scan.
    pub(crate) collection_generation: Arc<AtomicU64>,
    /// Moved past a message to stop the programs still running for it.
    pub(crate) action_epoch: Arc<AtomicU64>,
}

impl Workers {
    /// Starts every worker thread, each answering through `proxy`.
    pub(crate) fn spawn(proxy: &EventLoopProxy<UserEvent>, config: &Config) -> Spawned {
        let search_sender = spawn_search_worker(proxy.clone());
        let account_names = config
                .accounts
            .iter()
            .filter(|account| account.enabled)
            .map(|account| account.name.clone())
            .collect();
        let collection_generation = Arc::new(AtomicU64::new(0));
        let collection_sender = spawn_collection_worker(
            proxy.clone(),
            account_names,
            Arc::clone(&collection_generation),
        );
        let message_sender = spawn_message_worker(proxy.clone());
        let synced_accounts = config
                .accounts
            .iter()
            .filter(|account| {
                account.enabled && pushes_to_server(account.incoming.protocol)
            })
            .cloned()
            .collect();
        let mark_sender = spawn_mark_worker(proxy.clone(), synced_accounts);
        let rules_sender = spawn_rules_worker(proxy.clone());
        let store_write = spawn_store_write_worker(proxy.clone());
        let outbox = spawn_outbox_worker(proxy.clone(), config.accounts.clone());
        let badge_sender = spawn_badge_worker(proxy.clone());
        let rewrite_sender = spawn_rewrite_worker(proxy.clone());
        let action_epoch = Arc::new(AtomicU64::new(0));
        let action_sender = spawn_action_worker(proxy.clone(), Arc::clone(&action_epoch));
        let action_command_sender = spawn_action_command_worker(proxy.clone());
        let code_sender = spawn_code_worker(proxy.clone());
        let folder_sender = spawn_folder_worker(proxy.clone(), mark_sender.nudger());
        let workers = Workers {
            store_write,
            outbox,
            folder: folder_sender,
            search: search_sender,
            collection: collection_sender,
            message: message_sender,
            mark: mark_sender,
            rules: rules_sender,
            badge: badge_sender,
            rewrite: rewrite_sender,
            action: action_sender,
            action_command: action_command_sender,
            code: code_sender,
        };
        Spawned { workers, collection_generation, action_epoch }
    }
}

/// Starts the named thread a worker lives on and hands back the sending
/// end of its job queue. The thread ends when `serve` returns, which it
/// does once every sender is gone or the event loop has closed.
pub(crate) fn spawn_worker<J: Send + 'static>(
    name: &str,
    serve: impl FnOnce(mpsc::Receiver<J>) + Send + 'static,
) -> mpsc::Sender<J> {
    let (sender, receiver) = mpsc::channel::<J>();
    thread::Builder::new()
        .name(name.to_string())
        .spawn(move || serve(receiver))
        .unwrap_or_else(|error| panic!("spawn {name} worker: {error}"));
    sender
}

/// The connection a worker reads the store over, or why there is none. A
/// worker keeps the refusal and answers every job with it, so the window
/// hears about a store it cannot open instead of waiting on it.
pub(crate) fn read_only_store() -> Result<EmailStore, String> {
    EmailStore::open_read_only(EmailStore::default_path()).map_err(|error| error.to_string())
}

/// Latest-wins: the newest job waiting behind `first`, or `first` itself.
/// The jobs skipped were asked for by a reader who has already moved on.
pub(crate) fn drain_latest<T>(receiver: &mpsc::Receiver<T>, first: T) -> T {
    let mut latest = first;
    while let Ok(newer) = receiver.try_recv() {
        latest = newer;
    }
    latest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_waiting_job_wins_and_the_queue_is_left_empty() {
        let (sender, receiver) = mpsc::channel();
        for job in [2, 3, 4] {
            sender.send(job).unwrap();
        }
        assert_eq!(drain_latest(&receiver, 1), 4);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_job_with_nothing_behind_it_is_the_one_served() {
        let (_sender, receiver) = mpsc::channel::<u8>();
        assert_eq!(drain_latest(&receiver, 7), 7);
    }

    #[test]
    fn a_worker_serves_its_queue_on_a_thread_named_for_it() {
        let (answer, answered) = mpsc::channel();
        let sender = spawn_worker("test-worker", move |jobs: mpsc::Receiver<u8>| {
            let name = thread::current().name().map(str::to_string);
            for job in jobs {
                answer.send((name.clone(), job)).unwrap();
            }
        });
        sender.send(5).unwrap();
        assert_eq!(answered.recv().unwrap(), (Some("test-worker".to_string()), 5));
    }
}
