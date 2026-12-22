use super::*;

/// How many rows a view reads. Unbounded: the list paints only the band on
/// screen and measures only the rows in it, so a folder of a hundred
/// thousand costs the read and the rows in memory, not the frame.
pub(crate) const LIST_LIMIT: u32 = u32::MAX;

/// Rows a fresh folder/tag/account click paints before the rest of the page
/// is read. More than fills the pane at any usable window height, and on a
/// cold page cache it costs a fraction of the full read — the click lands on
/// a painted list instead of on a frozen one.
pub(crate) const LIST_FIRST_CHUNK: u32 = 60;


#[derive(Clone)]
pub(crate) struct CollectionJob {
    pub(crate) generation: u64,
    pub(crate) scope: MessageScope,
    pub(crate) preserve_scroll: bool,
    /// The window's count epoch when the job was asked for, handed back
    /// with the sidebar it reads.
    pub(crate) count_epoch: u64,
}

pub(crate) enum CollectionCommand {
    Load(CollectionJob),
    Refresh(CollectionJob),
    /// Applying a saved configuration replaces the accounts whose sidebar
    /// counts the worker computes; the worker itself keeps running.
    SetAccounts(Vec<String>),
    /// The `count` rules now in effect, which decide what number each folder
    /// shows. Sent whenever either rules file changes, just before the
    /// refresh that redraws the tree with them.
    SetCountRules(BadgeRules),
}

/// What the collection worker needs to answer a sidebar refresh, kept
/// across jobs and replaced by the `Set*` commands.
#[derive(Default)]
pub(crate) struct SidebarInputs {
    pub(crate) account_names: Vec<String>,
    pub(crate) count_rules: BadgeRules,
}

/// One account: its name, the numbers beside it, and its folders with
/// theirs. Every number list is one entry per counter, in the order
/// [`FolderCounts::paints`] gives them.
pub(crate) type AccountFolders = (String, Vec<u64>, Vec<(String, Vec<u64>)>);

/// The folder pane's rows. `filed` holds the folders rules file mail into:
/// a `file` path names no account, so one such folder stands for the mail
/// every account filed there and is drawn beside the accounts, not under
/// one. `accounts` holds each account with its own server folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SidebarFolders {
    pub(crate) filed: Vec<(String, Vec<u64>)>,
    pub(crate) accounts: Vec<AccountFolders>,
}

impl SidebarFolders {
    /// Moves the numbers by what a write changed, the way
    /// [`collection_sidebar`] lays a count out: an account's row, its own
    /// folders, and a filed folder summing every account. A place with no
    /// row here is not drawn, so it has nothing to move. Returns false when
    /// the delta was counted with a different set of counters than the tree
    /// holds, which only a recount can reconcile.
    pub(crate) fn apply_delta(&mut self, delta: &crate::rules::badge::CountDelta) -> bool {
        fn add(counts: &mut [u64], steps: &[i64]) -> bool {
            if counts.len() != steps.len() {
                return false;
            }
            for (count, step) in counts.iter_mut().zip(steps) {
                *count = count.saturating_add_signed(*step);
            }
            true
        }
        let mut fits = true;
        for (name, steps) in &delta.accounts {
            if let Some((_, counts, _)) = self.accounts.iter_mut().find(|(account, _, _)| account == name) {
                fits &= add(counts, steps);
            }
        }
        for ((name, path), steps) in &delta.folders {
            if let Some((_, _, entries)) = self.accounts.iter_mut().find(|(account, _, _)| account == name)
                && let Some((_, counts)) = entries.iter_mut().find(|(entry, _)| entry == path)
            {
                fits &= add(counts, steps);
            }
            if let Some((_, counts)) = self.filed.iter_mut().find(|(filed, _)| filed == path) {
                fits &= add(counts, steps);
            }
        }
        fits
    }
}

/// The folder tree, how its counters are drawn, the tag tree, and the
/// folder paths a `file ... sort` rule ranks. The tree keeps those in the
/// order they arrive in.
pub(crate) type SidebarData = (SidebarFolders, Vec<CountPaint>, Vec<(String, u64)>, Vec<String>);

/// What a filed folder's row key reads `folder:<account>:` as: no account
/// at all, which is what tells [`FolderRef::from_key`] the row names no
/// server folder and the pane's folder commands to leave it alone.
pub(crate) const FILED_KEY_PREFIX: &str = "folder::";

