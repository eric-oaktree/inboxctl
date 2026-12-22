use super::*;

pub(crate) struct SearchJob {
    pub(crate) generation: u64,
    pub(crate) query: String,
    /// Whether the rows this job brings back replace the same query's rows.
    /// A re-run of the query on screen keeps the reader where they were; a
    /// query they have just changed starts at the top.
    pub(crate) preserve_scroll: bool,
}

pub(crate) struct SearchResult {
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) preserve_scroll: bool,
    pub(crate) rows: Result<Vec<ListedRow>, String>,
}

/// How long to wait for further keystrokes before running the pending
/// query. Queries are indexed SQL (single-digit milliseconds on a full
/// store), so the debounce only has to bridge a typing burst — it must not
/// eat into the <50ms query-to-result budget.
pub(crate) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(16);

/// Search runs as planned SQL against the store's indexes (FTS5 for text
/// terms); no corpus is held in memory, so results always reflect committed
/// data and sync/mark activity never stalls searching behind a reload.
pub(crate) fn spawn_search_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<SearchJob> {
    spawn_worker("message-search", move |receiver: mpsc::Receiver<SearchJob>| {
        let store = read_only_store();
        while let Ok(job) = receiver.recv() {
            let mut latest = job;
            // Coalesce a typing burst into one query: the last keystroke
            // wins, earlier ones never run.
            loop {
                match receiver.recv_timeout(SEARCH_DEBOUNCE) {
                    Ok(newer) => latest = newer,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            let rows = store.as_ref().map_err(Clone::clone).and_then(|store| {
                crate::rules::query::run_search(
                    store,
                    &latest.query,
                    LIST_LIMIT,
                    chrono::Utc::now().timestamp(),
                )
                .map_err(|error| error.to_string())
            });
            if proxy
                .send_event(UserEvent::SearchFinished(SearchResult {
                    generation: latest.generation,
                    query: latest.query,
                    preserve_scroll: latest.preserve_scroll,
                    rows,
                }))
                .is_err()
            {
                break;
            }
        }
    })
}
