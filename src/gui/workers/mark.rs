use super::*;

/// What one mark does to the sidebar counts, held until that mark's write
/// commits. A mark reaches the screen at once but the store only later, so
/// counts read from the store in between predate it.
#[derive(Clone)]
pub(crate) struct UnreadShift {
    pub(crate) sites: Vec<CountSite>,
    pub(crate) read: bool,
}

impl UnreadShift {
    /// Whether the shift comes off the counts now that the write it stood in
    /// for has reported back.
    ///
    /// A write that can say how far it moved the counters replaces the
    /// stand-in with the real number. A write that failed moved them
    /// nowhere, so a shift left standing counts mail the store never marked.
    /// Between the two sits a write that landed without being able to
    /// measure itself: the keystroke's guess is the closest thing to an
    /// answer there is until the recount arrives, so it stays.
    pub(crate) fn superseded(committed: bool, measured: bool) -> bool {
        measured || !committed
    }
}

/// What one mark did to the rows on screen, held until that mark's write
/// commits. The same reason as [`UnreadShift`], for the message pane: rows
/// read from the store in between predate the mark, so a refresh landing
/// there would paint the unread dot back onto a message the reader has
/// already marked read.
#[derive(Clone)]
pub(crate) struct FlagPaint {
    pub(crate) ids: HashSet<i64>,
    pub(crate) read: Option<bool>,
    /// The flag and its number each message is left carrying, and the only
    /// place the flag is described: a toggle is resolved against the rows
    /// when the mark is made rather than carried as an instruction, so that
    /// painting it a second time paints the same thing. The replay below
    /// cannot tell a row read before the write from one read after it, and
    /// `!row.flagged` applied twice is the flag back where it started.
    /// Empty when the mark said nothing about the flag.
    pub(crate) flags: HashMap<i64, (bool, u8)>,
}

impl FlagPaint {
    /// What one mark leaves on the rows it reaches, with the flag resolved
    /// from the rows the reader is looking at.
    pub(crate) fn resolved(
        rows: &[ListedRow],
        ids: &[i64],
        read: Option<bool>,
        flagged: Option<bool>,
        toggle_flagged: bool,
        color: Option<u8>,
    ) -> FlagPaint {
        let ids: HashSet<i64> = ids.iter().copied().collect();
        let flags = rows
            .iter()
            .filter(|row| ids.contains(&row.id))
            .filter_map(|row| {
                // Toggling lands on the plain flag either way.
                let state =
                    if toggle_flagged { (!row.flagged, 0) } else { (flagged?, color.unwrap_or(0)) };
                Some((row.id, state))
            })
            .collect();
        FlagPaint { ids, read, flags }
    }

    pub(crate) fn apply(&self, rows: &mut [ListedRow]) {
        for row in rows.iter_mut() {
            if let Some(read) = self.read.filter(|_| self.ids.contains(&row.id)) {
                row.unread = !read;
            }
            if let Some(&(flagged, color)) = self.flags.get(&row.id) {
                row.flagged = flagged;
                row.flag_color = color;
            }
        }
    }
}

/// The messages one mark acts on.
///
/// `m` is the key for the selection: the selected message on its own, or
/// every Space-marked message once any are marked, since marking several
/// is how a selection of more than one is made. `M` is the whole view
/// whatever is marked, so there is always a key that reaches every message
/// on screen.
pub(crate) fn marked_ids(
    target: MarkTarget,
    rows: &[ListedRow],
    selected: Option<i64>,
    marked: &HashSet<i64>,
) -> Vec<i64> {
    match target {
        MarkTarget::Selected if !marked.is_empty() => {
            rows.iter().map(|row| row.id).filter(|id| marked.contains(id)).collect()
        }
        MarkTarget::Selected => selected.into_iter().collect(),
        MarkTarget::View => rows.iter().map(|row| row.id).collect(),
    }
}

