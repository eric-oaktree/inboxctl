use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MessageJob {
    pub(crate) generation: u64,
    pub(crate) id: i64,
}

pub(crate) struct MessageResult {
    pub(crate) job: MessageJob,
    pub(crate) message: Result<Option<ShownMessage>, String>,
}

/// Loads and parses message bodies away from the event-loop thread. Rapid
/// navigation is latest-wins, avoiding needless MIME parsing for skipped rows.
pub(crate) fn spawn_message_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<MessageJob> {
    spawn_worker("message-body", move |receiver: mpsc::Receiver<MessageJob>| {
        let store = read_only_store();
        while let Ok(job) = receiver.recv() {
            let job = drain_latest(&receiver, job);
            let message = store
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|store| store.get_message(job.id).map_err(|error| error.to_string()));
            if proxy
                .send_event(UserEvent::MessageFinished(Box::new(MessageResult { job, message })))
                .is_err()
            {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_body_jobs_skip_to_the_latest_selection() {
        let job = |generation, id| MessageJob { generation, id };
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(job(2, 20)).unwrap();
        sender.send(job(3, 30)).unwrap();

        let latest = drain_latest(&receiver, job(1, 10));

        assert_eq!(latest, job(3, 30));
    }
}
