//! A list read that waits for a run of incoming changes to stop.

use super::*;

/// How long the changes arriving from the workers have to stop before the
/// list is read again. One piece of new mail sets off a folder commit, the
/// marks it retriggers and a classification pass, each reporting itself
/// within a few frames of the last, and a read per report paints the
/// half-finished states between them: a message shows up, the rules move
/// it away, the row it left is read again. Waiting out the quiet reads the
/// store once, after it has stopped changing its mind.
pub(crate) const UPDATE_SETTLE: Duration = Duration::from_millis(250);

/// The longest the list waits while changes keep coming. A whole-store
/// classification pass reports a chunk at a time for as long as it runs, and
/// what it has covered so far is worth showing; without a ceiling the settle
/// timer would hold the list until the pass ended.
pub(crate) const UPDATE_SETTLE_CAP: Duration = Duration::from_secs(1);

/// A read of the list waiting on the changes that asked for it. `due` moves
/// out with every further change; `ceiling` is fixed when the first change
/// of the run arrives, so a stream of them cannot hold the list forever.
#[derive(Clone, Copy)]
pub(crate) struct SettlingRead {
    pub(crate) due: Instant,
    pub(crate) ceiling: Instant,
    /// Whether some change in the run moved the sidebar in a way no delta
    /// described, so the read counts it again rather than only the rows.
    pub(crate) recount: bool,
}

impl SettlingRead {
    /// The state of a pending read once one more change has arrived.
    pub(crate) fn extended(held: Option<Self>, now: Instant, recount: bool) -> Self {
        match held {
            Some(held) => Self {
                due: (now + UPDATE_SETTLE).min(held.ceiling),
                recount: held.recount || recount,
                ..held
            },
            None => Self { due: now + UPDATE_SETTLE, ceiling: now + UPDATE_SETTLE_CAP, recount },
        }
    }

    /// The state of a pending read once the change that ends a run has
    /// arrived: a rules pass is over, and nothing it started is still on the
    /// way. Waiting out the settle then only delays the state it settled on.
    pub(crate) fn finished(held: Option<Self>, now: Instant, recount: bool) -> Self {
        Self {
            due: now,
            ceiling: held.map_or(now, |held| held.ceiling),
            recount: held.is_some_and(|held| held.recount) || recount,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_of_changes_is_read_once_it_stops() {
        let start = Instant::now();
        let first = SettlingRead::extended(None, start, false);
        assert_eq!(first.due, start + UPDATE_SETTLE);

        // A change arriving before the read is owed pushes it out, so the
        // rows are never built from a state the next change undoes.
        let later = start + UPDATE_SETTLE / 2;
        let second = SettlingRead::extended(Some(first), later, false);
        assert_eq!(second.due, later + UPDATE_SETTLE);
        assert!(second.due > first.due);
        // The ceiling belongs to the run, not to its latest change.
        assert_eq!(second.ceiling, first.ceiling);
    }

    #[test]
    fn a_finished_pass_is_read_without_waiting_out_the_settle() {
        let start = Instant::now();
        let held = SettlingRead::extended(None, start, false);
        let landed = start + UPDATE_SETTLE / 5;
        let finished = SettlingRead::finished(Some(held), landed, false);
        assert_eq!(finished.due, landed, "the pending read comes forward to the pass's end");
        assert_eq!(finished.ceiling, held.ceiling);

        // With nothing pending it is still due at once.
        assert_eq!(SettlingRead::finished(None, landed, false).due, landed);
    }

    #[test]
    fn one_change_needing_a_recount_makes_the_whole_run_recount() {
        let start = Instant::now();
        let delta_only = SettlingRead::extended(None, start, false);
        assert!(!delta_only.recount, "a run of deltas reads the rows alone");

        let recounting = SettlingRead::extended(Some(delta_only), start, true);
        assert!(recounting.recount);
        // A later delta does not take the owed recount back.
        assert!(SettlingRead::extended(Some(recounting), start, false).recount);
        assert!(SettlingRead::finished(Some(recounting), start, false).recount);
    }

    #[test]
    fn a_stream_of_changes_cannot_hold_the_read_off() {
        let start = Instant::now();
        let mut held = SettlingRead::extended(None, start, false);
        // A classification pass reporting a chunk far faster than the
        // settle window: without the ceiling every report would push the
        // read past the end of the pass.
        for step in 1..200 {
            held = SettlingRead::extended(Some(held), start + UPDATE_SETTLE / 10 * step, false);
        }
        assert_eq!(held.due, start + UPDATE_SETTLE_CAP);
    }
}