/// What one queued mark still owes the screen: the counts it moved, the
/// rows it painted and the rows it took off the list. All are absent for a
/// command that moves none of them.
#[derive(Clone, Default)]
pub(crate) struct QueuedMark {
    pub(crate) shift: Option<UnreadShift>,
    pub(crate) paint: Option<FlagPaint>,
    /// Rows a delete dropped from the list at the keystroke; a refresh
    /// that read the store before its commit still lists them.
    pub(crate) removed: HashSet<i64>,
}

pub(crate) struct MarkWorker {
    pub(crate) sender: Option<mpsc::Sender<MarkCommand>>,
    pub(crate) thread: Option<thread::JoinHandle<()>>,
    /// One entry per queued command, in the order the worker commits them.
    /// The worker pushes on a thread of its own, so entries sit here for
    /// the write, not for the network.
    pub(crate) pending: RefCell<VecDeque<QueuedMark>>,
}

/// The mark worker has gone, and the command with it.
#[derive(Debug)]
pub(crate) struct MarkWorkerStopped;

impl std::fmt::Display for MarkWorkerStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("message mark worker stopped")
    }
}

impl Error for MarkWorkerStopped {}

impl MarkWorker {
    /// A sender another worker keeps, to nudge the push thread after a
    /// write of its own. It bypasses the queue above, so only `Nudge`
    /// belongs on it.
    pub(crate) fn nudger(&self) -> mpsc::Sender<MarkCommand> {
        self.sender.clone().expect("mark worker already stopped")
    }

    pub(crate) fn send(&self, command: MarkCommand) -> Result<(), MarkWorkerStopped> {
        self.send_marking(command, QueuedMark::default())
    }

    pub(crate) fn send_marking(
        &self,
        command: MarkCommand,
        queued: QueuedMark,
    ) -> Result<(), MarkWorkerStopped> {
        // Accounts are swapped in the worker without a commit, and a nudge
        // writes nothing, so neither is a step the queue below waits for.
        let counted = !matches!(
            command,
            MarkCommand::SetAccounts(_)
                | MarkCommand::SetCountRules(_)
                | MarkCommand::Nudge
                | MarkCommand::Stop
        );
        self.sender.as_ref().expect("mark worker already stopped").send(command).map_err(|_| MarkWorkerStopped)?;
        if counted {
            self.pending.borrow_mut().push_back(queued);
        }
        Ok(())
    }

    /// Called for each commit the worker announces, retiring what that
    /// command owed the screen: the store now carries it.
    pub(crate) fn committed(&self) -> Option<QueuedMark> {
        self.pending.borrow_mut().pop_front()
    }

    /// True while further writes are still queued behind the one just
    /// committed. What a commit triggers — the rules run over the corpus and
    /// the collection refresh — describes a store that is about to change
    /// again, so a run of marks does it once, at its end.
    pub(crate) fn queued(&self) -> bool {
        !self.pending.borrow().is_empty()
    }

    /// Re-applies the marks the store has not committed yet to counts just
    /// read from it, so a refresh in the middle of a run of marks does not
    /// bounce the tree back to the numbers the reader already moved past.
    pub(crate) fn replay_shifts(&self, folders: &mut SidebarFolders) {
        for shift in self.pending.borrow().iter().filter_map(|queued| queued.shift.as_ref()) {
            shift_folder_counts(folders, &shift.sites, shift.read);
        }
    }

    /// The same, for rows just read from the store: a refresh in the middle
    /// of a run of marks must not bring back the unread dot the reader
    /// pressed `m r` on, nor the row they pressed `m D` on.
    pub(crate) fn replay_paint(&self, rows: &mut Vec<ListedRow>) {
        let pending = self.pending.borrow();
        if pending.iter().any(|queued| !queued.removed.is_empty()) {
            rows.retain(|row| !pending.iter().any(|queued| queued.removed.contains(&row.id)));
        }
        for paint in pending.iter().filter_map(|queued| queued.paint.as_ref()) {
            paint.apply(rows);
        }
    }

