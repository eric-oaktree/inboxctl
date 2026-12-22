use super::*;

pub(crate) enum RewriteCommand {
    /// The ruleset every later `Compute` is evaluated with.
    Rules(DisplayRules),
    /// `views` are the names the rules' `view:` terms are read against;
    /// they travel with the job because the reader may have moved on by
    /// the time the worker gets to it.
    Compute { generation: u64, ids: Vec<i64>, views: Vec<String> },
}

pub(crate) struct RewriteResult {
    pub(crate) generation: u64,
    pub(crate) rewrites: HashMap<i64, Rewrite>,
}

pub(crate) fn spawn_rewrite_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<RewriteCommand> {
    spawn_worker("display-rewrites", move |receiver: mpsc::Receiver<RewriteCommand>| {
        let store = read_only_store();
        let mut rules = DisplayRules::default();
        while let Ok(command) = receiver.recv() {
            let mut job = None;
            let mut absorb = |command| match command {
                RewriteCommand::Rules(newer) => rules = newer,
                RewriteCommand::Compute { generation, ids, views } => {
                    job = Some((generation, ids, views))
                }
            };
            absorb(command);
            while let Ok(newer) = receiver.try_recv() {
                absorb(newer);
            }
            let Some((generation, ids, views)) = job else { continue };
            let rewrites = match &store {
                Ok(store) => {
                    match rules.evaluate(store, &ids, chrono::Utc::now().timestamp(), &views) {
                        Ok(rewrites) => rewrites,
                        Err(error) => {
                            crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rules_evaluation_failed(&error));
                            continue;
                        }
                    }
                }
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rules_not_applied(error));
                    continue;
                }
            };
            let event = UserEvent::RewritesComputed(RewriteResult { generation, rewrites });
            if proxy.send_event(event).is_err() {
                break;
            }
        }
    })
}
