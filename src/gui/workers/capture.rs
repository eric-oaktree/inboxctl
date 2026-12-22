use super::*;

/// Names a directory the window watches for capture requests. Unset — which
/// is every ordinary run — no thread is spawned and nothing is polled.
pub(crate) const CAPTURE_DIR_ENV: &str = "INBOXCTL_CAPTURE_DIR";

/// How often that directory is read. A benchmark waits on the answer, so
/// this is the delay it pays per shot.
pub(crate) const CAPTURE_WATCH_INTERVAL: Duration = Duration::from_millis(100);

/// Lets a benchmark ask the window for a frame.
///
/// It exists for a machine reached over ssh, where there is no way to work
/// the window and no way to photograph it either: an ssh session on macOS
/// has no window server, and a locked screen captures black whoever asks.
/// Touching `<name>.request` in the watched directory leaves `<name>.png`
/// beside it. Nothing in the interface reaches this — a reader never wants
/// it, and a run being measured is the only thing that does.
pub(crate) fn spawn_capture_watcher(proxy: EventLoopProxy<UserEvent>) {
    let Some(dir) = std::env::var_os(CAPTURE_DIR_ENV).map(PathBuf::from) else { return };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        crate::debug_log!("{}", crate::labels::diagnostics::warning_capture_directory_unusable(dir.display(), &error));
        return;
    }
    crate::debug_log!("{}", crate::labels::diagnostics::watching_capture_requests(dir.display()));
    thread::Builder::new()
        .name("frame-capture-watch".to_string())
        .spawn(move || {
            loop {
                thread::sleep(CAPTURE_WATCH_INTERVAL);
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("request") {
                        continue;
                    }
                    // Removed before the frame is asked for, so a request
                    // that arrives while one is in flight is a second shot
                    // rather than the same one twice.
                    let _ = std::fs::remove_file(&path);
                    if proxy.send_event(UserEvent::CaptureRequested(path.with_extension("png")))
                        .is_err()
                    {
                        return;
                    }
                }
            }
        })
        .expect("spawn frame capture watch thread");
}
