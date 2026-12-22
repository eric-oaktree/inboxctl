use super::*;

/// Whether the text being applied is already the file's content. A child
/// editor's `:w` writes the file itself; the built-in editor's Cmd-S is
/// what puts its buffer there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnDisk {
    Yes,
    No,
}

/// A file's last-modified time, or `None` where it cannot be read: a
/// file that has been deleted, or a filesystem that keeps none.
#[cfg(feature = "external-editors")]
pub(crate) fn modified_at(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// One watched file, and the text it last read. Polls metadata (mtime +
/// length) and reads only when that moved, so a file nobody touches costs
/// one `stat` per interval. A missing file reads as empty text, matching
/// the loaders, so a file deleted or created while the window is up is a
/// change like any other.
pub(crate) struct FileWatch {
    pub(crate) path: PathBuf,
    pub(crate) last_stat: Option<(Option<std::time::SystemTime>, u64)>,
    pub(crate) last_text: String,
}

impl FileWatch {
    /// Starts watching `path` from what it holds now: the text already on
    /// disk is what the window was started with, so it is not a change.
    pub(crate) fn new(path: PathBuf) -> Self {
        let mut watch = Self { path, last_stat: None, last_text: String::new() };
        watch.last_stat = watch.stat();
        watch.last_text = watch.read();
        watch
    }

    pub(crate) fn stat(&self) -> Option<(Option<std::time::SystemTime>, u64)> {
        std::fs::metadata(&self.path).ok().map(|meta| (meta.modified().ok(), meta.len()))
    }

    pub(crate) fn read(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap_or_default()
    }

    /// The file's new content, or `None` when it has not changed. An editor
    /// that rewrites a file with what it already held moves the mtime and
    /// is not reported: the comparison is on the text, not the stamp.
    pub(crate) fn poll(&mut self) -> Option<String> {
        let current = self.stat();
        if current == self.last_stat {
            return None;
        }
        self.last_stat = current;
        let text = self.read();
        if text == self.last_text {
            return None;
        }
        self.last_text.clone_from(&text);
        Some(text)
    }
}

/// Watches one file on disk so an edit made outside the window — by the
/// editor the `editor` key names, or by another program — lands like a
/// Cmd-S in the pane that file belongs to. Our own Cmd-S writes also trip
/// the watcher; the event handler drops those echoes by comparing against
/// the last applied text.
pub(crate) fn spawn_file_watcher(
    name: &str,
    path: Result<PathBuf, Box<dyn Error>>,
    proxy: EventLoopProxy<UserEvent>,
    event: fn(String) -> UserEvent,
) {
    let Ok(path) = path else { return };
    thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let mut watch = FileWatch::new(path);
            loop {
                thread::sleep(RULES_WATCH_INTERVAL);
                if let Some(text) = watch.poll()
                    && proxy.send_event(event(text)).is_err()
                {
                    return;
                }
            }
        })
        .unwrap_or_else(|error| panic!("spawn {name} thread: {error}"));
}

/// How often the rules-file watcher stats the file. Editors save in one
/// visible action, so half a second reads as immediate without measurable
/// stat traffic.
pub(crate) const RULES_WATCH_INTERVAL: Duration = Duration::from_millis(500);

#[cfg(test)]
mod tests {
    use super::*;

    /// A path of its own for one watcher test, under the system's temp
    /// directory so nothing in the reader's configuration is touched.
    fn watched_path(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        std::env::temp_dir().join(format!("inboxctl-watch-{label}-{stamp}"))
    }

    #[test]
    fn a_file_nobody_touches_reports_nothing() {
        let path = watched_path("quiet");
        std::fs::write(&path, "from:a -> prefix x\n").expect("write");
        let mut watch = FileWatch::new(path.clone());
        assert_eq!(watch.poll(), None);
        assert_eq!(watch.poll(), None);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn an_edit_is_reported_once_and_carries_the_new_text() {
        let path = watched_path("edited");
        std::fs::write(&path, "from:a -> prefix x\n").expect("write");
        let mut watch = FileWatch::new(path.clone());
        let written = "from:a -> prefix x\nfrom:b -> prefix yy\n";
        std::fs::write(&path, written).expect("rewrite");
        assert_eq!(watch.poll().as_deref(), Some(written));
        // The next poll has nothing left to say about the same edit.
        assert_eq!(watch.poll(), None);
        std::fs::remove_file(&path).ok();
    }

    /// An editor that writes the buffer back unchanged moves the mtime.
    /// The comparison is on the text, so the window is not asked to apply
    /// what it already has.
    #[test]
    fn a_rewrite_with_the_same_text_is_not_reported() {
        let path = watched_path("rewritten");
        let text = "from:a -> prefix x\n";
        std::fs::write(&path, text).expect("write");
        let mut watch = FileWatch::new(path.clone());
        std::fs::write(&path, text).expect("rewrite");
        assert_eq!(watch.poll(), None);
        std::fs::remove_file(&path).ok();
    }

    /// A file that appears while the window is up is a change from the
    /// empty ruleset it started with, and one that disappears is a change
    /// back to it.
    #[test]
    fn a_file_created_or_deleted_reads_as_a_change() {
        let path = watched_path("appearing");
        std::fs::remove_file(&path).ok();
        let mut watch = FileWatch::new(path.clone());
        std::fs::write(&path, "from:a -> prefix x\n").expect("write");
        assert_eq!(watch.poll().as_deref(), Some("from:a -> prefix x\n"));
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(watch.poll().as_deref(), Some(""));
    }
}
