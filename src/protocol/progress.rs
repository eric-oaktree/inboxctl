//! What a synchronization pass reports about itself. A leaf: the protocol
//! clients name the stage they have reached and the window draws it, and
//! neither should reach into the sync layer to say so.

#[derive(Debug, Clone, Copy, Default)]
pub struct SyncSummary {
    pub folders: usize,
    pub new_messages: usize,
    pub refreshed_flags: usize,
    /// Local rows dropped because their messages were expunged on the server
    /// (deleted or moved away by another client or a server-side rule).
    pub removed_messages: usize,
    pub reaped_addresses: u64,
    /// At least one folder required a full download.
    pub full: bool,
    /// Folders whose messages are already committed. Counts up to `folders`
    /// over a pass, so a window can say which folder of how many is being
    /// read without waiting for the pass to end.
    pub folders_done: usize,
    /// INBOX changed on the server after the pass read it. IDLE reports only
    /// what happens once it starts, so idling now would leave the change
    /// unseen until the next wake-up.
    pub inbox_changed: bool,
}

/// Where an account's synchronization worker has got to. The window keeps
/// one of these per account; a first pass is otherwise indistinguishable
/// from an empty mailbox, and a refused password from a quiet night's mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncStage {
    /// Opening the socket to the incoming server.
    Connecting,
    /// The socket is open; the credential is being spent.
    Authenticating,
    /// Reading messages into the store.
    Downloading { folders_done: usize, folders: usize, messages: usize },
    /// A pass has finished; nothing is being read right now.
    Idle,
    /// The last attempt failed, with what the client reported.
    Failed(String),
}

impl SyncStage {
    /// The stage a progress report describes.
    pub fn downloading(summary: SyncSummary) -> Self {
        SyncStage::Downloading {
            folders_done: summary.folders_done.min(summary.folders),
            folders: summary.folders,
            messages: summary.new_messages,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SyncStage, SyncSummary};

    #[test]
    fn a_downloading_stage_counts_folders_and_committed_messages() {
        let summary = SyncSummary {
            folders: 7,
            folders_done: 3,
            new_messages: 250,
            ..SyncSummary::default()
        };
        assert_eq!(
            SyncStage::downloading(summary),
            SyncStage::Downloading { folders_done: 3, folders: 7, messages: 250 }
        );
    }

    #[test]
    fn a_folder_count_past_the_total_is_held_at_the_total() {
        let summary = SyncSummary { folders: 2, folders_done: 9, ..SyncSummary::default() };
        assert_eq!(
            SyncStage::downloading(summary),
            SyncStage::Downloading { folders_done: 2, folders: 2, messages: 0 }
        );
    }
}