    /// `Stop` queues behind the writes already sent, so the worker drains
    /// them and ends; joining keeps process exit from losing the last mark.
    /// Dropping the sender is not enough to end it: the folder worker keeps
    /// a nudger, and the window still holds that worker when it quits.
    pub(crate) fn shutdown(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(MarkCommand::Stop);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for MarkWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) enum MarkCommand {
    Flags {
        message_ids: Vec<i64>,
        read: Option<bool>,
        flagged: Option<bool>,
        toggle_flagged: bool,
        /// The numbered flag to leave the messages carrying, when the mark
        /// picked one.
        color: Option<u8>,
    },
    Move {
        message_ids: Vec<i64>,
        account: String,
        target: String,
    },
    /// Moves each message to its own account's trash folder.
    Delete {
        message_ids: Vec<i64>,
    },
    /// Moves each message to its own account's archive folder.
    Archive {
        message_ids: Vec<i64>,
    },
    /// Adds a manual tag to each message. Local only — tags never reach
    /// the server, so nothing is queued for a push.
    Tag {
        message_ids: Vec<i64>,
        tag: String,
    },
    /// Leaves each message with exactly these tag edits: the names in
    /// `add` put on by hand, the ones in `remove` taken off by hand, and
    /// no other edit of the user's. Local only, like `Tag`.
    EditTags {
        message_ids: Vec<i64>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// Leaves each message with this note, or with none when it is blank.
    /// Local only, like `Tag`.
    Note {
        message_ids: Vec<i64>,
        note: String,
    },
    /// Applying a saved configuration replaces the accounts whose pending
    /// flags/moves the worker pushes; the worker itself keeps running.
    SetAccounts(Vec<Account>),
    /// Something else wrote the event log — a folder command, a sent
    /// letter's copy — and the push thread should send what is owed.
    Nudge,
    /// The `count` rules the sidebar numbers come from, so a write can say
    /// how far it moved them.
    SetCountRules(BadgeRules),
    /// The window is quitting: the worker ends once what came before is
    /// written.
    Stop,
}

impl MarkCommand {
    /// The messages whose counter contributions this write can change,
    /// measured before and after it. `None` for a write the counters cannot
    /// follow by message — a tag edit moves the tag tree's own numbers.
    pub(crate) fn counted_ids(&self) -> Option<&[i64]> {
        match self {
            MarkCommand::Flags { message_ids, .. }
            | MarkCommand::Move { message_ids, .. }
            | MarkCommand::Delete { message_ids }
            | MarkCommand::Archive { message_ids } => Some(message_ids),
            MarkCommand::Tag { .. }
            | MarkCommand::EditTags { .. }
            | MarkCommand::Note { .. }
            | MarkCommand::SetAccounts(_)
            | MarkCommand::SetCountRules(_)
            | MarkCommand::Nudge
            | MarkCommand::Stop => None,
        }
    }
}

/// Serializes flag writes away from the event-loop thread. SQLite's busy
/// timeout can wait for synchronization to finish its transaction without
/// freezing painting or turning a transient lock into an application error.
pub(crate) fn spawn_mark_worker(proxy: EventLoopProxy<UserEvent>, accounts: Vec<Account>) -> MarkWorker {
    let (sender, receiver) = mpsc::channel::<MarkCommand>();
    let thread = thread::Builder::new()
        .name("message-mark".to_string())
        .spawn(move || {
            let mut accounts = accounts;
            let mut count_rules = BadgeRules::default();
            let mut store = EmailStore::open_default().map_err(|error| error.to_string());
            let finished = proxy.clone();
            let (push, pusher) = spawn_push_worker(push_owed_events, move |result| {
                let _ = finished.send_event(UserEvent::MarkFinished(result));
            });
            let mut queue = MarkQueue::new(receiver);
            while let Some(run) = queue.next_run() {
                // Marks never wait on the server. The store is the reader's
                // state: a mark that waited behind a server round trip would
                // be a keystroke the store does not know about yet, and every
                // read in between — a refresh, a synchronization pass, the
                // sidebar counters — would describe the message as it was
                // before it. The push runs on its own thread and reads what
                // is owed from the event log, so it needs nothing from here
                // but a nudge.
                let mut any_committed = false;
                for command in run {
                    let command = match command {
                        MarkCommand::SetAccounts(new) => {
                            accounts = new;
                            continue;
                        }
                        MarkCommand::SetCountRules(rules) => {
                            count_rules = rules;
                            continue;
                        }
                        MarkCommand::Nudge => {
                            any_committed = true;
                            continue;
                        }
                        other => other,
                    };
                    let committed = commit_mark(&mut store, &accounts, &count_rules, &command, &proxy);
                    any_committed |= committed;
                }
                if any_committed {
                    let _ = push.send(accounts.clone());
                }
            }
            // The last marks still reach the server before the process
            // exits: the push thread drains its nudges once this one is gone.
            drop(push);
            let _ = pusher.join();
        })
        .expect("spawn message mark worker");
    MarkWorker {
        sender: Some(sender),
        thread: Some(thread),
        pending: RefCell::new(VecDeque::new()),
    }
}

/// The mark worker's inbox, read a run at a time: a run is what arrived
/// while the worker was busy, and it pushes once at its end. `Stop` closes
/// the queue for good, whoever still holds a sender.
struct MarkQueue {
    receiver: mpsc::Receiver<MarkCommand>,
    stopped: bool,
}

impl MarkQueue {
    fn new(receiver: mpsc::Receiver<MarkCommand>) -> Self {
        Self { receiver, stopped: false }
    }

    /// Waits for the next command and yields it with those queued behind
    /// it. `None` once `Stop` was read or every sender is gone.
    fn next_run(&mut self) -> Option<impl Iterator<Item = MarkCommand> + '_> {
        if self.stopped {
            return None;
        }
        let first = self.receiver.recv().ok()?;
        let receiver = &self.receiver;
        let stopped = &mut self.stopped;
        Some(
            std::iter::successors(Some(first), move |_| receiver.try_recv().ok()).take_while(
                move |command| {
                    *stopped = matches!(command, MarkCommand::Stop);
                    !*stopped
                },
            ),
        )
    }
}

/// Starts the thread that sends the event log to the servers. Each nudge
/// carries the accounts as they stand; nudges that arrive while a push is
/// out are answered by one push after it, since a push sends everything the
/// log owes rather than the marks that nudged it.
fn spawn_push_worker<T: Send + 'static>(
    mut push: impl FnMut(&mut Option<EmailStore>, &T) -> Result<(), String> + Send + 'static,
    report: impl Fn(Result<(), String>) + Send + 'static,
) -> (mpsc::Sender<T>, thread::JoinHandle<()>) {
    let (sender, receiver) = mpsc::channel::<T>();
    let thread = thread::Builder::new()
        .name("message-push".to_string())
        .spawn(move || {
            // Its own connection: a write the push makes waits on SQLite's
            // lock, never on the mark thread.
            let mut store = None;
            while let Ok(mut accounts) = receiver.recv() {
                while let Ok(newer) = receiver.try_recv() {
                    accounts = newer;
                }
                // Once shutdown starts the event loop may reject
                // notifications; later nudges are pushed regardless.
                report(push(&mut store, &accounts));
            }
        })
        .expect("spawn message push worker");
    (sender, thread)
}

