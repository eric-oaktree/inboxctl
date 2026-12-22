use super::*;

/// Answers the `dot`/`count` rules of the rules file and the display
/// rules over the whole corpus, off the event-loop thread: unlike the row
/// rewrites the badge covers mail the window is not showing, so it is a
/// real set of queries. Recomputes are latest-wins — the sidebar refresh
/// and every rules change submit the current set, and only the newest runs.
pub(crate) fn spawn_badge_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<BadgeRules> {
    spawn_worker("dock-badge", move |receiver: mpsc::Receiver<BadgeRules>| {
        let store = read_only_store();
        while let Ok(rules) = receiver.recv() {
            let latest = drain_latest(&receiver, rules);
            let badge = match &store {
                Ok(store) => {
                    match latest.evaluate(store, chrono::Utc::now().timestamp()) {
                        Ok(badge) => badge,
                        Err(error) => {
                            crate::debug_log!("{}", crate::labels::diagnostics::warning_dock_badge_not_updated(&error));
                            continue;
                        }
                    }
                }
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_dock_badge_not_updated(error));
                    continue;
                }
            };
            if proxy.send_event(UserEvent::BadgeComputed(badge)).is_err() {
                break;
            }
        }
    })
}
