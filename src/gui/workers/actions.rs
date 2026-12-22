use super::*;

/// What the action worker is asked to do.
/// Ask the programs a message's row already named.
///
/// The names come from the row's [`Rewrite`], which the rewrite worker
/// computed when the row was drawn, so the window knows what a message
/// gets before it opens it and this worker never reads the rules itself.
pub(crate) struct ActionCommand {
    pub(crate) generation: u64,
    pub(crate) id: i64,
    pub(crate) names: Vec<String>,
    /// The programs as they stood when the run was asked for, read before
    /// they are run so a program edited while it runs is not remembered as
    /// unchanged. Carried through the worker untouched.
    pub(crate) stamps: Vec<Option<SystemTime>>,
}

/// One message's answer, kept for as long as it stays in the cache.
pub(crate) struct CachedActions {
    /// The programs the answer came from. A rules edit that names other
    /// programs makes the answer someone else's.
    pub(crate) names: Vec<String>,
    /// The programs as they stood when they answered. A program written
    /// since makes the answer the old program's, and it is asked again.
    pub(crate) stamps: Vec<Option<SystemTime>>,
    pub(crate) actions: crate::rules::message_actions::MessageActions,
    /// The block as it stands, which is what a press left behind.
    pub(crate) body: Vec<crate::rules::message_actions::Span>,
}

/// Messages whose actions are remembered. Enough that walking a thread and
/// coming back costs nothing, small enough that a long session does not
/// hold every message's output.
pub(crate) const REMEMBERED_ACTIONS: usize = 64;

/// How often the open message's programs are looked at while nothing else
/// is happening. A reader who saves a fix to an action program sees the
/// message answer for it within this, without pressing anything. It is a
/// stat of the few files one message names, and it is only scheduled while
/// the open message names any.
pub(crate) const ACTIONS_RECHECK: Duration = Duration::from_secs(2);

pub(crate) struct ActionsResult {
    pub(crate) generation: u64,
    pub(crate) id: i64,
    /// The names the answer is for. Keeping an answer against the names
    /// that produced it is what lets a rules edit invalidate it.
    pub(crate) names: Vec<String>,
    /// The stamps the run was asked under, remembered with the answer.
    pub(crate) stamps: Vec<Option<SystemTime>>,
    pub(crate) actions: crate::rules::message_actions::MessageActions,
    /// False when the run was given up on partway, which is not an answer
    /// and must never be remembered as one. A message whose programs were
    /// cancelled would otherwise be stuck with an empty block for as long
    /// as it stayed in the cache.
    pub(crate) complete: bool,
}

/// One pressed button, and what its command printed.
pub(crate) struct ActionCommandJob {
    pub(crate) generation: u64,
    pub(crate) id: i64,
    pub(crate) index: usize,
    pub(crate) command: String,
}

pub(crate) struct ActionCommandResult {
    pub(crate) generation: u64,
    pub(crate) id: i64,
    pub(crate) index: usize,
    pub(crate) lines: Vec<crate::rules::message_actions::Span>,
    /// Whether the block is kept with the message. A run that printed
    /// nothing shows a stand-in that lasts only while the message is open.
    pub(crate) remember: bool,
}

/// Evaluates the display rules over the loaded rows off the event-loop
/// thread. The rules are ordinary message queries and the rows are fat with
/// inline body text, so a page of them is a real read — running it inline
/// froze the window for the length of every folder click, after the rows
/// themselves had already been fetched. Recomputes are latest-wins.
/// Asks a message's action programs what buttons it gets.
///
/// Only the message the reader opened is asked about, and only the newest
/// request is served: a reader holding `j` down walks past messages faster
/// than a program can answer, and every one of those answers is stale
/// before it arrives. `epoch` is how a program already running is told to
/// stop.
pub(crate) fn spawn_action_worker(
    proxy: EventLoopProxy<UserEvent>,
    epoch: Arc<AtomicU64>,
) -> mpsc::Sender<ActionCommand> {
    spawn_worker("message-actions", move |receiver: mpsc::Receiver<ActionCommand>| {
        let store = read_only_store();
        while let Ok(command) = receiver.recv() {
            // Latest wins: a reader holding `j` walks past messages
            // faster than a program can answer, and every answer but
            // the last is stale before it arrives.
            let job = drain_latest(&receiver, command);
            if epoch.load(Ordering::Relaxed) != job.generation {
                continue;
            }
            let store = match &store {
                Ok(store) => store,
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_message_actions_not_run(error));
                    continue;
                }
            };
            let (actions, complete) =
                run_message_actions(store, job.generation, job.id, &job.names, &epoch);
            let event = UserEvent::MessageActionsComputed(ActionsResult {
                generation: job.generation,
                id: job.id,
                names: job.names,
                stamps: job.stamps,
                actions,
                complete,
            });
            if proxy.send_event(event).is_err() {
                break;
            }
        }
    })
}