/// Sends every account the events it owes its server.
fn push_owed_events(store: &mut Option<EmailStore>, accounts: &Vec<Account>) -> Result<(), String> {
    if store.is_none() {
        *store = Some(EmailStore::open_default().map_err(|error| error.to_string())?);
    }
    let store = store.as_mut().expect("opened above");
    // The long-lived synchronization connection may be blocked in IMAP IDLE
    // until the polling timeout. Use a short-lived connection here so the
    // user's action reaches the server immediately. The event log is kept
    // either way — a synchronization pass that fetched flags before this
    // push reached the server would otherwise undo the change when it
    // applies that stale snapshot; the store resolves the snapshot against
    // the events instead.
    for account in accounts {
        let owes = store.owes_push(&account.name).map_err(|error| error.to_string())?
            || store.owes_account_push(&account.name).map_err(|error| error.to_string())?;
        if !owes {
            continue;
        }
        match account.incoming.protocol {
            // POP3 keeps no per-message state a client may write, so there
            // is nothing to push: the events are settled where they stand.
            // Without this they would fall through to the IMAP connection
            // below and fail against a POP3 port.
            Protocol::Pop3 => {
                crate::sync::push_owed_events(store, account, &mut |_, _| Ok(true))
                    .map_err(|error| error.to_string())?;
            }
            Protocol::Jmap => {
                let client = crate::protocol::jmap_client::connect(account)
                    .map_err(|error| error.to_string())?;
                crate::sync::jmap::push_events(store, account, &client)
                    .map_err(|error| error.to_string())?;
            }
            _ => {
                let describe =
                    |error: Box<dyn Error>| crate::protocol::imap_client::describe_error(&*error);
                let mut session = crate::protocol::imap_client::connect(account).map_err(describe)?;
                sync::push_events(store, account, &mut session).map_err(describe)?;
                let _ = session.logout();
            }
        }
    }
    // Events the server has long been seen to carry, or never will be, go
    // now rather than with the next pass.
    store.sweep_settled_events().map_err(|error| error.to_string())?;
    Ok(())
}

