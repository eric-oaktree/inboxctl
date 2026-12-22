use super::*;

/// Messages per chunk of a whole-store pass. Small enough that a chunk
/// commits and repaints promptly, large enough that the per-chunk fixed
/// costs (fact load, thread truth) stay amortized.
pub(crate) const CLASSIFY_CHUNK: usize = 2_000;

/// Above this many queued messages a delta stops being cheaper than a
/// whole-store pass — an initial sync queues the entire mailbox.
pub(crate) const DELTA_MAX: usize = 5_000;

/// What the rules worker was asked to do.
pub(crate) enum RulesJob {
    /// The ruleset changed, so every message has to be looked at again.
    /// `priority` are the rows the window is showing: they are classified
    /// first and the pass works outward from them.
    Full { rules: RuleSet, priority: Vec<i64> },
    /// Messages changed. The ids are in the store's reclassification queue,
    /// enqueued by whichever writer changed them.
    Delta { rules: RuleSet },
}

impl RulesJob {
    pub(crate) fn rules(self) -> RuleSet {
        match self {
            RulesJob::Full { rules, .. } | RulesJob::Delta { rules } => rules,
        }
    }
}

/// Brings rule-derived state (threads, tags, outcomes) up to date away from
/// the event-loop thread, so neither saving a ruleset nor marking a message
/// freezes typing or painting.
///
/// A ruleset change sweeps the store in chunks, starting from the rows on
/// screen and reporting progress as each one commits. A message change
/// reclassifies only the messages that changed. Rapid jobs coalesce: a
/// pending full pass absorbs the deltas queued behind it, since it covers
/// them anyway.
pub(crate) fn spawn_rules_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<RulesJob> {
    spawn_worker("rules-apply", move |receiver: mpsc::Receiver<RulesJob>| {
        let mut store = EmailStore::open_default().map_err(|error| error.to_string());
        while let Ok(job) = receiver.recv() {
            // Coalesce what queued up while the last job ran. The newest
            // ruleset wins; a full pass anywhere in the batch wins over
            // the deltas, which it subsumes.
            let mut full = matches!(job, RulesJob::Full { .. });
            let mut priority = match &job {
                RulesJob::Full { priority, .. } => priority.clone(),
                RulesJob::Delta { .. } => Vec::new(),
            };
            let mut latest = job.rules();
            while let Ok(newer) = receiver.try_recv() {
                if let RulesJob::Full { priority: newer_priority, .. } = &newer {
                    full = true;
                    priority = newer_priority.clone();
                }
                latest = newer.rules();
            }

            let badge = BadgeRules::from_rule_set(&latest);
            let result = store.as_mut().map_err(|error| error.clone()).and_then(|store| {
                let now = chrono::Utc::now().timestamp();
                // Keys first: a key a `thread` rule just chose is what
                // makes the rethreading below regroup.
                crate::rules::query::refresh_thread_keys(store, &latest, now)
                    .map_err(|error| error.to_string())?;
                // Before the queue is drained: rethreading enqueues the
                // rows whose thread id moved, and a delta must see them.
                store.ensure_threads().map_err(|error| error.to_string())?;
                // The folders the rules name, whether or not anything
                // matches them today.
                store
                    .declare_folders(&crate::rules::rules_engine::declared_folders(&latest))
                    .map_err(|error| error.to_string())?;

                reclassify_queued(store, &latest, &badge, full, &priority, now, &mut |done, total| {
                    let _ = proxy.send_event(UserEvent::RulesProgress { done, total });
                })
            });
            let counts = result.as_ref().ok().cloned().flatten();
            let result = result.map(|_| ());
            if proxy.send_event(UserEvent::RulesApplied { result, counts }).is_err() {
                break;
            }
        }
    })
}