/// Reads the message and asks the programs its row named.
///
/// The second answer is whether the run finished. A run given up on partway
/// is not an answer, and remembering it as one would leave the message
/// blank for as long as it stayed cached.
pub(crate) fn run_message_actions(
    store: &EmailStore,
    generation: u64,
    id: i64,
    names: &[String],
    epoch: &Arc<AtomicU64>,
) -> (crate::rules::message_actions::MessageActions, bool) {
    use crate::rules::message_actions::MessageActions;
    let cancel = || epoch.load(Ordering::Relaxed) != generation;
    if names.is_empty() {
        return (MessageActions::default(), true);
    }
    if cancel() {
        return (MessageActions::default(), false);
    }
    let directory = match crate::rules::message_actions::actions_dir_path() {
        Ok(directory) => directory,
        Err(error) => {
            return (
                MessageActions {
                    notes: vec![lb::no_actions_directory(error)],
                    ..MessageActions::default()
                },
                true,
            );
        }
    };
let request = match action_request_for(store, id) {
    Ok(Some(request)) => request,
    Ok(None) => return (MessageActions::default(), true),
    Err(error) => {
        return (
            MessageActions {
                notes: vec![lb::message_unreadable(error)],
                ..MessageActions::default()
            },
            true,
        );
    }
};
    let actions = crate::rules::message_actions::run_actions(names, &directory, &request, &cancel);
    (actions, !cancel())
}

/// Runs the command behind a pressed button.
///
/// Presses are served in the order they were made and none is dropped: a
/// press is something the reader asked for, unlike the speculative work
/// above.
pub(crate) fn spawn_action_command_worker(
    proxy: EventLoopProxy<UserEvent>,
) -> mpsc::Sender<ActionCommandJob> {
    spawn_worker("action-commands", move |receiver: mpsc::Receiver<ActionCommandJob>| {
        while let Ok(job) = receiver.recv() {
            let never = || false;
            let output = match crate::command::run_with_input(
                crate::command::shell(&job.command),
                b"",
                crate::rules::message_actions::TIMEOUT,
                &never,
            ) {
                Ok(ran) => crate::rules::message_actions::ran_to_output(&ran, &job.command),
                Err(error) => crate::rules::message_actions::CommandOutput {
                    spans: vec![crate::rules::message_actions::Span::failed(
                        lb::command_unrunnable(&job.command, error),
                    )],
                    remember: true,
                },
            };
            let crate::rules::message_actions::CommandOutput { spans: lines, remember } = output;
            // A failure is drawn in the pane; the log keeps it after
            // the reader has moved on.
            for line in &lines {
                if line.color().is_some() {
                    crate::debug_log!("{}", crate::labels::diagnostics::action_command(&job.command, line.text()));
                }
            }
            let event = UserEvent::ActionCommandFinished(ActionCommandResult {
                generation: job.generation,
                id: job.id,
                index: job.index,
                lines,
                remember,
            });
            if proxy.send_event(event).is_err() {
                break;
            }
        }
    })
}

/// The message as an action program sees it, or nothing when the store no
/// longer holds it.
pub(crate) fn action_request_for(
    store: &EmailStore,
    id: i64,
) -> Result<Option<crate::rules::message_actions::ActionRequest>, String> {
    // The two records together describe the message: one carries the
    // addresses and the files, the other the headers and the flags.
    let Some(message) = store.get_message(id).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    action_request_with(store, &message)
}

/// The request for a message already read, with its headers and flags.
pub(crate) fn action_request_with(
    store: &EmailStore,
    message: &crate::store::ShownMessage,
) -> Result<Option<crate::rules::message_actions::ActionRequest>, String> {
    let facts = store
        .load_facts_for_ids(&crate::rules::rules_engine::FactNeeds::everything(), &[message.id])
        .map_err(|error| error.to_string())?;
    let Some((_, facts)) = facts.iter().find(|(found, _)| *found == message.id) else {
        return Ok(None);
    };
    Ok(Some(crate::rules::message_actions::request_for(message, facts)))
}