pub(crate) struct CollectionResult {
    pub(crate) job: CollectionJob,
    pub(crate) rows: Result<Vec<ListedRow>, String>,
    /// A first screenful; the full page for the same job follows. Only the
    /// full page settles the selection, so a partial never steals it.
    pub(crate) partial: bool,
}

/// Owns all SQLite reads needed to change the visible collection. The UI only
/// changes selection state and submits a latest-wins job, so synchronization
/// and large folders cannot block pointer handling or painting.
pub(crate) fn spawn_collection_worker(
    proxy: EventLoopProxy<UserEvent>,
    account_names: Vec<String>,
    requested: Arc<AtomicU64>,
) -> mpsc::Sender<CollectionCommand> {
    spawn_worker("message-collection", move |receiver: mpsc::Receiver<CollectionCommand>| {
        let mut sidebar_inputs =
            SidebarInputs { account_names, count_rules: BadgeRules::default() };
        let store = read_only_store();
        // The generation the worker is currently reading for. The UI
        // raises `requested` on every click, so the abort check below
        // sees a superseded scan on its next few thousand VM steps and
        // drops it rather than reading a page nobody will look at.
        let running = Arc::new(AtomicU64::new(0));
        if let Ok(store) = &store {
            let requested = Arc::clone(&requested);
            let running = Arc::clone(&running);
            let armed = store.abort_when(move || {
                requested.load(Ordering::Relaxed) != running.load(Ordering::Relaxed)
            });
            if let Err(error) = armed {
                // Without it a superseded read merely finishes unheard.
                crate::debug_log!("{}", crate::labels::diagnostics::warning_collection_reads_not_cancellable(&error));
            }
        }
        while let Ok(command) = receiver.recv() {
            let mut latest = None;
            let mut refresh_sidebar = false;
            collect_collection_command(command, &mut latest, &mut refresh_sidebar, &mut sidebar_inputs);
            while let Ok(command) = receiver.try_recv() {
                collect_collection_command(command, &mut latest, &mut refresh_sidebar, &mut sidebar_inputs);
            }
            let Some(job) = latest else { continue };
            let mut send = |event| proxy.send_event(event).is_ok();
            let open = serve_collection_job(
                &store,
                job,
                refresh_sidebar,
                &sidebar_inputs,
                &running,
                &requested,
                &mut send,
            );
            if !open {
                break;
            }
        }
    })
}

/// Reads one collection job and hands its results to `send`, which answers
/// false once the event loop is gone. Returns whether it still is.
///
/// A refresh sends the sidebar before the rows. The rows are the open list
/// in full, and on a large one they take far longer than the counts; a mark
/// filing a message under a counted folder waited out that whole read before
/// its number moved.
pub(crate) fn serve_collection_job(
    store: &Result<EmailStore, String>,
    job: CollectionJob,
    refresh_sidebar: bool,
    sidebar_inputs: &SidebarInputs,
    running: &AtomicU64,
    requested: &AtomicU64,
    send: &mut dyn FnMut(UserEvent) -> bool,
) -> bool {
    running.store(job.generation, Ordering::Relaxed);
    let superseded = || requested.load(Ordering::Relaxed) != job.generation;

    // A fresh click paints a screenful first. A refresh keeps its rows and
    // scroll position, so it goes in one read.
    if !job.preserve_scroll {
        let rows = store.as_ref().map_err(Clone::clone).and_then(|store| {
            collection_rows(store, &job.scope, LIST_FIRST_CHUNK).map_err(|error| error.to_string())
        });
        if superseded() {
            return true;
        }
        let partial = CollectionResult { job: job.clone(), rows, partial: true };
        if !send(UserEvent::CollectionFinished(partial)) {
            return false;
        }
    }

    if refresh_sidebar {
        // Sidebar counts answer the store, not the click, so they must
        // survive a click that supersedes the rows — disarm the abort check
        // while reading them.
        running.store(requested.load(Ordering::Relaxed), Ordering::Relaxed);
        let sidebar = store.as_ref().map_err(Clone::clone).and_then(|store| {
            collection_sidebar(store, sidebar_inputs).map_err(|error| error.to_string())
        });
        if !send(UserEvent::SidebarRefreshed { epoch: job.count_epoch, sidebar }) {
            return false;
        }
        running.store(job.generation, Ordering::Relaxed);
    }

    let rows = store.as_ref().map_err(Clone::clone).and_then(|store| {
        collection_rows(store, &job.scope, LIST_LIMIT).map_err(|error| error.to_string())
    });
    if superseded() {
        return true;
    }
    send(UserEvent::CollectionFinished(CollectionResult { job, rows, partial: false }))
}