/// Reclassifies whatever is waiting in the store's queue, and puts the ids
/// back when the pass fails.
///
/// Draining is a write of its own: past it the ids are recorded nowhere, so
/// a pass that then fails would leave those messages carrying derived state
/// the rules never revisited — a message whose flags moved but whose
/// placements did not is one the sidebar counts and the folder does not
/// list, and nothing afterwards notices the two have parted. Classifying a
/// message twice costs a pass; never classifying it again costs the folder.
fn reclassify_queued(
    store: &mut EmailStore,
    rules: &RuleSet,
    badge: &BadgeRules,
    full: bool,
    priority: &[i64],
    now: i64,
    on_chunk: &mut dyn FnMut(usize, usize),
) -> Result<Option<crate::rules::badge::CountDelta>, String> {
    // Drained either way: a sweep covers every queued message, so the queue
    // is spent whichever route runs.
    let changed = store.take_reclassify_queue().map_err(|error| error.to_string())?;
    let pass = reclassify_pass(store, rules, badge, full, priority, &changed, now, on_chunk);
    if pass.is_err() {
        let _ = store.enqueue_reclassify(&changed);
    }
    pass
}

/// One pass of the rules over `changed` — or over the whole store, when
/// `full` or when the queue outgrew [`DELTA_MAX`] — and how far it moved the
/// sidebar counters. `None` for a pass the counters cannot follow, which
/// asks the window to count them again instead.
///
/// The reclassification queue belongs to the caller above: this takes the
/// ids already drained from it and never puts them back, so that every way
/// out of here is one the caller restores.
#[allow(clippy::too_many_arguments)]
fn reclassify_pass(
    store: &mut EmailStore,
    rules: &RuleSet,
    badge: &BadgeRules,
    full: bool,
    priority: &[i64],
    changed: &[i64],
    now: i64,
    on_chunk: &mut dyn FnMut(usize, usize),
) -> Result<Option<crate::rules::badge::CountDelta>, String> {
    // What the pass moves on the sidebar is measured over the messages it
    // reclassifies. A sweep, a new or pruned folder row, a moved tag or a
    // reranked folder list is more than counters, and asks for a recount.
    let sweep = full || changed.len() > DELTA_MAX;
    let mut recount = sweep;
    let mut measured: Option<(Vec<i64>, crate::rules::badge::FolderCounts)> = None;
    let physical = if sweep {
        crate::rules::query::classify_store_chunked(
            store,
            rules,
            now,
            priority,
            CLASSIFY_CHUNK,
            on_chunk,
        )
        .map_err(|error| error.to_string())?
    } else if changed.is_empty() {
        crate::rules::query::PhysicalMoves::default()
    } else {
        let (outcomes, domain) = crate::rules::query::classify_changed(store, rules, now, changed)
            .map_err(|error| error.to_string())?;
        let before =
            badge.folder_counts_among(store, now, &domain).map_err(|error| error.to_string())?;
        let physical = crate::rules::query::physical_moves(&outcomes);
        let applied = store
            .apply_outcomes_within(&outcomes, Some(&domain))
            .map_err(|error| error.to_string())?;
        // The delta touched a handful of messages, but a ranked folder's
        // place is settled by the whole corpus.
        let reranked = store
            .rank_folders(&crate::rules::rules_engine::folder_rankings(rules))
            .map_err(|error| error.to_string())?;
        recount |= applied.folders_changed || applied.tags_changed || reranked;
        measured = before.map(|before| (domain, before));
        physical
    };

    // `archive` outcomes move INBOX messages to their account's archive
    // folder and `move` outcomes to the folder the rule named; the queued
    // server moves are pushed by the next sync pass.
    if !physical.archive.is_empty() {
        store.archive_except_trash(&physical.archive).map_err(|error| error.to_string())?;
    }
    if !physical.moves.is_empty() {
        store.move_by_rule(&physical.moves).map_err(|error| error.to_string())?;
    }
    // Gone from the store now; the expunge rides the same sync pass as the
    // moves.
    if !physical.delete.is_empty() {
        store.delete_by_rule(&physical.delete).map_err(|error| error.to_string())?;
    }
    // Measured after the physical moves, which change where a counted
    // message sits.
    Ok(match measured {
        _ if recount => None,
        Some((domain, before)) => badge
            .folder_counts_among(store, now, &domain)
            .map_err(|error| error.to_string())?
            .map(|after| crate::rules::badge::CountDelta::between(&before, &after)),
        None if changed.is_empty() => Some(crate::rules::badge::CountDelta::default()),
        None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::email::MessageFlags;
    use crate::store::NewMessage;

    const NOW: i64 = 1_760_100_000;

    fn temp_store(name: &str) -> EmailStore {
        let path = std::env::temp_dir()
            .join(format!("inboxctl-test-rules-{}-{}.db", std::process::id(), name));
        let _ = std::fs::remove_file(&path);
        EmailStore::open(&path).expect("open temp store")
    }

    fn message(uid: u32, from: &str) -> NewMessage {
        NewMessage {
            account: "1".to_string(),
            imap_folder: "INBOX".into(),
            uidvalidity: 7,
            imap_uid: uid,
            rfc_message_id: Some(format!("<{uid}@test>")),
            date: NOW - 3_600,
            from_name: None,
            from_addr: from.into(),
            to_addrs: "me@example.com".into(),
            cc_addrs: String::new(),
            subject: "a message".into(),
            in_reply_to: None,
            flags: MessageFlags::default(),
            size_bytes: 1000,
            headers: vec![("from".into(), "From".into(), from.into())],
            body: format!("raw {uid}").into_bytes(),
            body_text: "body".into(),
            attachments: vec![],
        }
    }

    /// The queue is drained before the pass runs, so a pass that fails part
    /// way takes the only record that those messages need looking at with
    /// it. Here the rule asks for an archive the account has not got, which
    /// fails after the placements were already written.
    #[test]
    fn a_failed_pass_leaves_the_messages_on_the_reclassification_queue() {
        let mut store = temp_store("failed-pass");
        store.upsert_messages(&[message(1, "ci@example.com")]).expect("ingest");
        store.rebuild_threads().expect("threads");
        let id = store
            .raw_connection()
            .query_row("SELECT id FROM messages", [], |row| row.get::<_, i64>(0))
            .expect("the ingested message");

        let ruleset = crate::rules::rules_engine::parse::parse_rules_str(
            "from:ci@example.com -> file Robots, archive\n",
        )
        .expect("valid test rules");
        let badge = BadgeRules::from_rule_set(&ruleset);
        store.enqueue_reclassify(&[id]).expect("enqueue");

        let failed = reclassify_queued(
            &mut store,
            &ruleset,
            &badge,
            false,
            &[],
            NOW,
            &mut |_, _| {},
        );

        assert!(failed.is_err(), "the account has no archive folder, so the pass cannot finish");
        assert_eq!(
            store.take_reclassify_queue().expect("queue"),
            vec![id],
            "a failed pass has to hand the message back to the next one",
        );
    }

    /// The ordinary route: the pass runs, and the queue is spent.
    #[test]
    fn a_pass_that_lands_spends_the_queue() {
        let mut store = temp_store("landed-pass");
        store.upsert_messages(&[message(1, "ci@example.com")]).expect("ingest");
        store.rebuild_threads().expect("threads");
        let id = store
            .raw_connection()
            .query_row("SELECT id FROM messages", [], |row| row.get::<_, i64>(0))
            .expect("the ingested message");

        let ruleset =
            crate::rules::rules_engine::parse::parse_rules_str("from:ci@example.com -> file Robots\n")
                .expect("valid test rules");
        let badge = BadgeRules::from_rule_set(&ruleset);
        store.enqueue_reclassify(&[id]).expect("enqueue");

        reclassify_queued(&mut store, &ruleset, &badge, false, &[], NOW, &mut |_, _| {})
            .expect("the pass lands");

        assert!(
            store.take_reclassify_queue().expect("queue").is_empty(),
            "nothing is owed a second pass",
        );
    }
}