/// Writes one mark to the store and announces the commit, with how far it
/// moved the sidebar counters. Returns whether the write landed; a failed
/// one is announced too, so the screen retires what it held for it.
fn commit_mark(
    store: &mut Result<EmailStore, String>,
    accounts: &[Account],
    count_rules: &BadgeRules,
    command: &MarkCommand,
    proxy: &EventLoopProxy<UserEvent>,
) -> bool {
    // The touched messages' share of the sidebar counters, before and
    // after the write: the difference is all the write moved.
    let now = chrono::Utc::now().timestamp();
    let touched = command.counted_ids();
    let measure = |store: &Result<EmailStore, String>, ids: &[i64]| {
        let store = store.as_ref().ok()?;
        count_rules.folder_counts_among(store, now, ids).ok().flatten()
    };
    let before = touched.and_then(|ids| measure(store, ids));
    let committed = store.as_mut().map_err(|error| error.clone()).and_then(|store| {
        let result = match command {
            MarkCommand::Flags { message_ids, read, flagged, toggle_flagged, color } => {
                if *toggle_flagged {
                    store.toggle_message_flagged(message_ids)
                } else {
                    store.set_message_flags(message_ids, *read, *flagged, *color)
                }
            }
            MarkCommand::Move { message_ids, account, target } => {
                store.move_messages(message_ids, account, target)
            }
            MarkCommand::Delete { message_ids } => store.delete_to_trash(accounts, message_ids),
            MarkCommand::Archive { message_ids } => store.archive_messages(accounts, message_ids),
            MarkCommand::Tag { message_ids, tag } => message_ids
                .iter()
                .try_for_each(|id| store.set_manual_tags(*id, std::slice::from_ref(tag), &[])),
            MarkCommand::EditTags { message_ids, add, remove } => {
                store.replace_manual_tags(message_ids, add, remove)
            }
            MarkCommand::Note { message_ids, note } => store.set_notes(message_ids, note),
            MarkCommand::SetAccounts(_)
            | MarkCommand::SetCountRules(_)
            | MarkCommand::Nudge
            | MarkCommand::Stop => {
                unreachable!("handled by the worker loop")
            }
        };
        result.map_err(|error| error.to_string())
    });
    let counts = match (&committed, &before, touched) {
        (Ok(()), Some(before), Some(ids)) => measure(store, ids)
            .map(|after| crate::rules::badge::CountDelta::between(before, &after)),
        _ => None,
    };
    // The counts and the rows read SQLite, so they are correct the moment
    // this commit lands. Announce it before the push, which talks to the
    // server and can take seconds.
    let landed = committed.is_ok();
    let _ = proxy.send_event(UserEvent::MarkCommitted { result: committed, counts });
    landed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64) -> ListedRow {
        ListedRow {
            folder: String::new(),
            has_attachment: false,
            note: None,
            id,
            date: 0,
            from_name: None,
            from_addr: String::new(),
            subject: String::new(),
            unread: false,
            flagged: false,
            flag_color: 0,
            thread_id: id,
            parent_id: 0,
        }
    }

    #[test]
    fn a_push_held_up_by_the_server_holds_up_no_mark_and_answers_the_run_once() {
        let (release, held) = mpsc::channel::<()>();
        let (started, pushes) = mpsc::channel::<usize>();
        let (reported, reports) = mpsc::channel::<Result<(), String>>();
        let (nudge, pusher) = spawn_push_worker(
            move |_, accounts: &usize| {
                started.send(*accounts).unwrap();
                // The server: the first push waits until the test lets it go.
                held.recv().ok();
                Ok(())
            },
            move |result| reported.send(result).unwrap(),
        );
        nudge.send(0).unwrap();
        assert_eq!(pushes.recv_timeout(Duration::from_secs(5)), Ok(0));
        // Marks committed while the first push is out nudge without waiting
        // on it; the last one carries the accounts as they now stand.
        for accounts in 1..=3 {
            nudge.send(accounts).unwrap();
        }
        release.send(()).unwrap();
        release.send(()).unwrap();
        // One push answers all three nudges.
        assert_eq!(pushes.recv_timeout(Duration::from_secs(5)), Ok(3));
        drop(nudge);
        pusher.join().unwrap();
        assert_eq!(reports.iter().count(), 2);
        assert!(pushes.try_recv().is_err());
    }

    #[test]
    fn shutdown_ends_the_worker_while_another_worker_holds_its_nudger() {
        let (finished, done) = mpsc::channel::<Vec<Option<Vec<i64>>>>();
        // A watchdog thread: a shutdown that deadlocks fails the test
        // instead of hanging it.
        thread::spawn(move || {
            let (sender, receiver) = mpsc::channel::<MarkCommand>();
            let (seen, handled) = mpsc::channel::<Option<Vec<i64>>>();
            let thread = thread::spawn(move || {
                let mut queue = MarkQueue::new(receiver);
                while let Some(run) = queue.next_run() {
                    for command in run {
                        seen.send(command.counted_ids().map(<[i64]>::to_vec)).unwrap();
                    }
                }
            });
            let mut worker = MarkWorker {
                sender: Some(sender),
                thread: Some(thread),
                pending: RefCell::new(VecDeque::new()),
            };
            // The folder worker's copy, alive for as long as the window is.
            let nudger = worker.nudger();
            worker.send(MarkCommand::Nudge).unwrap();
            let mark = MarkCommand::Flags {
                message_ids: vec![7],
                read: Some(true),
                flagged: None,
                toggle_flagged: false,
                color: None,
            };
            worker.send(mark).unwrap();
            worker.shutdown();
            drop(nudger);
            finished.send(handled.iter().collect()).unwrap();
        });
        let handled = done.recv_timeout(Duration::from_secs(5)).expect("shutdown returned");
        // The writes sent before the quit were still made.
        assert_eq!(handled, vec![None, Some(vec![7])]);
    }

    #[test]
    fn the_selection_key_follows_the_marks_and_the_view_key_does_not() {
        let rows: Vec<ListedRow> = (1..=4).map(row).collect();
        let none = HashSet::new();
        // Nothing marked: `m` is the one message being read.
        assert_eq!(marked_ids(MarkTarget::Selected, &rows, Some(2), &none), vec![2]);
        // Nothing marked and nothing selected leaves the mark no messages.
        assert!(marked_ids(MarkTarget::Selected, &rows, None, &none).is_empty());

        let marked: HashSet<i64> = [3, 1].into_iter().collect();
        // Marking several is how a selection of more than one is made, so
        // `m` acts on them and leaves the selected row out of it.
        assert_eq!(marked_ids(MarkTarget::Selected, &rows, Some(2), &marked), vec![1, 3]);
        // `M` is the whole view either way.
        assert_eq!(marked_ids(MarkTarget::View, &rows, Some(2), &marked), vec![1, 2, 3, 4]);
        assert_eq!(marked_ids(MarkTarget::View, &rows, Some(2), &none), vec![1, 2, 3, 4]);
        // A mark on a message the view no longer lists reaches nothing.
        let gone: HashSet<i64> = [9].into_iter().collect();
        assert!(marked_ids(MarkTarget::Selected, &rows, Some(2), &gone).is_empty());
    }
}
