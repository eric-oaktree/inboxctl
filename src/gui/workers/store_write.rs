use super::*;

/// A local change the window asks for but must not make itself.
///
/// The event-loop thread reads the store through a read-only connection,
/// which SQLite's WAL never makes wait for a writer. Everything it changes
/// is sent here instead, to a thread holding a writable connection of its
/// own, and comes back as [`UserEvent::StoreWritten`].
///
/// This is not the mark worker: that one pushes each commit to the server
/// before taking its next command, so a draft queued behind it would wait
/// on the network. Nothing here talks to a server.
pub(crate) enum StoreWrite {
    /// Credits an address taken from a suggestion list.
    AddressPick { addr: String, name: Option<String>, at: i64 },
    SaveDraft {
        at: ComposerAt,
        account: String,
        folder: String,
        raw: Vec<u8>,
        editing: Option<i64>,
    },
    /// A composed letter into the outbox. `editing` is the row it was
    /// opened from, which it replaces.
    Enqueue {
        at: ComposerAt,
        account: String,
        envelope: crate::content::mime::Envelope,
        raw: Vec<u8>,
        editing: Option<i64>,
        recipients: Vec<(Option<String>, String)>,
    },
    /// The drafts waiting in MCP Send into the outbox.
    SendMcpDrafts { ids: Vec<i64>, accounts: Vec<Account> },
    /// One account's folders re-filed into unsynchronized and hidden.
    FolderVisibility { account: String, ignored: Vec<String>, hidden: Vec<String> },
    /// The full-text index built again from the stored text.
    RebuildSearchIndex,
}

/// What a [`StoreWrite`] left for the window. Each carries the reason it
/// failed, or `None` when it committed.
#[derive(Debug)]
pub(crate) enum StoreWritten {
    /// A ranking the user never sees a number for. Reported so a stall
    /// report can name it, and otherwise nothing to do.
    AddressPick { error: Option<String> },
    /// The composer stays up behind the reason a draft did not land: the
    /// form holds the only copy of it.
    DraftSaved { at: ComposerAt, folder: String, error: Option<String> },
    /// The composer waits on this: it closes once the letter is queued,
    /// and stays up behind the reason when it is not. `recipients` are
    /// credited to the address book once it is.
    Queued { at: ComposerAt, recipients: Vec<(Option<String>, String)>, error: Option<String> },
    McpDraftsQueued(Result<crate::sync::mcp_send::Queued, String>),
    FolderVisibility { error: Option<String> },
    /// How long the pass took, or why it failed.
    SearchIndexRebuilt(Result<Duration, String>),
}

/// Serializes the window's own writes away from the event-loop thread, on a
/// connection of its own. A write that has to wait out another writer's
/// transaction waits here, where nothing is being painted.
pub(crate) fn spawn_store_write_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<StoreWrite> {
    spawn_worker("store-write", move |receiver: mpsc::Receiver<StoreWrite>| {
        let mut store = EmailStore::open_default().map_err(|error| error.to_string());
        while let Ok(command) = receiver.recv() {
            let store = match store.as_mut() {
                Ok(store) => store,
                Err(error) => {
                    // Without a connection every command fails the same
                    // way; report each one so the composer still hears
                    // about the draft it is holding.
                    let error = error.clone();
                    if proxy.send_event(UserEvent::StoreWritten(refused(&command, error))).is_err()
                    {
                        return;
                    }
                    continue;
                }
            };
            let written = match command {
                StoreWrite::AddressPick { addr, name, at } => StoreWritten::AddressPick {
                    error: store
                        .note_address_pick(&addr, name.as_deref(), at)
                        .err()
                        .map(|error| error.to_string()),
                },
                StoreWrite::SaveDraft { at, account, folder, raw, editing } => {
                    let error = store
                        .save_draft(&account, &folder, &raw, editing)
                        .err()
                        .map(|error| error.to_string());
                    StoreWritten::DraftSaved { at, folder, error }
                }
                StoreWrite::Enqueue { at, account, envelope, raw, editing, recipients } => {
                    let error = store
                        .enqueue_outbox(&account, crate::sync::outbox::OUTBOX_FOLDER, &envelope, &raw, editing)
                        .err()
                        .map(|error| error.to_string());
                    StoreWritten::Queued { at, recipients, error }
                }
                StoreWrite::SendMcpDrafts { ids, accounts } => StoreWritten::McpDraftsQueued(
                    crate::sync::mcp_send::queue(store, &accounts, &ids, &crate::content::mime::now_rfc2822())
                        .map_err(|error| error.to_string()),
                ),
                StoreWrite::FolderVisibility { account, ignored, hidden } => {
                    // Unsynchronized first: nothing unsynchronized can
                    // also be hidden, and the hidden pass only reaches
                    // folders that still synchronize.
                    let error = store
                        .set_ignored_folders(&account, &ignored)
                        .and_then(|()| store.set_hidden_folders(&account, &hidden))
                        .err()
                        .map(|error| error.to_string());
                    StoreWritten::FolderVisibility { error }
                }
                StoreWrite::RebuildSearchIndex => {
                    let started = Instant::now();
                    StoreWritten::SearchIndexRebuilt(
                        store
                            .rebuild_search_index()
                            .map(|()| started.elapsed())
                            .map_err(|error| error.to_string()),
                    )
                }
            };
            if proxy.send_event(UserEvent::StoreWritten(written)).is_err() {
                return;
            }
        }
    })
}

/// The outcome a command gets when the worker never opened its store.
pub(crate) fn refused(command: &StoreWrite, error: String) -> StoreWritten {
    match command {
        StoreWrite::AddressPick { .. } => StoreWritten::AddressPick { error: Some(error) },
        StoreWrite::SaveDraft { at, folder, .. } => {
            StoreWritten::DraftSaved { at: *at, folder: folder.clone(), error: Some(error) }
        }
        StoreWrite::Enqueue { at, recipients, .. } => StoreWritten::Queued {
            at: *at,
            recipients: recipients.clone(),
            error: Some(error),
        },
        StoreWrite::SendMcpDrafts { .. } => StoreWritten::McpDraftsQueued(Err(error)),
        StoreWrite::FolderVisibility { .. } => StoreWritten::FolderVisibility { error: Some(error) },
        StoreWrite::RebuildSearchIndex => StoreWritten::SearchIndexRebuilt(Err(error)),
    }
}