pub(crate) fn collect_collection_command(
    command: CollectionCommand,
    latest: &mut Option<CollectionJob>,
    refresh_sidebar: &mut bool,
    sidebar: &mut SidebarInputs,
) {
    match command {
        CollectionCommand::Load(job) => *latest = Some(job),
        CollectionCommand::Refresh(job) => {
            *latest = Some(job);
            *refresh_sidebar = true;
        }
        CollectionCommand::SetAccounts(ids) => sidebar.account_names = ids,
        CollectionCommand::SetCountRules(rules) => sidebar.count_rules = rules,
    }
}

pub(crate) fn collection_rows(
    store: &EmailStore,
    scope: &MessageScope,
    limit: u32,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    match scope {
        MessageScope::Recent => store.list_recent(limit),
        MessageScope::Account { name } => store.list_account(name, limit),
        MessageScope::Folder { account: Some(account), path } => {
            store.list_account_folder(account, path, limit)
        }
        MessageScope::Folder { account: None, path } => store.list_folder(path, limit),
        MessageScope::Tag(tag) => store.list_tag(tag, limit),
        MessageScope::Query(_) => unreachable!("queries use the search worker"),
    }
}

/// Applies one mark's worth of movement to the sidebar counts: each site
/// takes one off its account and off every folder counting it (or adds one,
/// when the mark is `unread`). Folders the sidebar does not list — hidden
/// ones, another account's — are simply absent and left alone. The caller
/// has already established that the counters count unread mail, so a mark
/// is what moves them.
pub(crate) fn shift_folder_counts(folders: &mut SidebarFolders, sites: &[CountSite], read: bool) {
    let shift = |counts: &mut Vec<u64>| {
        for count in counts.iter_mut() {
            *count = if read { count.saturating_sub(1) } else { *count + 1 };
        }
    };
    for site in sites {
        // A filed folder holds one row for every account, so the mark
        // moves it whichever account the message sits in.
        for (path, counts) in folders.filed.iter_mut() {
            if site.paths.iter().any(|marked| marked == path) {
                shift(counts);
            }
        }
        let Some((_, account_counts, entries)) =
            folders.accounts.iter_mut().find(|(name, _, _)| *name == site.account)
        else {
            continue;
        };
        shift(account_counts);
        for (path, counts) in entries.iter_mut() {
            if site.paths.iter().any(|marked| marked == path) {
                shift(counts);
            }
        }
    }
}

