use super::*;

/// One account's folder, as the pane's row keys spell it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderRef {
    pub(crate) account: String,
    pub(crate) path: String,
}

impl FolderRef {
    /// The folder a pane row stands for. An account row names no folder,
    /// and neither does a filed folder: it stands for no mailbox on any
    /// server, so nothing that creates, renames or hides one may take it.
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let (account, path) = key.strip_prefix("folder:")?.split_once(':')?;
        if account.is_empty() {
            return None;
        }
        Some(FolderRef { account: account.to_string(), path: path.to_string() })
    }
}

/// What the folder line does with the name it is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderEdit {
    Create { account: String },
    Rename(FolderRef),
}

/// A folder path with the delimiter its own name spells, ready for a child
/// name to be typed onto. Servers disagree on the delimiter, and the path
/// already on screen is the one thing that reports the server's.
pub(crate) fn child_prefix(path: &str) -> String {
    let delimiter = if path.contains('/') {
        '/'
    } else if path.contains('.') {
        '.'
    } else {
        '/'
    };
    format!("{path}{delimiter}")
}

/// One folder to create, rename or delete, and the account it belongs to.
pub(crate) struct FolderJob {
    pub(crate) account: Account,
    pub(crate) path: String,
    pub(crate) work: FolderWork,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderWork {
    Create,
    Delete,
    /// The path the folder takes on, with its mail.
    Rename(String),
}

/// A folder command the store took, ready for the pane to redraw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderOutcome {
    pub(crate) account: String,
    pub(crate) path: String,
    pub(crate) work: FolderWork,
}

/// Runs folder commands off the event-loop thread. The store is written
/// first and the pane redraws from it; the server is told by the push
/// thread, off the event log, and a listing fetched in between is resolved
/// against the command (`store/account_events.rs`). Nothing here waits on
/// a socket.
pub(crate) fn spawn_folder_worker(
    proxy: EventLoopProxy<UserEvent>,
    push: mpsc::Sender<MarkCommand>,
) -> mpsc::Sender<FolderJob> {
    spawn_worker("folder-command", move |receiver: mpsc::Receiver<FolderJob>| {
        // A second connection to SQLite, like the mark worker's: the window
        // holds its own and neither waits on the other for longer than the
        // busy timeout.
        let mut store = EmailStore::open_default().map_err(|error| error.to_string());
        while let Ok(job) = receiver.recv() {
            let finished = store
                .as_mut()
                .map_err(|error| error.clone())
                .and_then(|store| run_folder_job(store, &job))
                .map(|()| FolderOutcome {
                    account: job.account.name.clone(),
                    path: job.path.clone(),
                    work: job.work.clone(),
                });
            let landed = finished.is_ok();
            if proxy.send_event(UserEvent::FolderFinished(finished)).is_err() {
                break;
            }
            if landed {
                let _ = push.send(MarkCommand::Nudge);
            }
        }
    })
}

/// Writes one folder command to the store, which records it for the push.
pub(crate) fn run_folder_job(store: &mut EmailStore, job: &FolderJob) -> Result<(), String> {
    let written = match &job.work {
        FolderWork::Create => store.add_imap_folder(&job.account.name, &job.path),
        FolderWork::Delete => store.remove_imap_folder(&job.account.name, &job.path).map(|_| ()),
        FolderWork::Rename(target) => {
            store.rename_imap_folder(&job.account.name, &job.path, target)
        }
    };
    written.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_row_names_the_account_and_the_folder_it_stands_for() {
        let folder = FolderRef::from_key("folder:Fastmail:Lists/Rust").expect("a folder row");
        assert_eq!(folder.account, "Fastmail");
        assert_eq!(folder.path, "Lists/Rust");
        // An account row stands for no folder, and neither does a tag.
        assert_eq!(FolderRef::from_key("account:Fastmail"), None);
        assert_eq!(FolderRef::from_key("rust"), None);
    }

    #[test]
    fn a_folder_name_carrying_a_colon_survives_the_row_key() {
        let folder = FolderRef::from_key("folder:Work:Notes: 2024").expect("a folder row");
        assert_eq!(folder.account, "Work");
        assert_eq!(folder.path, "Notes: 2024");
    }

    #[test]
    fn a_new_child_opens_on_the_delimiter_its_parent_spells() {
        assert_eq!(child_prefix("Work/Clients"), "Work/Clients/");
        assert_eq!(child_prefix("INBOX.Work"), "INBOX.Work.");
        // A folder at the top of the tree tells nothing about the server's
        // delimiter, so the common one stands.
        assert_eq!(child_prefix("Work"), "Work/");
    }
}