/// The folder tree and the tag tree as the store and the `count` rules
/// describe them. The folders are whatever the account lists; the numbers
/// beside them are the matches of the rules asking to count on folders, so
/// a store with no such rule lists its folders bare.
pub(crate) fn collection_sidebar(
    store: &EmailStore,
    inputs: &SidebarInputs,
) -> Result<SidebarData, Box<dyn Error>> {
    let counts = inputs.count_rules.folder_counts(store, chrono::Utc::now().timestamp())?;
    // A place no counter reached still lists one zero per counter, so the
    // tree can read a row's numbers by their counter's position.
    let bare = vec![0; counts.paints.len()];
    let accounts = inputs
        .account_names
        .iter()
        .map(|name| {
            let entries = store
                .account_folder_paths(name)?
                .into_iter()
                .map(|path| {
                    let numbers = counts
                        .folders
                        .get(&(name.clone(), path.clone()))
                        .cloned()
                        .unwrap_or_else(|| bare.clone());
                    (path, numbers)
                })
                .collect();
            let account = counts.accounts.get(name).cloned().unwrap_or_else(|| bare.clone());
            Ok((name.clone(), account, entries))
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    // The counters answer per account, and a filed folder is one row over
    // all of them: a message belongs to one account, so adding the accounts
    // up counts it once.
    let filed = store
        .filed_folder_paths()?
        .into_iter()
        .map(|path| {
            let mut numbers = bare.clone();
            for name in &inputs.account_names {
                if let Some(counted) = counts.folders.get(&(name.clone(), path.clone())) {
                    for (total, one) in numbers.iter_mut().zip(counted) {
                        *total += one;
                    }
                }
            }
            (path, numbers)
        })
        .collect();
    let folders = SidebarFolders { filed, accounts };
    Ok((folders, counts.paints, store.tags_with_counts()?, store.ranked_folder_paths()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_commands_keep_the_latest_directory_during_refresh() {
        let mut latest = None;
        let mut refresh_sidebar = false;
        let mut sidebar = SidebarInputs { account_names: vec!["1".into()], ..Default::default() };
        collect_collection_command(
            CollectionCommand::Refresh(CollectionJob {
                generation: 1,
                scope: MessageScope::Folder {
                    account: Some("1".to_string()),
                    path: "old".into(),
                },
                preserve_scroll: true,
                count_epoch: 0,
            }),
            &mut latest,
            &mut refresh_sidebar,
            &mut sidebar,
        );
        collect_collection_command(
            CollectionCommand::Load(CollectionJob {
                generation: 2,
                scope: MessageScope::Folder {
                    account: Some("1".to_string()),
                    path: "clicked".into(),
                },
                preserve_scroll: false,
                count_epoch: 0,
            }),
            &mut latest,
            &mut refresh_sidebar,
            &mut sidebar,
        );

        let latest = latest.expect("latest collection job");
        assert_eq!(latest.generation, 2);
        assert_eq!(
            latest.scope,
            MessageScope::Folder {
                account: Some("1".to_string()),
                path: "clicked".into(),
            }
        );
        assert!(refresh_sidebar);
    }

    /// Which events one job sends, in order: "sidebar", or "rows"/"partial".
    fn served(preserve_scroll: bool, refresh_sidebar: bool) -> Vec<&'static str> {
        use std::sync::atomic::AtomicU64;
        let job = CollectionJob {
            generation: 1,
            scope: MessageScope::Recent,
            preserve_scroll,
            count_epoch: 0,
        };
        let store = Err("no store in this test".to_string());
        let (running, requested) = (AtomicU64::new(0), AtomicU64::new(1));
        let mut events = Vec::new();
        let mut send = |event| {
            events.push(match event {
                UserEvent::SidebarRefreshed { .. } => "sidebar",
                UserEvent::CollectionFinished(result) if result.partial => "partial",
                UserEvent::CollectionFinished(_) => "rows",
                _ => "other",
            });
            true
        };
        let inputs = SidebarInputs::default();
        assert!(serve_collection_job(
            &store,
            job,
            refresh_sidebar,
            &inputs,
            &running,
            &requested,
            &mut send,
        ));
        events
    }

    #[test]
    fn a_refresh_sends_the_sidebar_before_the_rows() {
        assert_eq!(served(true, true), ["sidebar", "rows"]);
        assert_eq!(served(false, true), ["partial", "sidebar", "rows"]);
        assert_eq!(served(true, false), ["rows"]);
    }

    #[test]
    fn a_superseded_refresh_still_sends_its_sidebar() {
        use std::sync::atomic::AtomicU64;
        let job = CollectionJob {
            generation: 1,
            scope: MessageScope::Recent,
            preserve_scroll: true,
            count_epoch: 0,
        };
        let store = Err("no store in this test".to_string());
        // A newer click has already been requested.
        let (running, requested) = (AtomicU64::new(0), AtomicU64::new(2));
        let mut events = Vec::new();
        let mut send = |event| {
            events.push(matches!(event, UserEvent::SidebarRefreshed { .. }));
            true
        };
        let inputs = SidebarInputs::default();
        serve_collection_job(&store, job, true, &inputs, &running, &requested, &mut send);
        assert_eq!(events, [true], "the counts arrive, the stale rows do not");
    }

    #[test]
    fn set_accounts_replaces_the_sidebar_account_set_without_queuing_a_job() {
        let mut latest = None;
        let mut refresh_sidebar = false;
        let mut sidebar = SidebarInputs { account_names: vec!["1".into(), "2".into()], ..Default::default() };
        collect_collection_command(
            CollectionCommand::SetAccounts(vec!["3".into()]),
            &mut latest,
            &mut refresh_sidebar,
            &mut sidebar,
        );
        assert_eq!(sidebar.account_names, vec!["3".to_string()]);
        assert!(latest.is_none());
        assert!(!refresh_sidebar);
    }
}

#[cfg(test)]
mod sidebar_count_tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn a_delta_moves_the_account_its_folders_and_the_filed_folder() {
        let mut folders = SidebarFolders {
            filed: vec![("Unread".into(), vec![3, 0])],
            accounts: vec![
                ("1".into(), vec![5, 1], vec![("INBOX".into(), vec![5, 1])]),
                ("2".into(), vec![2, 0], vec![("INBOX".into(), vec![2, 0])]),
            ],
        };
        let delta = crate::rules::badge::CountDelta {
            accounts: [("1".to_string(), vec![-1, 0])].into(),
            folders: [
                (("1".to_string(), "INBOX".to_string()), vec![-1, 0]),
                (("1".to_string(), "Unread".to_string()), vec![1, 0]),
                (("2".to_string(), "Unread".to_string()), vec![1, 0]),
                // A folder the tree does not draw moves nothing.
                (("1".to_string(), "Hidden".to_string()), vec![1, 1]),
            ]
            .into(),
        };

        assert!(folders.apply_delta(&delta));

        assert_eq!(folders.accounts[0].1, vec![4, 1]);
        assert_eq!(folders.accounts[0].2[0].1, vec![4, 1]);
        assert_eq!(folders.accounts[1].1, vec![2, 0], "account 2's own row did not move");
        assert_eq!(folders.filed[0].1, vec![5, 0], "the filed folder sums every account");
    }

    #[test]
    fn a_delta_for_other_counters_is_refused() {
        let mut folders = SidebarFolders {
            filed: vec![],
            accounts: vec![("1".into(), vec![5], vec![])],
        };
        let delta = crate::rules::badge::CountDelta {
            accounts: [("1".to_string(), vec![1, 1])].into(),
            folders: Default::default(),
        };
        assert!(!folders.apply_delta(&delta), "two counters cannot land on a tree of one");
    }

    fn counts() -> SidebarFolders {
        SidebarFolders {
            filed: vec![("Unread".into(), vec![4])],
            accounts: vec![
                (
                    "1".to_string(),
                    vec![5],
                    vec![("INBOX".into(), vec![3]), ("Work/Clients".into(), vec![2])],
                ),
                ("2".to_string(), vec![1], vec![("INBOX".into(), vec![1])]),
            ],
        }
    }

    #[test]
    fn a_read_mark_takes_one_off_every_count_holding_the_message() {
        let mut folders = counts();
        let sites = vec![CountSite {
            account: "1".to_string(),
            paths: vec!["INBOX".into(), "Work/Clients".into()],
        }];

        shift_folder_counts(&mut folders, &sites, true);

        assert_eq!(
            folders.accounts[0],
            ("1".to_string(), vec![4], vec![("INBOX".into(), vec![2]), ("Work/Clients".into(), vec![1])])
        );
        // The other account is unchanged.
        assert_eq!(folders.accounts[1], ("2".to_string(), vec![1], vec![("INBOX".into(), vec![1])]));
    }

    #[test]
    fn an_unread_mark_puts_the_message_back_on_the_counts() {
        let mut folders = counts();
        let sites = vec![CountSite { account: "2".to_string(), paths: vec!["INBOX".into()] }];

        shift_folder_counts(&mut folders, &sites, false);

        assert_eq!(folders.accounts[1], ("2".to_string(), vec![2], vec![("INBOX".into(), vec![2])]));
    }

    /// Counts the sidebar does not carry — a hidden folder, an account that
    /// is not listed — leave the rest of the tree alone.
    #[test]
    fn folders_outside_the_sidebar_are_skipped() {
        let mut folders = counts();
        let sites = vec![
            CountSite { account: "9".to_string(), paths: vec!["INBOX".into()] },
            CountSite { account: "1".to_string(), paths: vec!["[Gmail]/All Mail".into()] },
        ];

        shift_folder_counts(&mut folders, &sites, true);

        assert_eq!(
            folders.accounts[0],
            ("1".to_string(), vec![4], vec![("INBOX".into(), vec![3]), ("Work/Clients".into(), vec![2])])
        );
        assert_eq!(folders.accounts[1], ("2".to_string(), vec![1], vec![("INBOX".into(), vec![1])]));
    }

    /// The corpus reclassification and the collection refresh a commit
    /// triggers describe a store the marks still queued are about to change
    /// again, so only the last commit of a run reports itself finished.
    #[test]
    fn a_commit_with_marks_behind_it_is_not_the_end_of_the_run() {
        let worker = MarkWorker {
            sender: None,
            thread: None,
            pending: RefCell::new(
                vec![QueuedMark::default(), QueuedMark::default(), QueuedMark::default()].into(),
            ),
        };

        worker.committed();
        assert!(worker.queued());
        worker.committed();
        assert!(worker.queued());
        worker.committed();
        assert!(!worker.queued());
    }

    /// A run of marks outruns the worker, which commits one write and then
    /// pushes it to the server before taking the next: counts recounted in
    /// the middle of the run must still show the marks the reader has made.
    #[test]
    fn counts_read_from_the_store_keep_the_marks_it_has_not_committed_yet() {
        let queued = vec![
            // A tag, say: committed in its turn, but no unread count moves.
            QueuedMark::default(),
            QueuedMark {
                shift: Some(UnreadShift {
                    sites: vec![CountSite { account: "1".to_string(), paths: vec!["INBOX".into()] }],
                    read: true,
                }),
                paint: None,
                removed: HashSet::new(),
            },
        ];
        let worker = MarkWorker {
            sender: None,
            thread: None,
            pending: RefCell::new(queued.into()),
        };

        let mut folders = counts();
        worker.replay_shifts(&mut folders);
        assert_eq!(
            folders.accounts[0],
            ("1".to_string(), vec![4], vec![("INBOX".into(), vec![2]), ("Work/Clients".into(), vec![2])])
        );

        // Once both commits land the store speaks for the marks itself, and
        // replaying them again would take the same message off twice.
        worker.committed();
        worker.committed();
        let mut folders = counts();
        worker.replay_shifts(&mut folders);
        assert_eq!(folders, counts());
    }

    /// The same run of marks against the message pane: rows recounted — or
    /// re-listed by a synchronization pass — in the middle of it must not
    /// bring the unread dot back onto a message already marked read.
    #[test]
    fn rows_read_from_the_store_keep_the_marks_it_has_not_committed_yet() {
        // Both rows as the store still describes them: unread, unflagged.
        let row = |id: i64| ListedRow {
            folder: String::new(),
            has_attachment: false,
            note: None,
            id,
            date: 100 * id,
            from_name: None,
            from_addr: "sender@example.com".to_string(),
            subject: format!("message {id}"),
            unread: true,
            flagged: false,
            flag_color: 0,
            thread_id: id,
            parent_id: 0,
        };
        let rows = || vec![row(1), row(2)];
        let queued = vec![
            // A tag: no flag moves with it.
            QueuedMark::default(),
            QueuedMark {
                shift: None,
                paint: Some(FlagPaint::resolved(&rows(), &[1], Some(true), None, false, None)),
                removed: HashSet::new(),
            },
            QueuedMark {
                shift: None,
                paint: Some(FlagPaint::resolved(&rows(), &[2], None, None, true, None)),
                removed: HashSet::new(),
            },
        ];
        let worker =
            MarkWorker { sender: None, thread: None, pending: RefCell::new(queued.into()) };

        let mut listed = rows();
        worker.replay_paint(&mut listed);
        assert!(!listed[0].unread, "the mark the reader made is still on the row");
        assert!(listed[1].unread, "a message nothing was said about is left alone");
        assert!(listed[1].flagged, "the flag toggle applies to the store's own state");

        // Once the writes land the store carries them itself.
        worker.committed();
        worker.committed();
        worker.committed();
        let mut listed = rows();
        worker.replay_paint(&mut listed);
        assert!(listed[0].unread);
        assert!(!listed[1].flagged);
    }

    /// A mark reaches the tree on the keystroke and the store seconds later,
    /// so the number the keystroke put there has to give way to what the
    /// write actually did — including when the write did nothing at all.
    #[test]
    fn a_shift_stands_only_while_the_write_has_nothing_better_to_say() {
        // The write measured itself, so the real number takes over.
        assert!(UnreadShift::superseded(true, true));
        // The write failed. Nothing moved, and a shift left on the tree
        // counts mail the store never marked.
        assert!(UnreadShift::superseded(false, false));
        // The write landed but could not measure itself — a counting rule
        // reading `thread:`, say. The keystroke's guess is all there is
        // until the recount, so it stays.
        assert!(!UnreadShift::superseded(true, false));
    }

    /// The replay cannot tell a row read before the write it stands in for
    /// from one read after it: the store and the collection worker share a
    /// database, so a refresh can see a commit the window has not been told
    /// about yet. Painting a mark onto rows that already carry it has to
    /// leave them as they are — a toggle replayed as an instruction would
    /// put the flag back.
    #[test]
    fn a_mark_painted_onto_rows_that_already_carry_it_changes_nothing() {
        let row = |id: i64, unread: bool, flagged: bool, color: u8| ListedRow {
            folder: String::new(),
            has_attachment: false,
            note: None,
            id,
            date: 100 * id,
            from_name: None,
            from_addr: "sender@example.com".to_string(),
            subject: format!("message {id}"),
            unread,
            flagged,
            flag_color: color,
            thread_id: id,
            parent_id: 0,
        };
        // As the reader found them: one unread, one carrying a numbered flag.
        let before = || vec![row(1, true, false, 0), row(2, false, true, 3)];
        let state = |rows: &[ListedRow]| {
            rows.iter().map(|row| (row.unread, row.flagged, row.flag_color)).collect::<Vec<_>>()
        };
        let marks = [
            FlagPaint::resolved(&before(), &[1, 2], Some(true), None, true, None),
            FlagPaint::resolved(&before(), &[1], Some(false), Some(true), false, Some(2)),
            FlagPaint::resolved(&before(), &[2], None, Some(false), false, Some(0)),
        ];

        for paint in &marks {
            let mut once = before();
            paint.apply(&mut once);
            let mut twice = before();
            paint.apply(&mut twice);
            paint.apply(&mut twice);
            assert_eq!(
                state(&once),
                state(&twice),
                "a second painting of the same mark moved a row",
            );
        }
    }

    /// `m D` drops the row at the keystroke. Rows a refresh read before the
    /// delete committed still carry it, and must not paint it back.
    #[test]
    fn rows_read_from_the_store_leave_out_what_a_queued_delete_dropped() {
        let row = |id: i64| ListedRow {
            folder: String::new(),
            has_attachment: false,
            note: None,
            id,
            date: 100 * id,
            from_name: None,
            from_addr: "sender@example.com".to_string(),
            subject: format!("message {id}"),
            unread: true,
            flagged: false,
            flag_color: 0,
            thread_id: id,
            parent_id: 0,
        };
        let queued = vec![QueuedMark { removed: [2].into_iter().collect(), ..QueuedMark::default() }];
        let worker =
            MarkWorker { sender: None, thread: None, pending: RefCell::new(queued.into()) };

        let mut listed = vec![row(1), row(2), row(3)];
        worker.replay_paint(&mut listed);
        assert_eq!(listed.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 3]);

        // Committed: the store no longer lists the row itself.
        worker.committed();
        let mut listed = vec![row(1), row(3)];
        worker.replay_paint(&mut listed);
        assert_eq!(listed.len(), 2);
    }

    /// A count already at zero — the store and the screen disagreeing for a
    /// frame — must not wrap around to a huge number.
    #[test]
    fn a_zero_count_stays_at_zero() {
        let mut folders = SidebarFolders {
            filed: Vec::new(),
            accounts: vec![("1".to_string(), vec![0u64], vec![("INBOX".to_string(), vec![0u64])])],
        };
        let sites = vec![CountSite { account: "1".to_string(), paths: vec!["INBOX".into()] }];

        shift_folder_counts(&mut folders, &sites, true);

        assert_eq!(folders.accounts[0], ("1".to_string(), vec![0], vec![("INBOX".into(), vec![0])]));
    }

    /// A filed folder is one row for the whole store, so a mark on either
    /// account's mail moves it — the account rows below only see their own.
    #[test]
    fn a_filed_folder_counts_every_account_that_filed_there() {
        let mut folders = counts();
        let sites = vec![
            CountSite { account: "1".to_string(), paths: vec!["INBOX".into(), "Unread".into()] },
            CountSite { account: "2".to_string(), paths: vec!["INBOX".into(), "Unread".into()] },
        ];

        shift_folder_counts(&mut folders, &sites, true);

        assert_eq!(folders.filed, vec![("Unread".to_string(), vec![2])]);
        assert_eq!(folders.accounts[0].2[0], ("INBOX".to_string(), vec![2]));
        assert_eq!(folders.accounts[1].2[0], ("INBOX".to_string(), vec![0]));
    }
}
